//! `preserve-type-qualifier-bindings`: generated local names must not capture the first
//! component of a static owner.  The permanent class has two default-package owners named
//! `arg0` and `arg0_2`, plus a same-class static-call control.  Its helper and runner sources are
//! compiled only by the ignored whole-class JVM comparison.  Dynamic classes check owners whose
//! emitted Java names contain `$`, including an external `invokestatic`.

use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

const FIXTURE: &[u8] = include_bytes!("fixtures/p3-type-qualifier/v8/TypeQualifierProbe.class");
const PROBE_SOURCE: &str = include_str!("fixtures/p3-type-qualifier/TypeQualifierProbe.java");
const ARG0_SOURCE: &str = include_str!("fixtures/p3-type-qualifier/arg0.java");
const ARG0_2_SOURCE: &str = include_str!("fixtures/p3-type-qualifier/arg0_2.java");
const OTHER_SOURCE: &str = include_str!("fixtures/p3-type-qualifier/ShadowOther.java");
const RUNNER_SOURCE: &str = include_str!("fixtures/p3-type-qualifier/TypeQualifierRunner.java");

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("the committed type-qualifier fixture opens as a standalone CLASS")
}

fn class_source_of(
    snapshot: &ArtifactSnapshot,
    evidence: RecoveryEvidenceRequest,
) -> ClassSourceReport {
    class_source_of_name(snapshot, "TypeQualifierProbe", evidence)
}

fn class_source_of_name(
    snapshot: &ArtifactSnapshot,
    name: &str,
    evidence: RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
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
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            &evidence,
            &mut budget(),
        )
        .expect("a legal class-source request is answered")
    {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => panic!(
            "one committed sample answers one definition, got {} candidate(s)",
            candidates.candidates.len()
        ),
        OperationOutcome::Incomplete(candidates) => panic!(
            "one committed sample answers one definition, got an unfinished selection with {} candidate(s)",
            candidates.candidates.len()
        ),
    }
}

#[test]
fn a_static_owner_and_a_read_parameter_keep_distinct_names() {
    let scratch = Scratch::new();
    let source = scratch.path().join("OwnerAndParameter.java");
    fs::write(
        &source,
        "class arg0 { static int pick() { return 7; } }\n\
         public class OwnerAndParameter { public static int value(Integer number) { return arg0.pick() + number.intValue(); } }\n",
    )
    .expect("write the counterexample source");
    let original = scratch.path().join("original");
    fs::create_dir(&original).expect("create javac output");
    let output = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&original)
        .arg(&source)
        .output()
        .expect("start javac");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let bytes = fs::read(original.join("OwnerAndParameter.class")).expect("read the class");
    let report = class_source_of_name(
        &open(&bytes),
        "OwnerAndParameter",
        RecoveryEvidenceRequest::all(),
    );
    let value = &method(&report, "value").text;
    assert!(value.contains("value(java.lang.Integer arg0_2)"), "{value}");
    assert!(
        value.contains("return arg0.pick() + arg0_2.intValue();"),
        "{value}"
    );

    fs::write(&source, &report.text).expect("write recovered class source");
    let recovered = scratch.path().join("recovered");
    fs::create_dir(&recovered).expect("create recovered output");
    let output = Command::new("javac")
        .args(["--release", "8", "-g:none", "-cp"])
        .arg(&original)
        .arg("-d")
        .arg(&recovered)
        .arg(&source)
        .output()
        .expect("compile recovered class");
    assert!(
        output.status.success(),
        "recovered class must compile with the static owner resolved:\n{}\n{}",
        report.text,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn method<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("no member `{name}` in the fixture's method table"))
}

fn recovered<'a>(report: &'a ClassSourceReport, name: &str) -> &'a RecoveryReport {
    match &method(report, name).outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!("`{name}` was not recovered: {other:?}"),
    }
}

fn all_recovered(report: &ClassSourceReport) {
    assert_eq!(
        report.methods.len(),
        6,
        "constructor plus five code methods"
    );
    for name in ["<init>", "ownPick", "ownCall", "invoke", "read", "write"] {
        let body = recovered(report, name);
        assert!(body.produced(), "`{name}` produced no body: {body:?}");
        assert_eq!(body.representation, Representation::Java, "`{name}`");
        assert_eq!(body.quality, Quality::Structured, "`{name}`");
        assert_eq!(
            body.content,
            RecoveryContent::ContainsStatements,
            "`{name}`"
        );
        assert!(
            !body.text.contains("@bytecode"),
            "`{name}` remains quoted:\n{}",
            body.text
        );
    }
}

fn assert_all_source_map(report: &ClassSourceReport) {
    for name in ["<init>", "ownPick", "ownCall", "invoke", "read", "write"] {
        let body = recovered(report, name);
        assert_eq!(
            body.evidence.requested(),
            &RecoveryEvidenceRequest::all(),
            "all `{name}` must echo the complete source request"
        );
        assert_eq!(
            body.evidence.state(RecoveryEvidenceKind::SourceMap),
            EvidenceState::Complete,
            "all `{name}` source-map status"
        );
        assert!(
            !body.source_map.is_empty(),
            "all `{name}` has no source-map segments"
        );
        for segment in body.source_map.segments() {
            let origin = segment.origin();
            assert!(!origin.bcis().is_empty(), "segment has no BCI: {origin:?}");
            assert!(
                origin.primary().member().is_some(),
                "segment has no member: {origin:?}"
            );
            for derived in origin.derived() {
                assert!(
                    derived.member().is_some(),
                    "derived origin has no member: {origin:?}"
                );
            }
        }
    }
}

#[test]
fn pre_cancelled_class_source_publishes_no_partial_class() {
    let snapshot = open(FIXTURE);
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("TypeQualifierProbe"),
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
    let token = CancellationToken::new();
    token.cancel();
    let mut cancelled = Budget::with_cancellation_token(budget().limits().clone(), token);
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut cancelled,
        )
        .expect("pre-cancellation is an operation outcome")
    {
        OperationOutcome::Incomplete(selection) => assert!(matches!(
            selection.execution,
            ExecutionReport::Cancelled { .. }
        )),
        OperationOutcome::Ambiguous(selection) => panic!(
            "one committed sample is not ambiguous: {} candidates",
            selection.candidates.len()
        ),
        OperationOutcome::Performed(report) => panic!(
            "pre-cancellation must not publish a partial class: {}",
            report.text
        ),
    }
}

#[test]
fn all_fixture_methods_are_structured_with_sources() {
    let report = class_source_of(&open(FIXTURE), RecoveryEvidenceRequest::all());
    all_recovered(&report);
    assert_all_source_map(&report);
}

#[test]
fn static_owners_survive_generated_parameter_and_suffix_names() {
    let report = class_source_of(&open(FIXTURE), RecoveryEvidenceRequest::all());

    let own_call = &recovered(&report, "ownCall").text;
    assert!(
        own_call.contains("return ownPick(1)"),
        "same-class call changed:\n{own_call}"
    );
    let own_pick = &report.text;
    assert!(
        own_pick.contains("ownPick(int arg0)"),
        "an unaffected method was renamed by a class-wide owner scan:\n{own_pick}"
    );

    let invoke = &recovered(&report, "invoke").text;
    assert!(
        invoke.contains("arg0.pick(1)"),
        "external owner disappeared:\n{invoke}"
    );
    assert!(
        invoke.contains("arg0_2.pick(1)"),
        "second owner disappeared:\n{invoke}"
    );
    assert!(
        !report.text.contains("invoke(ShadowOther arg0)"),
        "parameter captured arg0:\n{invoke}"
    );
    assert!(
        !report.text.contains("invoke(ShadowOther arg0_2)"),
        "parameter captured arg0_2:\n{invoke}"
    );
    assert!(
        report.text.contains("invoke(ShadowOther arg0_3)"),
        "the declaration must use the body's collision-free name:\n{}",
        report.text
    );

    let read = &recovered(&report, "read").text;
    assert!(
        read.contains("arg0.value + arg0_2.value"),
        "static fields changed:\n{read}"
    );
    assert!(
        !report.text.contains("read(ShadowOther arg0)")
            && !report.text.contains("read(ShadowOther arg0_2)"),
        "parameter captured a static owner:\n{read}"
    );

    let write = &recovered(&report, "write").text;
    assert!(
        write.contains("arg0.value ="),
        "first static write changed:\n{write}"
    );
    assert!(
        write.contains("arg0_2.value ="),
        "second static write changed:\n{write}"
    );
    assert!(
        !report.text.contains("write(ShadowOther arg0,")
            && !report.text.contains("write(ShadowOther arg0_2,"),
        "parameter captured a static owner:\n{write}"
    );
}

#[test]
fn essential_and_all_share_text_but_only_all_publishes_sources() {
    let snapshot = open(FIXTURE);
    let essential = class_source_of(&snapshot, RecoveryEvidenceRequest::essential());
    let all = class_source_of(&snapshot, RecoveryEvidenceRequest::all());
    assert_eq!(
        essential.text, all.text,
        "evidence selection changed the class source"
    );
    all_recovered(&essential);
    all_recovered(&all);

    for name in ["<init>", "ownPick", "ownCall", "invoke", "read", "write"] {
        let essential_body = recovered(&essential, name);
        assert_eq!(
            essential_body.evidence.requested(),
            &RecoveryEvidenceRequest::essential(),
            "default `{name}` must request no optional evidence"
        );
        assert!(
            essential_body.source_map.is_empty(),
            "essential `{name}` published a source map"
        );
        assert_eq!(
            essential_body
                .evidence
                .state(RecoveryEvidenceKind::SourceMap),
            EvidenceState::NotRequested,
            "essential `{name}` source-map status"
        );
    }
    assert_all_source_map(&all);
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the system clock is after the epoch")
            .as_nanos();
        // Parallel tests start within one clock tick, so the directory name also carries a
        // process-local counter.
        static DIRECTORIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ordinal = DIRECTORIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-p3-type-qualifier-{}-{nonce}-{ordinal}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create the JDK comparison directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn dollar_static_field_qualifiers_survive_equal_length_debug_names() {
    let scratch = Scratch::new();
    let source = scratch.path().join("src");
    fs::create_dir(&source).expect("create the dynamic source directory");
    fs::write(
        source.join("arg0$Owner.java"),
        "class arg0$Owner { static int result = 7; static int written; }\n",
    )
    .expect("write the dollar owner");
    fs::write(
        source.join("Holder.java"),
        "package arg0$pkg;\npublic class Holder { public static int extra = 3; public static int noted; }\n",
    )
    .expect("write the dollar package owner");
    fs::write(
        source.join("Top.java"),
        "public class Top { public static class Inner { public static int value = 11; public static int noted; } }\n",
    )
    .expect("write the nested owner");
    fs::write(
        source.join("QualifierProbe.java"),
        "public class QualifierProbe {\n\
         public static int field(Integer marker0000, Integer packslot, Integer mrk) {\n\
         arg0$Owner.written = marker0000.intValue();\n\
         arg0$pkg.Holder.noted = packslot.intValue();\n\
         Top.Inner.noted = mrk.intValue();\n\
         return arg0$Owner.result + marker0000.intValue() + arg0$pkg.Holder.extra + Top.Inner.value;\n\
         }\n}\n",
    )
    .expect("write the probe");
    fs::write(
        source.join("QualifierRunner.java"),
        "public class QualifierRunner {\n\
         public static void main(String[] args) {\n\
         int returned = QualifierProbe.field(Integer.valueOf(2), Integer.valueOf(5), Integer.valueOf(4));\n\
         System.out.println(returned + \":\" + arg0$Owner.result + \":\" + arg0$Owner.written\n\
         + \":\" + arg0$pkg.Holder.extra + \":\" + arg0$pkg.Holder.noted\n\
         + \":\" + Top.Inner.value + \":\" + Top.Inner.noted);\n\
         }\n}\n",
    )
    .expect("write the runner");

    let original = scratch.path().join("original");
    fs::create_dir(&original).expect("create the original class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&original)
        .arg(source.join("arg0$Owner.java"))
        .arg(source.join("Holder.java"))
        .arg(source.join("Top.java"))
        .arg(source.join("QualifierProbe.java"))
        .arg(source.join("QualifierRunner.java"))
        .output()
        .expect("start javac");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let probe_path = original.join("QualifierProbe.class");
    let compiled = fs::read(&probe_path).expect("read the compiled probe");
    let mut patched = compiled.clone();
    replace_unique_utf8(&mut patched, "marker0000", "arg0$Owner");
    replace_unique_utf8(&mut patched, "packslot", "arg0$pkg");
    replace_unique_utf8(&mut patched, "mrk", "Top");
    let changed: Vec<usize> = compiled
        .iter()
        .zip(patched.iter())
        .enumerate()
        .filter(|(_, (before, after))| before != after)
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        changed.len(),
        "arg0$Owner".len() + "arg0$pkg".len() + "Top".len(),
        "the debug-name patch must not move Code or constant-pool links: {changed:?}"
    );
    fs::write(&probe_path, &patched).expect("install the patched probe");

    let expected = "23:7:2:3:5:11:4\n";
    let original_output = run_qualified(scratch.path(), &original, &original);
    assert_eq!(original_output, expected, "patched original JVM output");

    let report = class_source_of_name(
        &open(&patched),
        "QualifierProbe",
        RecoveryEvidenceRequest::all(),
    );
    let body = recovered(&report, "field");
    assert!(body.produced(), "field was not recovered: {body:?}");
    assert_eq!(body.representation, Representation::Java);
    assert_eq!(body.quality, Quality::Structured);
    assert!(!body.text.contains("@bytecode"), "{}", body.text);

    let owner_binding = aliased_raw(body, b"arg0$Owner");
    let package_binding = aliased_raw(body, b"arg0$pkg");
    let nested_binding = aliased_raw(body, b"Top");
    assert_eq!(
        owner_binding.aliased(),
        Some(jarde_java::AliasReason::Collision)
    );
    assert_eq!(
        package_binding.aliased(),
        Some(jarde_java::AliasReason::Collision)
    );
    assert_eq!(
        nested_binding.aliased(),
        Some(jarde_java::AliasReason::Collision)
    );
    assert_ne!(owner_binding.text(), "arg0$Owner");
    assert_ne!(package_binding.text(), "arg0$pkg");
    assert_ne!(nested_binding.text(), "Top");
    assert_eq!(
        owner_binding.raw().map(|raw| raw.0.as_slice()),
        Some(&b"arg0$Owner"[..])
    );
    assert_eq!(
        package_binding.raw().map(|raw| raw.0.as_slice()),
        Some(&b"arg0$pkg"[..])
    );
    assert_eq!(
        nested_binding.raw().map(|raw| raw.0.as_slice()),
        Some(&b"Top"[..])
    );
    assert!(
        body.text
            .contains(&format!("{}.intValue()", owner_binding.text())),
        "the collision must rename the binding, not the call:\n{}",
        body.text
    );
    assert!(
        body.text
            .contains(&format!("{}.intValue()", package_binding.text())),
        "the package collision must rename the binding:\n{}",
        body.text
    );
    assert!(
        body.text
            .contains(&format!("{}.intValue()", nested_binding.text())),
        "the nested-owner collision must rename the binding:\n{}",
        body.text
    );
    for qualified in [
        "arg0$Owner.written =",
        "arg0$Owner.result",
        "arg0$pkg.Holder.noted =",
        "arg0$pkg.Holder.extra",
        "Top.Inner.noted =",
        "Top.Inner.value",
    ] {
        assert!(
            body.text.contains(qualified),
            "emitted qualifier `{qualified}` disappeared:\n{}",
            body.text
        );
    }
    assert!(
        !body.text.contains("arg0$Owner.intValue")
            && !body.text.contains("arg0$pkg.intValue")
            && !body.text.contains("Top.intValue")
            && !body.text.contains("Top$Inner"),
        "a debug name captured an emitted qualifier:\n{}",
        body.text
    );
    assert_field(body, b"arg0$Owner", b"written", "write", b"I");
    assert_field(body, b"arg0$Owner", b"result", "read", b"I");
    assert_field(body, b"arg0$pkg/Holder", b"noted", "write", b"I");
    assert_field(body, b"arg0$pkg/Holder", b"extra", "read", b"I");
    assert_field(body, b"Top$Inner", b"noted", "write", b"I");
    assert_field(body, b"Top$Inner", b"value", "read", b"I");

    fs::write(source.join("QualifierProbe.java"), &report.text).expect("write recovered source");
    let recovered_classes = scratch.path().join("recovered");
    fs::create_dir(&recovered_classes).expect("create the recovered class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g:none", "-cp"])
        .arg(&original)
        .arg("-d")
        .arg(&recovered_classes)
        .arg(source.join("QualifierProbe.java"))
        .output()
        .expect("compile the recovered class");
    assert!(
        output.status.success(),
        "recovered class failed to compile:\n{}\n{}",
        report.text,
        String::from_utf8_lossy(&output.stderr)
    );
    let recovered_output = run_qualified(scratch.path(), &recovered_classes, &original);
    assert_eq!(
        recovered_output, original_output,
        "recovered JVM behavior changed\n{}",
        report.text
    );
}

#[test]
fn external_static_call_keeps_a_dollar_owner_against_an_equal_length_debug_name() {
    let scratch = Scratch::new();
    let source = scratch.path().join("src");
    fs::create_dir(&source).expect("create the dynamic source directory");
    fs::write(
        source.join("CallProbe.java"),
        "class Method$Host { static int pick(){return 7;} }\n\
         public class CallProbe {\n\
         public static int run(Integer debugBinder){\n\
         return Method$Host.pick()+debugBinder.intValue();\n\
         }\n}\n",
    )
    .expect("write the call probe");
    fs::write(
        source.join("QualifierRunner.java"),
        "public class QualifierRunner {\n\
         public static void main(String[] args) {\n\
         System.out.println(CallProbe.run(Integer.valueOf(2)));\n\
         }\n}\n",
    )
    .expect("write the runner");

    let original = scratch.path().join("original");
    fs::create_dir(&original).expect("create the original class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&original)
        .arg(source.join("CallProbe.java"))
        .arg(source.join("QualifierRunner.java"))
        .output()
        .expect("start javac");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let probe_path = original.join("CallProbe.class");
    let compiled = fs::read(&probe_path).expect("read the compiled probe");
    let mut patched = compiled.clone();
    replace_unique_utf8(&mut patched, "debugBinder", "Method$Host");
    assert_only_utf8_windows_changed(&compiled, &patched, &[("debugBinder", "Method$Host")]);
    fs::write(&probe_path, &patched).expect("install the patched probe");

    let invokes = invokestatic_bcis(&patched, "run");
    assert_eq!(
        invokes.len(),
        1,
        "CallProbe.run has one real invokestatic, got {invokes:?}"
    );

    let expected = "9\n";
    let original_output = run_qualified(scratch.path(), &original, &original);
    assert_eq!(original_output, expected, "patched original JVM output");

    let report = class_source_of_name(&open(&patched), "CallProbe", RecoveryEvidenceRequest::all());
    let body = recovered(&report, "run");
    assert!(body.produced(), "run was not recovered: {body:?}");
    assert_eq!(body.representation, Representation::Java);
    assert_eq!(body.quality, Quality::Structured);
    assert!(!body.text.contains("@bytecode"), "{}", body.text);

    let binding = aliased_raw(body, b"Method$Host");
    assert_eq!(binding.aliased(), Some(jarde_java::AliasReason::Collision));
    assert_ne!(binding.text(), "Method$Host");
    assert_eq!(
        binding.raw().map(|raw| raw.0.as_slice()),
        Some(&b"Method$Host"[..])
    );
    assert!(
        body.text.contains("Method$Host.pick()"),
        "the external static call lost its owner:\n{}",
        body.text
    );
    assert!(
        body.text
            .contains(&format!("{}.intValue()", binding.text())),
        "the collision must rename the binding, not the call:\n{}",
        body.text
    );
    assert!(
        !body.text.contains("Method$Host.intValue"),
        "the Integer parameter captured the static owner:\n{}",
        body.text
    );
    assert_static_call_source(body, invokes[0], "Method$Host.pick");

    fs::write(source.join("CallProbe.java"), &report.text).expect("write recovered source");
    let recovered_classes = scratch.path().join("recovered");
    fs::create_dir(&recovered_classes).expect("create the recovered class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g:none", "-cp"])
        .arg(&original)
        .arg("-d")
        .arg(&recovered_classes)
        .arg(source.join("CallProbe.java"))
        .output()
        .expect("compile the recovered class");
    assert!(
        output.status.success(),
        "recovered class failed to compile:\n{}\n{}",
        report.text,
        String::from_utf8_lossy(&output.stderr)
    );
    let recovered_output = run_qualified(scratch.path(), &recovered_classes, &original);
    assert_eq!(
        recovered_output, original_output,
        "recovered JVM behavior changed\n{}",
        report.text
    );
}

#[test]
fn external_static_calls_keep_dollar_package_and_member_prefixes() {
    let scratch = Scratch::new();
    let source = scratch.path().join("src");
    fs::create_dir(&source).expect("create the dynamic source directory");
    fs::write(
        source.join("arg0$Owner.java"),
        "class arg0$Owner { static int pick() { return 7; } }\n",
    )
    .expect("write the dollar owner");
    fs::write(
        source.join("Holder.java"),
        "package pkg$root;\npublic class Holder { public static int extra() { return 3; } }\n",
    )
    .expect("write the dollar package owner");
    fs::write(
        source.join("Top.java"),
        "public class Top { public static class Inner { public static int value() { return 11; } } }\n",
    )
    .expect("write the nested owner");
    fs::write(
        source.join("CallProbe.java"),
        "public class CallProbe {\n\
         public static int run(Integer marker0000, Integer packslot, Integer mrk) {\n\
         return arg0$Owner.pick() + marker0000.intValue()\n\
         + pkg$root.Holder.extra() + packslot.intValue()\n\
         + Top.Inner.value() + mrk.intValue();\n\
         }\n}\n",
    )
    .expect("write the probe");
    fs::write(
        source.join("QualifierRunner.java"),
        "public class QualifierRunner {\n\
         public static void main(String[] args) {\n\
         System.out.println(CallProbe.run(Integer.valueOf(2), Integer.valueOf(5), Integer.valueOf(4)));\n\
         }\n}\n",
    )
    .expect("write the runner");

    let original = scratch.path().join("original");
    fs::create_dir(&original).expect("create the original class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&original)
        .arg(source.join("arg0$Owner.java"))
        .arg(source.join("Holder.java"))
        .arg(source.join("Top.java"))
        .arg(source.join("CallProbe.java"))
        .arg(source.join("QualifierRunner.java"))
        .output()
        .expect("start javac");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let probe_path = original.join("CallProbe.class");
    let compiled = fs::read(&probe_path).expect("read the compiled probe");
    let mut patched = compiled.clone();
    replace_unique_utf8(&mut patched, "marker0000", "arg0$Owner");
    replace_unique_utf8(&mut patched, "packslot", "pkg$root");
    replace_unique_utf8(&mut patched, "mrk", "Top");
    assert_only_utf8_windows_changed(
        &compiled,
        &patched,
        &[
            ("marker0000", "arg0$Owner"),
            ("packslot", "pkg$root"),
            ("mrk", "Top"),
        ],
    );
    fs::write(&probe_path, &patched).expect("install the patched probe");

    let invokes = invokestatic_bcis(&patched, "run");
    assert_eq!(invokes.len(), 3, "three external static calls: {invokes:?}");

    let expected = "32\n";
    let original_output = run_qualified(scratch.path(), &original, &original);
    assert_eq!(original_output, expected, "patched original JVM output");

    let snapshot = open(&patched);
    let report = class_source_of_name(&snapshot, "CallProbe", RecoveryEvidenceRequest::all());
    let essential =
        class_source_of_name(&snapshot, "CallProbe", RecoveryEvidenceRequest::essential());
    assert_eq!(
        essential.text, report.text,
        "evidence selection must not change collision-resolved class source"
    );
    let essential_body = recovered(&essential, "run");
    assert!(
        essential_body.source_map.is_empty(),
        "essential evidence must not publish the optional source map"
    );
    let body = recovered(&report, "run");
    assert!(
        !body.source_map.is_empty(),
        "all evidence must publish the static-call source map"
    );
    assert!(body.produced(), "run was not recovered: {body:?}");
    assert_eq!(body.representation, Representation::Java);
    assert_eq!(body.quality, Quality::Structured);
    assert!(!body.text.contains("@bytecode"), "{}", body.text);

    for raw in [
        b"arg0$Owner".as_slice(),
        b"pkg$root".as_slice(),
        b"Top".as_slice(),
    ] {
        let binding = aliased_raw(body, raw);
        assert_eq!(binding.aliased(), Some(jarde_java::AliasReason::Collision));
        assert_ne!(binding.text(), std::str::from_utf8(raw).expect("utf8"));
        assert_eq!(binding.raw().map(|value| value.0.as_slice()), Some(raw));
        assert!(
            body.text
                .contains(&format!("{}.intValue()", binding.text())),
            "the collision must rename {raw:?}:\n{}",
            body.text
        );
    }
    for qualified in [
        "arg0$Owner.pick()",
        "pkg$root.Holder.extra()",
        "Top.Inner.value()",
    ] {
        assert!(
            body.text.contains(qualified),
            "emitted qualifier `{qualified}` disappeared:\n{}",
            body.text
        );
    }
    assert!(
        !body.text.contains("arg0$Owner.intValue")
            && !body.text.contains("pkg$root.intValue")
            && !body.text.contains("Top.intValue")
            && !body.text.contains("Top$Inner"),
        "a debug name captured an emitted qualifier:\n{}",
        body.text
    );
    let rendered = invokes
        .iter()
        .map(|bci| body.text_of_bci(*bci).join(""))
        .collect::<Vec<_>>()
        .join("\n");
    for (bci, qualified) in invokes.iter().zip([
        "arg0$Owner.pick",
        "pkg$root.Holder.extra",
        "Top.Inner.value",
    ]) {
        assert_static_call_source(body, *bci, qualified);
    }
    assert!(
        rendered.contains("arg0$Owner.pick")
            && rendered.contains("pkg$root.Holder.extra")
            && rendered.contains("Top.Inner.value"),
        "static-call anchors drifted:\n{rendered}"
    );

    fs::write(source.join("CallProbe.java"), &report.text).expect("write recovered source");
    let recovered_classes = scratch.path().join("recovered");
    fs::create_dir(&recovered_classes).expect("create the recovered class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g:none", "-cp"])
        .arg(&original)
        .arg("-d")
        .arg(&recovered_classes)
        .arg(source.join("CallProbe.java"))
        .output()
        .expect("compile the recovered class");
    assert!(
        output.status.success(),
        "recovered class failed to compile:\n{}\n{}",
        report.text,
        String::from_utf8_lossy(&output.stderr)
    );
    let recovered_output = run_qualified(scratch.path(), &recovered_classes, &original);
    assert_eq!(
        recovered_output, original_output,
        "recovered JVM behavior changed\n{}",
        report.text
    );
}

#[test]
fn a_segmented_local_slot_keeps_a_static_owner_whose_name_one_segment_carries() {
    let scratch = Scratch::new();
    let source = scratch.path().join("src");
    fs::create_dir(&source).expect("create the dynamic source directory");
    fs::write(
        source.join("local4.java"),
        "class local4 { static int value = 7; static int pick() { return 3; } }\n",
    )
    .expect("write the static owner");
    // Two sibling blocks: javac gives both locals slot 2 over disjoint ranges, and the source
    // spells them apart from the owner so the original compiles as written.
    fs::write(
        source.join("SlotProbe.java"),
        "public class SlotProbe {\n\
         public static int run(Integer seed) {\n\
         int total = seed.intValue();\n\
         {\n\
         int firstA = 2;\n\
         total += local4.value * firstA;\n\
         }\n\
         {\n\
         int seconB = 5;\n\
         total += local4.pick() * seconB;\n\
         }\n\
         return total;\n\
         }\n\
         }\n",
    )
    .expect("write the slot probe");
    fs::write(
        source.join("QualifierRunner.java"),
        "public class QualifierRunner {\n\
         public static void main(String[] args) {\n\
         System.out.println(SlotProbe.run(Integer.valueOf(1)) + \":\" + local4.value);\n\
         }\n}\n",
    )
    .expect("write the runner");

    let original = scratch.path().join("original");
    fs::create_dir(&original).expect("create the original class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g", "-d"])
        .arg(&original)
        .arg(source.join("local4.java"))
        .arg(source.join("SlotProbe.java"))
        .arg(source.join("QualifierRunner.java"))
        .output()
        .expect("start javac");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let probe_path = original.join("SlotProbe.class");
    let compiled = fs::read(&probe_path).expect("read the compiled probe");
    let mut patched = compiled.clone();
    replace_unique_utf8(&mut patched, "seconB", "local4");
    assert_only_utf8_windows_changed(&compiled, &patched, &[("seconB", "local4")]);
    fs::write(&probe_path, &patched).expect("install the patched probe");

    // The physical fact the test rests on: one slot, two records, disjoint ranges, and the
    // second record now spells the owner the body reads and calls.
    let records = local_debug_records(&patched, "run");
    let first = records
        .iter()
        .find(|record| record.name_lossy() == "firstA")
        .expect("firstA record");
    let second = records
        .iter()
        .find(|record| record.name_lossy() == "local4")
        .expect("patched second record");
    assert_eq!(first.slot, second.slot, "the two locals must share a slot");
    assert!(
        first.end_bci <= second.start_bci || second.end_bci <= first.start_bci,
        "the two records must cover disjoint ranges: {first:?} {second:?}"
    );
    assert_eq!((second.slot, second.start_bci, second.end_bci), (2, 17, 25));

    let expected = "30:7\n";
    let original_output = run_qualified(scratch.path(), &original, &original);
    assert_eq!(original_output, expected, "patched original JVM output");

    let report = class_source_of_name(&open(&patched), "SlotProbe", RecoveryEvidenceRequest::all());
    let body = recovered(&report, "run");
    assert!(body.produced(), "run was not recovered: {body:?}");
    assert_eq!(body.representation, Representation::Java);
    assert_eq!(body.quality, Quality::Structured);
    assert!(!body.text.contains("@bytecode"), "{}", body.text);

    let binding = aliased_raw(body, b"local4");
    assert_eq!(binding.aliased(), Some(jarde_java::AliasReason::Collision));
    assert_ne!(binding.text(), "local4");
    assert_eq!(
        binding.raw().map(|raw| raw.0.as_slice()),
        Some(&b"local4"[..])
    );
    assert_eq!(
        binding.variable(),
        jarde_java::names::LocalVariable::new(second.slot, 1),
        "the owner collision must stay on the second variable of the shared slot, not the slot"
    );
    assert!(
        body.aliased_names
            .iter()
            .all(|name| !name.raw().is_some_and(|raw| raw.0 == b"firstA")),
        "the sibling segment must not be aliased: {:?}",
        body.aliased_names
    );

    let renamed = binding.text();
    assert!(
        body.text.contains("int firstA = 2") && body.text.contains("local4.value * firstA"),
        "the uncollided segment changed:\n{}",
        body.text
    );
    assert!(
        body.text.contains(&format!("int {renamed} = 5"))
            && body.text.contains(&format!("* {renamed}")),
        "the collided segment must be declared and used under one renamed binding:\n{}",
        body.text
    );
    let unqualified = body
        .text
        .replace("local4.value", "")
        .replace("local4.pick", "");
    assert!(
        unqualified
            .match_indices("local4")
            .all(|(at, _)| unqualified[at + "local4".len()..].starts_with('_')),
        "the collided segment kept the owner's spelling:\n{}",
        body.text
    );
    // The owner itself: one real field read and one real static call, neither rewritten.
    assert_field(body, b"local4", b"value", "read", b"I");
    assert!(body.text.contains("local4.value *"), "{}", body.text);
    let invokes = invokestatic_bcis(&patched, "run");
    assert_eq!(invokes.len(), 1, "one external static call: {invokes:?}");
    assert_static_call_source(body, invokes[0], "local4.pick");

    fs::write(source.join("SlotProbe.java"), &report.text).expect("write recovered source");
    let recovered_classes = scratch.path().join("recovered");
    fs::create_dir(&recovered_classes).expect("create the recovered class directory");
    let output = Command::new("javac")
        .args(["--release", "8", "-g:none", "-cp"])
        .arg(&original)
        .arg("-d")
        .arg(&recovered_classes)
        .arg(source.join("SlotProbe.java"))
        .output()
        .expect("compile the recovered class");
    assert!(
        output.status.success(),
        "recovered class failed to compile:\n{}\n{}",
        report.text,
        String::from_utf8_lossy(&output.stderr)
    );
    let recovered_output = run_qualified(scratch.path(), &recovered_classes, &original);
    assert_eq!(
        recovered_output, original_output,
        "recovered JVM behavior changed\n{}",
        report.text
    );
}

fn local_debug_records(bytes: &[u8], method: &str) -> Vec<jarde_reader::classfile::LocalDebugName> {
    let mut allowance = budget();
    let facts = class_facts(bytes, &mut allowance).expect("the probe class is readable");
    let header = facts
        .methods
        .iter()
        .find(|member| member.name.to_unicode().ok().as_deref() == Some(method))
        .unwrap_or_else(|| panic!("no method `{method}`"));
    let code =
        method_code_facts(bytes, header, &mut allowance).expect("the method code is readable");
    match code.debug() {
        jarde_reader::classfile::LocalDebugTable::Read(records) => records.clone(),
        other => panic!("`{method}` has no readable LocalVariableTable: {other:?}"),
    }
}

fn assert_static_call_source(body: &RecoveryReport, bci: u32, qualified: &str) {
    let segments = body.source_map.direct_of_bci(bci);
    assert!(
        !segments.is_empty(),
        "invokestatic BCI {bci} has no direct source segment"
    );
    assert!(
        segments
            .iter()
            .all(|segment| segment.origin().primary().member().is_some()),
        "invokestatic BCI {bci} dropped its member origin"
    );
    let rendered = body.text_of_bci(bci).join("");
    assert!(
        rendered.contains(qualified),
        "invokestatic at BCI {bci} does not render `{qualified}`:\n{rendered}"
    );
}

fn invokestatic_bcis(bytes: &[u8], method: &str) -> Vec<u32> {
    let mut allowance = budget();
    let facts = class_facts(bytes, &mut allowance).expect("the probe class is readable");
    let header = facts
        .methods
        .iter()
        .find(|member| member.name.to_unicode().ok().as_deref() == Some(method))
        .unwrap_or_else(|| panic!("no method `{method}`"));
    let code =
        method_code_facts(bytes, header, &mut allowance).expect("the method code is readable");
    code.instructions
        .iter()
        .filter(|instruction| instruction.opcode == 0xb8)
        .map(|instruction| instruction.bci)
        .collect()
}

fn aliased_raw<'a>(body: &'a RecoveryReport, raw: &[u8]) -> &'a jarde_java::RenderedName {
    body.aliased_names
        .iter()
        .find(|name| name.raw().is_some_and(|value| value.0.as_slice() == raw))
        .unwrap_or_else(|| panic!("no collision kept raw {raw:?}: {:?}", body.aliased_names))
}

fn assert_field(body: &RecoveryReport, owner: &[u8], name: &[u8], access: &str, descriptor: &[u8]) {
    let field = body
        .fields
        .iter()
        .find(|field| {
            field.is_static
                && field.presented
                && field.access == access
                && field.raw_owner.0.as_slice() == owner
                && field.raw_name.0.as_slice() == name
                && field.raw_descriptor.0.as_slice() == descriptor
        })
        .unwrap_or_else(|| {
            panic!(
                "no presented static {access} {owner:?}.{name:?}: {:?}",
                body.fields
            )
        });
    let segments = body.source_map.direct_of_bci(field.bci);
    assert!(
        !segments.is_empty(),
        "field BCI {} has no direct source segment",
        field.bci
    );
    assert!(
        segments
            .iter()
            .all(|segment| segment.origin().primary().member().is_some()),
        "field BCI {} dropped its member origin",
        field.bci
    );
}

fn assert_only_utf8_windows_changed(before: &[u8], after: &[u8], names: &[(&str, &str)]) {
    assert_eq!(
        before.len(),
        after.len(),
        "a debug-name patch must not move Code or constant-pool links"
    );
    let mut windows = Vec::new();
    for (from, to) in names {
        assert_eq!(
            from.len(),
            to.len(),
            "{from} -> {to} must keep UTF-8 length"
        );
        let from_bytes = from.as_bytes();
        let mut index = 0;
        let mut found = None;
        while index + from_bytes.len() <= before.len() {
            if &before[index..index + from_bytes.len()] == from_bytes {
                assert!(found.is_none(), "{from} is not a unique UTF-8 constant");
                found = Some(index);
                index += from_bytes.len();
            } else {
                index += 1;
            }
        }
        let index = found.unwrap_or_else(|| panic!("{from} is absent"));
        assert_eq!(&after[index..index + to.len()], to.as_bytes());
        windows.push(index..index + from.len());
    }
    let outside: Vec<usize> = before
        .iter()
        .zip(after.iter())
        .enumerate()
        .filter(|(index, (left, right))| {
            left != right && !windows.iter().any(|window| window.contains(index))
        })
        .map(|(index, _)| index)
        .collect();
    assert!(
        outside.is_empty(),
        "the debug-name patch must not move Code or constant-pool links: {outside:?}"
    );
}

fn replace_unique_utf8(bytes: &mut [u8], from: &str, to: &str) {
    assert_eq!(
        from.len(),
        to.len(),
        "a debug-name patch must keep UTF-8 length"
    );
    let from = from.as_bytes();
    let to = to.as_bytes();
    let mut found = None;
    let mut index = 0;
    while index + from.len() <= bytes.len() {
        if &bytes[index..index + from.len()] == from {
            assert!(found.is_none(), "{from:?} is not a unique UTF-8 constant");
            found = Some(index);
            index += from.len();
        } else {
            index += 1;
        }
    }
    let index = found.unwrap_or_else(|| panic!("{from:?} is absent"));
    bytes[index..index + to.len()].copy_from_slice(to);
}

fn run_qualified(scratch: &Path, probe: &Path, support: &Path) -> String {
    let classpath = if probe == support {
        probe.as_os_str().to_owned()
    } else {
        std::env::join_paths([probe, support]).expect("the class path is joinable")
    };
    let output = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(classpath)
        .arg("QualifierRunner")
        .current_dir(scratch)
        .output()
        .expect("execute the qualifier runner");
    assert!(
        output.status.success(),
        "qualifier runner failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the qualifier runner writes UTF-8")
}

fn write_sources(dir: &Path, probe: &str) {
    fs::write(dir.join("TypeQualifierProbe.java"), probe).expect("write the probe source");
    fs::write(dir.join("arg0.java"), ARG0_SOURCE).expect("write arg0 source");
    fs::write(dir.join("arg0_2.java"), ARG0_2_SOURCE).expect("write arg0_2 source");
    fs::write(dir.join("ShadowOther.java"), OTHER_SOURCE).expect("write the helper source");
    fs::write(dir.join("TypeQualifierRunner.java"), RUNNER_SOURCE)
        .expect("write the runner source");
}

fn javac(dir: &Path, probe: &str) {
    fs::create_dir_all(dir).expect("create the javac directory");
    write_sources(dir, probe);
    let output = Command::new("javac")
        .arg("--release")
        .arg("8")
        .arg("-g:none")
        .arg("-d")
        .arg(dir.join("classes"))
        .args([
            "TypeQualifierProbe.java",
            "arg0.java",
            "arg0_2.java",
            "ShadowOther.java",
            "TypeQualifierRunner.java",
        ])
        .current_dir(dir)
        .output()
        .expect("start javac");
    assert!(
        output.status.success(),
        "compiling complete recovered class failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_runner(dir: &Path) -> String {
    let output = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(dir.join("classes"))
        .arg("TypeQualifierRunner")
        .current_dir(dir)
        .output()
        .expect("execute the fixture runner");
    assert!(
        output.status.success(),
        "the fixture runner failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the fixture runner writes UTF-8")
}

#[test]
#[ignore = "requires JDK: compile and execute the original and recovered complete classes"]
fn recovered_complete_class_matches_frozen_original() {
    let report = class_source_of(&open(FIXTURE), RecoveryEvidenceRequest::all());
    all_recovered(&report);
    assert_all_source_map(&report);

    let scratch = Scratch::new();
    let original = scratch.path().join("original");
    let recovered_dir = scratch.path().join("recovered");

    // Compile the helper and runner first, then replace the compiler-produced probe with the
    // exact committed bytes.  The original JVM comparison is therefore against the frozen input.
    javac(&original, PROBE_SOURCE);
    fs::write(original.join("classes/TypeQualifierProbe.class"), FIXTURE)
        .expect("install the committed original class bytes");
    let original_output = run_runner(&original);

    javac(&recovered_dir, &report.text);
    let recovered_output = run_runner(&recovered_dir);

    let expected = concat!(
        "null:own:51:3:7:null\n",
        "null:invoke:32:3:7:null\n",
        "null:read:10:3:7:null\n",
        "null:write:done:9:10:null\n",
        "object:own:51:3:7:70\n",
        "object:invoke:32:3:7:70\n",
        "object:read:10:3:7:70\n",
        "object:write:done:9:10:70\n",
    );
    assert_eq!(original_output, expected, "frozen original JVM output");
    assert_eq!(
        recovered_output, original_output,
        "complete recovered class output"
    );
}
