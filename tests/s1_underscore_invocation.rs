//! A raw `_` callee cannot be written as an invocation under the Java 9+ source targets
//! (`recover-simple-java17-records` 1.3, invocation sites). javac 8 still compiles a method named
//! `_` and a call to it; the ordinary invocation lowering names it faithfully for Java 8 and takes
//! the existing gap/fallback path, naming the target and the BCI, for Java 17. Declarations,
//! outer-super and declared-generic sites share the one path; lambda method references are a
//! separate owner and are not exercised here.

mod common;

use common::{class_source_request, compile_java8, open_snapshot, store_jar};
use jarde::*;
use std::slice;

const CALLEE: &str = "public class UnderscoreCallee {\n    static int calls;\n    static int _(int x) { calls++; return x + 1; }\n}\n";
const CALLER: &str = "public class UnderscoreCaller {\n    public static void main(String[] a) {\n        System.out.println(UnderscoreCallee._(4));\n        System.out.println(new UnderscoreCaller().own());\n    }\n    int own() { return UnderscoreCallee._(9); }\n}\n";

fn present(snapshot: &ArtifactSnapshot, class: &str, target: SourceTarget) -> ClassSourceReport {
    let mut request = class_source_request(snapshot, class, EnvironmentPolicy::PlainJar);
    request.source_target = target;
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).expect("bounded"),
        )
        .expect("request valid")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("{class} must be Performed, got {other:?}"),
    }
}

fn fixture() -> (ArtifactSnapshot, Vec<u8>) {
    let dir = common::ScratchDir::new("s1-underscore-invocation");
    compile_java8(
        dir.path(),
        &[
            ("UnderscoreCallee.java", CALLEE),
            ("UnderscoreCaller.java", CALLER),
        ],
        false,
    );
    let callee = std::fs::read(dir.path().join("UnderscoreCallee.class")).unwrap();
    let caller = std::fs::read(dir.path().join("UnderscoreCaller.class")).unwrap();
    let jar = store_jar(&[
        (b"UnderscoreCallee.class".as_slice(), &callee),
        (b"UnderscoreCaller.class".as_slice(), &caller),
    ]);
    (open_snapshot(jar), caller)
}

/// Text with `//` comments removed, so a refusal comment never counts as an emitted call.
fn code_text(source: &str) -> String {
    common::non_comment_text(source)
}

#[test]
fn java8_writes_the_underscore_call_and_java17_refuses_it_with_the_site() {
    let (snapshot, _caller) = fixture();
    let eight = present(&snapshot, "UnderscoreCaller", SourceTarget::JAVA_8);
    let code = code_text(&eight.text);
    assert!(
        code.contains("UnderscoreCallee._(4)") && code.contains("UnderscoreCallee._(9)"),
        "java 8: both ordinary `_` invocations must be written faithfully:\n{}",
        eight.text
    );

    let seventeen = present(&snapshot, "UnderscoreCaller", SourceTarget::JAVA_17);
    let code = code_text(&seventeen.text);
    assert!(
        !code.contains("._("),
        "java 17: no `_` invocation may be written:\n{}",
        seventeen.text
    );
    // The refusal stays at its sites: each `_` call site is a `@bytecode` gap whose explanation
    // names the target and the site's BCI.
    let lines: Vec<&str> = seventeen.text.lines().collect();
    let gaps = lines
        .iter()
        .enumerate()
        .filter(|(index, line)| {
            line.contains("cannot write as an invocation")
                && line.contains("BCI")
                && lines[index.saturating_sub(1)]
                    .trim_start()
                    .starts_with("// @bytecode")
        })
        .count();
    assert_eq!(
        gaps, 2,
        "java 17: both call sites (main and own) must carry a bytecode-gap refusal naming the BCI:\n{}",
        seventeen.text
    );
    // Physical records are untouched by the target choice.
    assert_eq!(eight.methods.len(), seventeen.methods.len());
}
const REF_CALLER: &str = "import java.util.function.IntUnaryOperator;\npublic class UnderscoreRef {\n    public static void main(String[] a) {\n        IntUnaryOperator f = UnderscoreCallee::_;\n        System.out.println(f.applyAsInt(4));\n    }\n}\n";

fn ref_fixture() -> ArtifactSnapshot {
    let dir = common::ScratchDir::new("s1-underscore-ref");
    compile_java8(
        dir.path(),
        &[
            ("UnderscoreCallee.java", CALLEE),
            ("UnderscoreRef.java", REF_CALLER),
        ],
        false,
    );
    let callee = std::fs::read(dir.path().join("UnderscoreCallee.class")).unwrap();
    let caller = std::fs::read(dir.path().join("UnderscoreRef.class")).unwrap();
    open_snapshot(store_jar(&[
        (b"UnderscoreCallee.class".as_slice(), &callee),
        (b"UnderscoreRef.class".as_slice(), &caller),
    ]))
}

/// The `RuleDetails` lambda records of every recovered member, as
/// `(use-site BCI, bootstrap index, SAM name, implementation spelling, presented, refusal code)`.
type LambdaRecordSummary = (u32, u16, String, Option<String>, bool, Option<String>);

fn lambda_records(report: &ClassSourceReport) -> Vec<LambdaRecordSummary> {
    let mut out = Vec::new();
    for method in &report.methods {
        if let ClassSourceOutcome::Recovered { report, .. } = &method.outcome {
            for lambda in &report.lambdas {
                out.push((
                    lambda.use_site,
                    lambda.bootstrap_index,
                    lambda.sam_name.clone(),
                    lambda.implementation.clone(),
                    lambda.presented(),
                    lambda
                        .refusal
                        .as_ref()
                        .map(|refusal| refusal.code.to_string()),
                ));
            }
        }
    }
    out
}

/// `UnderscoreCallee::_` as a method reference: javac `--release 8` compiles it (warnings only)
/// and the indy's implementation handle names the raw `_` (`REF_invokeStatic UnderscoreCallee._:(I)I`).
/// Java 8 writes `UnderscoreCallee::_`; Java 17 can write neither `::_` nor a fallback lambda
/// calling `_`, so `lambda::plan` refuses the site with its BCI, and the physical binding
/// (use site, bootstrap, SAM, implementation) reads identically under both targets.
#[test]
fn java17_refuses_a_raw_underscore_method_reference_that_java8_writes() {
    let snapshot = ref_fixture();
    let eight = present(&snapshot, "UnderscoreRef", SourceTarget::JAVA_8);
    assert!(
        code_text(&eight.text).contains("UnderscoreCallee::_"),
        "java 8: the method reference must be written faithfully:\n{}",
        eight.text
    );
    let eight_records = lambda_records(&eight);
    assert_eq!(
        eight_records.len(),
        1,
        "java 8: one lambda site: {eight_records:?}"
    );
    assert!(
        eight_records[0].4 && eight_records[0].5.is_none(),
        "java 8: presented, no refusal"
    );

    let seventeen = present(&snapshot, "UnderscoreRef", SourceTarget::JAVA_17);
    let code = code_text(&seventeen.text);
    assert!(
        !code.contains("::_") && !code.contains("._("),
        "java 17: neither a `_` method reference nor a fallback call may be written:\n{}",
        seventeen.text
    );
    let seventeen_records = lambda_records(&seventeen);
    assert_eq!(
        seventeen_records.len(),
        1,
        "java 17: the site is still censused"
    );
    let (site, _, _, _, presented, refusal) = &seventeen_records[0];
    assert!(
        !presented,
        "java 17: the plan must be refused, not presented"
    );
    assert_eq!(
        refusal.as_deref(),
        Some("jre_lambda_implementation_name"),
        "java 17: the existing naming refusal path"
    );
    assert!(
        seventeen.text.contains(&format!(
            "the implementation at BCI {site} names the raw method `_`"
        )) || seventeen.text.contains("// @bytecode"),
        "java 17: the site's refusal or gap stays in the text at BCI {site}:\n{}",
        seventeen.text
    );
    // The physical binding is the same read under both targets; only the plan's verdict differs.
    let (a, b) = (&eight_records[0], &seventeen_records[0]);
    assert_eq!(
        a.0, b.0,
        "use-site BCI must not depend on the source target"
    );
    assert_eq!(
        a.1, b.1,
        "bootstrap index must not depend on the source target"
    );
    assert_eq!(
        a.3, b.3,
        "implementation spelling must not depend on the source target"
    );
    assert_eq!(a.2, b.2, "SAM name");
    assert_eq!(eight.methods.len(), seventeen.methods.len());
}
