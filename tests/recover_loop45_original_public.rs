//! Public whole-class regressions for the frozen original Loop4 and Loop5 fixtures.
use jarde::*;
use jarde_jvm::ir::Quality;
use jarde_reader::budget::{Budget, CancellationToken};
use jarde_reader::classfile::{MethodSelector, inspect_method_bytecode};
use jarde_reader::model::ExecutionReport;
use std::collections::BTreeSet;
use std::slice;

const L4_DEBUG_CLASS: &[u8] = include_bytes!(
    "fixtures/recover-proved-loop-break-branch-bodies/original/debug/classes/jadx/tests/integration/loops/TestBreakInLoop4$TestCls.class"
);
const L4_NO_DEBUG_CLASS: &[u8] = include_bytes!(
    "fixtures/recover-proved-loop-break-branch-bodies/original/no-debug/classes/jadx/tests/integration/loops/TestBreakInLoop4$TestCls.class"
);
const L4_DEBUG_JAR: &[u8] = include_bytes!(
    "fixtures/recover-proved-loop-break-branch-bodies/original/debug/TestBreakInLoop4-full-classes.jar"
);
const L4_NO_DEBUG_JAR: &[u8] = include_bytes!(
    "fixtures/recover-proved-loop-break-branch-bodies/original/no-debug/TestBreakInLoop4-full-classes.jar"
);
const L5_DEBUG_CLASS: &[u8] = include_bytes!(
    "fixtures/recover-named-catch-loop-return-tails/original/debug/classes/jadx/tests/integration/loops/TestBreakInLoop5$TestCls.class"
);
const L5_NO_DEBUG_CLASS: &[u8] = include_bytes!(
    "fixtures/recover-named-catch-loop-return-tails/original/no-debug/classes/jadx/tests/integration/loops/TestBreakInLoop5$TestCls.class"
);
const L5_DEBUG_JAR: &[u8] = include_bytes!(
    "fixtures/recover-named-catch-loop-return-tails/original/debug/TestBreakInLoop5-full-classes.jar"
);
const L5_NO_DEBUG_JAR: &[u8] = include_bytes!(
    "fixtures/recover-named-catch-loop-return-tails/original/no-debug/TestBreakInLoop5-full-classes.jar"
);

const L4_OWNER: &str = "jadx/tests/integration/loops/TestBreakInLoop4$TestCls";
const L5_OWNER: &str = "jadx/tests/integration/loops/TestBreakInLoop5$TestCls";
const L4_TEST_DESC: &str = "(C)D";
const L5_TEST_DESC: &str = "(Ljava/lang/String;)J";

#[derive(Clone)]
struct Input {
    label: &'static str,
    artifact: &'static [u8],
    target_class: &'static [u8],
    owner: &'static str,
    policy: EnvironmentPolicy,
    target_descriptor: &'static str,
}

fn request(snapshot: &ArtifactSnapshot, input: &Input) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(input.owner),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: input.policy.clone(),
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    }
}

fn source(input: &Input, all: bool) -> ClassSourceReport {
    let mut budget = task_budget(&[]).expect("bounded request budget");
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(input.artifact.to_vec()), &mut budget)
        .unwrap_or_else(|error| panic!("{}: frozen input opens: {error:?}", input.label));
    let request = request(&snapshot, input);
    let result = if all {
        engine.class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
    } else {
        engine.class_source(slice::from_ref(&snapshot), &request, &mut budget)
    }
    .unwrap_or_else(|error| panic!("{}: class source: {error:?}", input.label));
    match result {
        OperationOutcome::Performed(report) => report,
        other => panic!("{}: complete class source required: {other:?}", input.label),
    }
}

fn method<'a>(
    report: &'a ClassSourceReport,
    name: &str,
    descriptor: &str,
) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|member| {
            member.item.name.raw().0 == name.as_bytes()
                && member.item.descriptor.raw().0 == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("missing method {name}{descriptor}"))
}

fn method_keys(report: &ClassSourceReport) -> BTreeSet<(Vec<u8>, Vec<u8>)> {
    report
        .methods
        .iter()
        .map(|member| {
            (
                member.item.name.raw().0.clone(),
                member.item.descriptor.raw().0.clone(),
            )
        })
        .collect()
}

fn physical_facts(
    bytes: &[u8],
    name: &str,
    descriptor: &str,
) -> Vec<jarde_reader::classfile::InstructionFact> {
    let mut budget = task_budget(&[]).expect("reader task budget");
    let facts = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
        },
        &mut budget,
    )
    .expect("frozen original Code is inspectable");
    assert!(
        facts.stopped_at.is_none(),
        "physical instruction scan is complete"
    );
    facts.instructions
}

fn physical_bcis(bytes: &[u8], name: &str, descriptor: &str) -> BTreeSet<u32> {
    physical_facts(bytes, name, descriptor)
        .into_iter()
        .map(|instruction| instruction.bci)
        .collect()
}

fn assert_source_map(input: &Input, member: &ClassSourceMethod, name: &str, descriptor: &str) {
    let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
        panic!("{}: {name}{descriptor} is recovered", input.label);
    };
    let physical = physical_bcis(input.target_class, name, descriptor);
    assert!(
        !body.source_map.segments().is_empty(),
        "{}: source map exists",
        input.label
    );
    let mut mapped = BTreeSet::new();
    for segment in body.source_map.segments() {
        assert!(segment.start() <= segment.end());
        assert!(
            body.text.get(segment.start()..segment.end()).is_some(),
            "UTF-8 map boundary"
        );
        for anchor in std::iter::once(segment.origin().primary()).chain(segment.origin().derived())
        {
            assert_eq!(
                anchor.method(),
                Some(&member.item.identity),
                "map method identity"
            );
            assert!(
                physical.contains(&anchor.bci()),
                "BCI {} is physical in {name}{descriptor}",
                anchor.bci()
            );
            mapped.insert(anchor.bci());
        }
    }
    if name == "test" && input.owner == L4_OWNER {
        for bci in [26, 33] {
            assert!(
                physical.contains(&bci),
                "Loop4 BCI {bci} is physically present"
            );
            assert!(
                mapped.contains(&bci),
                "Loop4 branch provenance retains BCI {bci}"
            );
        }
    }
    if name == "test" && input.owner == L5_OWNER {
        assert!(
            physical.contains(&123),
            "Loop5 terminal return BCI 123 is physical"
        );
        assert!(
            mapped.contains(&123),
            "Loop5 source map retains terminal return BCI 123"
        );
        // Every physical instruction in Loop5's `test` — including the `try`-enclosed loop
        // back-edge `goto` at BCI 103 reaching header BCI 14 — is accounted for in the source map.
        let gap = physical
            .difference(&mapped)
            .copied()
            .collect::<BTreeSet<_>>();
        assert!(
            gap.is_empty(),
            "{}: Loop5 test's unmapped physical origins: {gap:?}",
            input.label
        );
        assert!(
            mapped.contains(&103),
            "{}: Loop5 source map retains loop back-edge `goto` at BCI 103",
            input.label
        );
        // Confirm BCI 103 really is the loop's physical back-edge `goto` jumping to header BCI 14.
        let jump = physical_facts(input.target_class, name, descriptor)
            .into_iter()
            .find(|instruction| instruction.bci == 103)
            .expect("BCI 103 is a physical instruction");
        assert_eq!(jump.opcode, 0xa7, "{}: BCI 103 is a `goto`", input.label);
        assert_eq!(
            jump.width, 3,
            "{}: the `goto` spans its two operand bytes",
            input.label
        );
        let operands = &input.target_class[jump.operands_span.start as usize
            ..(jump.operands_span.start + jump.operands_span.length) as usize];
        assert_eq!(
            operands.len(),
            2,
            "{}: the `goto` carries exactly its 16-bit offset",
            input.label
        );
        let target = i64::from(103) + i64::from(i16::from_be_bytes([operands[0], operands[1]]));
        assert_eq!(
            target, 14,
            "{}: the `goto` at BCI 103 jumps to the loop header",
            input.label
        );
    }
}

fn assert_full_class(input: &Input, report: &ClassSourceReport) {
    assert_eq!(
        report.methods.len(),
        3,
        "{}: ctor, test and check remain",
        input.label
    );
    assert!(
        report.fields.is_empty(),
        "{}: target has no fields",
        input.label
    );
    let expected = [
        (b"<init>".to_vec(), b"()V".to_vec()),
        (
            b"test".to_vec(),
            input.target_descriptor.as_bytes().to_vec(),
        ),
        (b"check".to_vec(), b"()V".to_vec()),
    ]
    .into_iter()
    .collect::<BTreeSet<_>>();
    assert_eq!(
        method_keys(report),
        expected,
        "{}: physical method inventory",
        input.label
    );

    for (name, descriptor) in [
        ("<init>", "()V"),
        ("test", input.target_descriptor),
        ("check", "()V"),
    ] {
        let member = method(report, name, descriptor);
        assert_eq!(
            member.item.identity.owner, report.class,
            "{}: owner identity",
            input.label
        );
        let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
            panic!("{}: {name}{descriptor} has a recovered body", input.label);
        };
        assert_eq!(
            body.quality,
            Quality::Structured,
            "{}: {name}{descriptor}\n{}",
            input.label,
            body.text
        );
        assert!(
            !body.text.contains("@bytecode"),
            "{}: no bytecode placeholder",
            input.label
        );
        assert_source_map(input, member, name, descriptor);
    }

    let ClassSourceOutcome::Recovered { report: body, .. } =
        &method(report, "test", input.target_descriptor).outcome
    else {
        unreachable!()
    };
    if input.owner == L4_OWNER {
        assert!(
            body.text.contains("break;"),
            "{}: expected conditional break effect\n{}",
            input.label,
            body.text
        );
    } else {
        for token in [
            "Character.isDigit",
            "charAt",
            "append",
            "break;",
            "Math.ceil",
            "Double.valueOf",
            "return -1",
        ] {
            assert!(
                body.text.contains(token),
                "{}: expected parse/return behavior {token:?}\n{}",
                input.label,
                body.text
            );
        }
        assert!(
            body.text.contains('*'),
            "{}: multiplier expression remains present\n{}",
            input.label,
            body.text
        );
    }
}

fn assert_default_all(input: &Input) {
    let default = source(input, false);
    let all = source(input, true);
    assert_full_class(input, &default);
    assert_full_class(input, &all);
    assert_eq!(
        default.text, all.text,
        "{}: whole-class text stable",
        input.label
    );
    for (name, descriptor) in [
        ("<init>", "()V"),
        ("test", input.target_descriptor),
        ("check", "()V"),
    ] {
        let (left, right) = (
            method(&default, name, descriptor),
            method(&all, name, descriptor),
        );
        assert_eq!(
            left.text, right.text,
            "{}: {name}{descriptor} text stable",
            input.label
        );
        assert_eq!(
            left.item.identity, right.item.identity,
            "{}: {name}{descriptor} identity stable",
            input.label
        );
        let (
            ClassSourceOutcome::Recovered { report: l, .. },
            ClassSourceOutcome::Recovered { report: r, .. },
        ) = (&left.outcome, &right.outcome)
        else {
            panic!(
                "{}: both evidence selections recover {name}{descriptor}",
                input.label
            );
        };
        assert_eq!(
            l.quality, r.quality,
            "{}: {name}{descriptor} quality stable",
            input.label
        );
        assert_eq!(
            l.source_map, r.source_map,
            "{}: {name}{descriptor} source map stable",
            input.label
        );
    }
}

fn loop4_inputs() -> [Input; 4] {
    [
        Input {
            label: "Loop4 debug class",
            artifact: L4_DEBUG_CLASS,
            target_class: L4_DEBUG_CLASS,
            owner: L4_OWNER,
            policy: EnvironmentPolicy::SingleClass,
            target_descriptor: L4_TEST_DESC,
        },
        Input {
            label: "Loop4 no-debug class",
            artifact: L4_NO_DEBUG_CLASS,
            target_class: L4_NO_DEBUG_CLASS,
            owner: L4_OWNER,
            policy: EnvironmentPolicy::SingleClass,
            target_descriptor: L4_TEST_DESC,
        },
        Input {
            label: "Loop4 debug full JAR",
            artifact: L4_DEBUG_JAR,
            target_class: L4_DEBUG_CLASS,
            owner: L4_OWNER,
            policy: EnvironmentPolicy::PlainJar,
            target_descriptor: L4_TEST_DESC,
        },
        Input {
            label: "Loop4 no-debug full JAR",
            artifact: L4_NO_DEBUG_JAR,
            target_class: L4_NO_DEBUG_CLASS,
            owner: L4_OWNER,
            policy: EnvironmentPolicy::PlainJar,
            target_descriptor: L4_TEST_DESC,
        },
    ]
}

fn loop5_inputs() -> [Input; 4] {
    [
        Input {
            label: "Loop5 debug class",
            artifact: L5_DEBUG_CLASS,
            target_class: L5_DEBUG_CLASS,
            owner: L5_OWNER,
            policy: EnvironmentPolicy::SingleClass,
            target_descriptor: L5_TEST_DESC,
        },
        Input {
            label: "Loop5 no-debug class",
            artifact: L5_NO_DEBUG_CLASS,
            target_class: L5_NO_DEBUG_CLASS,
            owner: L5_OWNER,
            policy: EnvironmentPolicy::SingleClass,
            target_descriptor: L5_TEST_DESC,
        },
        Input {
            label: "Loop5 debug full JAR",
            artifact: L5_DEBUG_JAR,
            target_class: L5_DEBUG_CLASS,
            owner: L5_OWNER,
            policy: EnvironmentPolicy::PlainJar,
            target_descriptor: L5_TEST_DESC,
        },
        Input {
            label: "Loop5 no-debug full JAR",
            artifact: L5_NO_DEBUG_JAR,
            target_class: L5_NO_DEBUG_CLASS,
            owner: L5_OWNER,
            policy: EnvironmentPolicy::PlainJar,
            target_descriptor: L5_TEST_DESC,
        },
    ]
}

#[test]
fn original_loop4_debug_and_no_debug_class_and_full_jar_keep_structured_conditional_break_body() {
    for input in loop4_inputs() {
        assert_default_all(&input);
    }
}

#[test]
fn original_loop4_public_class_source_propagates_precancellation_without_partial_text() {
    for input in loop4_inputs() {
        for all in [false, true] {
            assert_precancel(&input, all);
        }
    }
}

#[test]
fn original_loop5_debug_and_no_debug_class_and_full_jar_keep_named_catch_return_tail() {
    for input in loop5_inputs() {
        assert_default_all(&input);
    }
}

#[test]
fn original_loop5_public_class_source_propagates_precancellation_without_partial_text() {
    for input in loop5_inputs() {
        for all in [false, true] {
            assert_precancel(&input, all);
        }
    }
}

fn assert_precancel(input: &Input, all: bool) {
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("normal input-open budget");
    let snapshot = engine
        .open(
            ArtifactInput::bytes(input.artifact.to_vec()),
            &mut open_budget,
        )
        .unwrap_or_else(|error| {
            panic!(
                "{}: input opens before cancellation: {error:?}",
                input.label
            )
        });
    let request = request(&snapshot, input);
    let token = CancellationToken::new();
    token.cancel();
    let mut budget = Budget::with_cancellation_token(open_budget.limits().clone(), token);
    let outcome = if all {
        engine.class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
    } else {
        engine.class_source(slice::from_ref(&snapshot), &request, &mut budget)
    }
    .unwrap_or_else(|error| panic!("{}: pre-cancel outcome: {error:?}", input.label));
    match outcome {
        OperationOutcome::Incomplete(selection) => assert!(matches!(
            selection.execution,
            ExecutionReport::Cancelled { .. }
        )),
        OperationOutcome::Performed(report) => {
            assert!(matches!(
                report.execution,
                ExecutionReport::Cancelled { .. }
            ));
            assert!(
                report.text.is_empty(),
                "{}: no partial class text",
                input.label
            );
        }
        OperationOutcome::Ambiguous(_) => panic!("{}: frozen class is unique", input.label),
    }
}

#[test]
fn metamorphic_shifted_try_enclosed_for_loop_retains_latch_goto_and_runtime_parity() {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let temp = TempDir(std::env::temp_dir().join(format!(
        "jarde-e6-loop5-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    )));
    let orig_dir = temp.0.join("orig");
    let recomp_dir = temp.0.join("recomp");
    fs::create_dir_all(&orig_dir).expect("create orig dir");
    fs::create_dir_all(&recomp_dir).expect("create recomp dir");

    let source_java = r#"public class TryLoopLatchVariant {
    public long parseScale(String raw, int bias) {
        int offset = bias + 5;
        try {
            double factor = 2.0;
            StringBuffer buf = new StringBuffer();
            for (int idx = 0; idx < raw.length(); idx++) {
                char ch = raw.charAt(idx);
                if (!Character.isDigit(ch) && ch != '.') {
                    if (ch == 'k' || ch == 'K') {
                        factor = 512.0;
                    } else if (ch == 'x' || ch == 'X') {
                        factor = 4096.0;
                    }
                    break;
                }
                buf.append(raw.charAt(idx));
            }
            return (long) Math.ceil(Double.valueOf(buf.toString()).doubleValue() * factor) + offset;
        } catch (Exception ex) {
            return -7L - offset;
        }
    }

    public static void main(String[] args) {
        TryLoopLatchVariant probe = new TryLoopLatchVariant();
        for (String input : new String[] { "12", "3.5k", "2X", "9z", "bad" }) {
            System.out.println(input + "=" + probe.parseScale(input, 11));
        }
    }
}
"#;
    let src_file = orig_dir.join("TryLoopLatchVariant.java");
    fs::write(&src_file, source_java).expect("write TryLoopLatchVariant.java");
    let compile = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&orig_dir)
        .arg(&src_file)
        .output()
        .expect("invoke javac");
    assert!(
        compile.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let class_bytes = fs::read(orig_dir.join("TryLoopLatchVariant.class")).expect("read class");
    let facts = physical_facts(&class_bytes, "parseScale", "(Ljava/lang/String;I)J");
    let back_edge_bcis: Vec<u32> = facts
        .iter()
        .filter_map(|ins| {
            if ins.opcode != 0xa7 {
                return None;
            }
            let ops = &class_bytes[ins.operands_span.start as usize
                ..(ins.operands_span.start + ins.operands_span.length) as usize];
            let delta = i16::from_be_bytes([ops[0], ops[1]]);
            (delta < 0).then_some(ins.bci)
        })
        .collect();
    assert!(
        back_edge_bcis.len() == 1 && back_edge_bcis[0] != 103,
        "expected shifted back-edge goto at BCI != 103, got {back_edge_bcis:?}"
    );

    let mut budget = task_budget(&[]).expect("bounded request budget");
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(class_bytes.clone()), &mut budget)
        .expect("open TryLoopLatchVariant");
    let req = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("TryLoopLatchVariant"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let OperationOutcome::Performed(report) = engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &req,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .expect("class_source_with_evidence")
    else {
        panic!("expected Performed class source");
    };
    let member = method(&report, "parseScale", "(Ljava/lang/String;I)J");
    let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
        panic!("expected recovered parseScale");
    };
    assert_eq!(body.quality, Quality::Structured, "{}", body.text);
    let physical = physical_bcis(&class_bytes, "parseScale", "(Ljava/lang/String;I)J");
    let mapped: BTreeSet<u32> = body
        .source_map
        .segments()
        .iter()
        .flat_map(|seg| {
            std::iter::once(seg.origin().primary())
                .chain(seg.origin().derived())
                .map(|a| a.bci())
        })
        .collect();
    let gap: BTreeSet<u32> = physical.difference(&mapped).copied().collect();
    assert!(gap.is_empty(), "shifted variant unmapped BCIs: {gap:?}");
    assert!(
        mapped.contains(&back_edge_bcis[0]),
        "shifted latch goto BCI {} must be mapped",
        back_edge_bcis[0]
    );

    let recovered_java = recomp_dir.join("TryLoopLatchVariant.java");
    fs::write(&recovered_java, &report.text).expect("write recovered TryLoopLatchVariant.java");
    let recompile = Command::new("javac")
        .args(["--release", "8", "-d"])
        .arg(&recomp_dir)
        .arg(&recovered_java)
        .output()
        .expect("recompile recovered TryLoopLatchVariant");
    assert!(
        recompile.status.success(),
        "recovered TryLoopLatchVariant failed javac:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&recompile.stderr),
        report.text
    );
    let orig_run = Command::new("java")
        .args(["-cp"])
        .arg(&orig_dir)
        .arg("TryLoopLatchVariant")
        .output()
        .expect("run original TryLoopLatchVariant");
    let recomp_run = Command::new("java")
        .args(["-cp"])
        .arg(&recomp_dir)
        .arg("TryLoopLatchVariant")
        .output()
        .expect("run recompiled TryLoopLatchVariant");
    assert!(orig_run.status.success() && recomp_run.status.success());
    assert_eq!(orig_run.stdout, recomp_run.stdout);
}
