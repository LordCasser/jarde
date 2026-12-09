//! Ordinary-class static field projection and whole-group refusal boundaries.

use jarde::*;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::slice;

const FIELD_ORDER: &str = include_str!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/em06-field-init/input/em06/FieldOrder.java"
);
const NEGATIVES: &str = r#"
class Missing { static String a; static String b = next(); static String next() { return "b"; } }
class Duplicate { static String a; static { a = next(); a = next(); } static String next() { return "a"; } }
class Extra { static String a; static { tick(); a = next(); } static void tick() {} static String next() { return "a"; } }
class Forward { static String a = Forward.b; static String b = next(); static String next() { return "b"; } }
class Constant { static final int K = 7; static String a = next(); static String next() { return "a"; } }
class Handler { static String a; static { try { a = next(); } catch (RuntimeException ex) { a = "x"; } } static String next() { return "a"; } }
"#;

const NONFINAL_RUNTIME: &str = r#"
class NonfinalRuntime {
    static int trace = 0;
    static byte[] marks = new byte[] { (byte) mark(), (byte) (trace + 2) };
    static int mark() { System.out.print("M"); return 7; }
}
"#;

const FINAL_RUNTIME: &str = r#"
class FinalRuntime { static final int value; static { value = 7; } }
"#;

fn budget() -> Budget {
    task_budget(&[]).expect("bounded default budget")
}

fn compile(directory: &Path, file: &str, source: &str) {
    let path = directory.join(file);
    fs::write(&path, source).expect("write Java source");
    let result = Command::new("javac")
        .args(["--release", "8", "-g:none", "-d"])
        .arg(directory)
        .arg(&path)
        .output()
        .expect("JDK javac available");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn outcome(
    bytes: &[u8],
    class: &str,
    run_budget: &mut Budget,
) -> OperationOutcome<ClassSourceReport> {
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("compiled class opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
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
    Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            run_budget,
        )
        .expect("one class-source response")
}

fn report(bytes: &[u8], class: &str) -> ClassSourceReport {
    let OperationOutcome::Performed(report) = outcome(bytes, class, &mut budget()) else {
        panic!("compiled class must complete")
    };
    report
}

fn no_projected_fields(report: &ClassSourceReport) {
    assert!(matches!(
        report.initializer_proof,
        ClassSourceInitializerProof::Refused { .. }
    ));
    assert!(report.fields.iter().all(|field| {
        field.item.access_flags & 0x0008 == 0
            || field.item.name.raw().0 == b"K"
            || field
                .declaration
                .as_ref()
                .is_some_and(|text| !text.contains(" = "))
    }));
    assert!(
        report
            .methods
            .iter()
            .any(|method| method.item.identity.name.0 == b"<clinit>")
    );
}

#[test]
fn ordinary_class_without_clinit_has_no_initializer_group() {
    let dir = std::env::temp_dir().join(format!("jarde-em06-absent-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    compile(
        &dir,
        "NoInitializer.java",
        "class NoInitializer { static int value; }",
    );
    let bytes = fs::read(dir.join("NoInitializer.class")).expect("compiled class");
    let report = report(&bytes, "NoInitializer");
    assert!(matches!(
        report.initializer_proof,
        ClassSourceInitializerProof::NotApplicable
    ));
    assert!(report.text.contains("static int value;"));
    assert!(!report.text.contains("static {"));
    fs::remove_dir_all(dir).expect("remove scratch directory");
}

#[test]
fn em06_projects_only_the_complete_static_chain() {
    let dir = std::env::temp_dir().join(format!("jarde-em06-positive-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    compile(&dir, "FieldOrder.java", FIELD_ORDER);
    let bytes = fs::read(dir.join("em06/FieldOrder.class")).expect("compiled class");
    let report = report(&bytes, "em06/FieldOrder");
    let ClassSourceInitializerProof::Proved { fields } = &report.initializer_proof else {
        panic!("EM-06 static group refused: {:?}", report.initializer_proof)
    };
    assert_eq!(fields.len(), 5);
    assert_eq!(
        report
            .fields
            .iter()
            .map(|field| String::from_utf8_lossy(&field.item.name.raw().0).into_owned())
            .collect::<Vec<_>>(),
        ["trace", "a", "b", "c", "result", "state", "field"]
    );
    let source = &report.text;
    let positions = [" trace = ", " a = ", " b = ", " c = ", " result = "]
        .map(|needle| source.find(needle).expect("static declaration initializer"));
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(!source.contains("static {"));
    assert!(source.contains("field = this.initField()") || source.contains("field = initField()"));
    assert!(!source.contains("int field = "));
    let clinit = report
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"<clinit>")
        .unwrap();
    let ClassSourceOutcome::Recovered { report: body, .. } = &clinit.outcome else {
        panic!("the physical initializer remains recovered")
    };
    assert!(!body.source_map.of_bci(fields[0].write_bci).is_empty());
    assert!(clinit.text.contains("static {"));
    fs::remove_dir_all(dir).expect("remove scratch directory");
}

#[test]
fn nonfinal_runtime_constant_keeps_its_phase_in_an_ordered_static_group() {
    let dir = std::env::temp_dir().join(format!("jarde-em06-nonfinal-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    compile(&dir, "NonfinalRuntime.java", NONFINAL_RUNTIME);
    let bytes = fs::read(dir.join("NonfinalRuntime.class")).expect("compiled class");
    let report = report(&bytes, "NonfinalRuntime");
    let ClassSourceInitializerProof::Proved { fields } = &report.initializer_proof else {
        panic!(
            "nonfinal runtime initializer group refused: {:?}",
            report.initializer_proof
        )
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(
        fields
            .iter()
            .map(|field| field.write_order)
            .collect::<Vec<_>>(),
        [0, 1]
    );

    let trace = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"trace")
        .unwrap();
    let marks = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"marks")
        .unwrap();
    assert_eq!(
        fields
            .iter()
            .map(|proof| proof.field_index)
            .collect::<Vec<_>>(),
        vec![trace.item.index, marks.item.index]
    );
    assert_eq!(trace.item.access_flags & 0x0010, 0, "trace stays nonfinal");
    assert!(trace.declaration.as_deref().unwrap().contains("trace = 0"));
    assert!(
        marks
            .declaration
            .as_deref()
            .unwrap()
            .contains("byte[] marks =")
    );
    assert!(marks.declaration.as_deref().unwrap().contains("mark()"));
    assert_eq!(report.text.matches("trace = 0").count(), 1);
    assert_eq!(report.text.matches("marks = ").count(), 1);
    assert!(!report.text.contains("static {"), "{}", report.text);

    let clinit = report
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"<clinit>")
        .expect("physical <clinit> remains in the class report");
    let ClassSourceOutcome::Recovered { report: body, .. } = &clinit.outcome else {
        panic!("the physical initializer remains recovered")
    };
    assert_eq!(clinit.text.matches("static {").count(), 1);
    for proof in fields {
        assert!(
            !body.source_map.of_bci(proof.write_bci).is_empty(),
            "physical write BCI {} remains anchored",
            proof.write_bci
        );
    }
    assert!(
        report
            .methods
            .iter()
            .any(|method| method.item.identity.name.0 == b"mark")
    );
    fs::remove_dir_all(dir).expect("remove scratch directory");
}

#[test]
fn final_runtime_constant_without_constant_value_still_refuses_phase_change() {
    let dir = std::env::temp_dir().join(format!("jarde-em06-final-phase-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    compile(&dir, "FinalRuntime.java", FINAL_RUNTIME);
    let bytes = fs::read(dir.join("FinalRuntime.class")).expect("compiled class");
    let report = report(&bytes, "FinalRuntime");
    let ClassSourceInitializerProof::Refused { reason } = &report.initializer_proof else {
        panic!(
            "blank-final runtime constant must remain in <clinit>: {:?}",
            report.initializer_proof
        )
    };
    assert!(
        reason.contains("constant expression") && reason.contains("initialization phase"),
        "{reason}"
    );
    let value = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"value")
        .unwrap();
    assert_ne!(value.item.access_flags & 0x0010, 0, "value remains final");
    assert!(
        value
            .declaration
            .as_deref()
            .is_some_and(|text| !text.contains(" = "))
    );
    assert!(report.text.contains("final int value;"));
    assert!(report.text.contains("static {"));
    assert!(report.text.contains("value = 7"), "{}", report.text);

    let clinit = report
        .methods
        .iter()
        .find(|method| method.item.identity.name.0 == b"<clinit>")
        .expect("physical <clinit> is retained");
    let ClassSourceOutcome::Recovered { report: body, .. } = &clinit.outcome else {
        panic!("physical <clinit> remains recoverable")
    };
    assert!(clinit.text.contains("static {"));
    assert!(clinit.text.contains("value = 7"));
    assert!(
        !body.source_map.segments().is_empty(),
        "physical initializer keeps source origins"
    );
    fs::remove_dir_all(dir).expect("remove scratch directory");
}

#[test]
fn incomplete_or_unsafe_static_groups_remain_in_clinit() {
    let dir = std::env::temp_dir().join(format!("jarde-em06-negative-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    compile(&dir, "NegativeCases.java", NEGATIVES);
    for class in [
        "Missing",
        "Duplicate",
        "Extra",
        "Forward",
        "Constant",
        "Handler",
    ] {
        let bytes = fs::read(dir.join(format!("{class}.class"))).expect("compiled negative class");
        let report = report(&bytes, class);
        no_projected_fields(&report);
        assert!(report.text.contains("static {"), "{class}: {}", report.text);
    }
    fs::remove_dir_all(dir).expect("remove scratch directory");
}

#[test]
fn output_stop_and_cancellation_do_not_commit_a_prefix() {
    let dir = std::env::temp_dir().join(format!("jarde-em06-stop-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch directory");
    compile(&dir, "FieldOrder.java", FIELD_ORDER);
    let bytes = fs::read(dir.join("em06/FieldOrder.class")).expect("compiled class");
    let complete = report(&bytes, "em06/FieldOrder");
    let mut limits = complete.limits.clone();
    limits.output_bytes = complete.usage.output_bytes.saturating_sub(1);
    let OperationOutcome::Performed(stopped) =
        outcome(&bytes, "em06/FieldOrder", &mut Budget::new(limits))
    else {
        panic!("output stop retains class report")
    };
    assert!(matches!(stopped.execution, ExecutionReport::Partial { .. }));
    assert!(stopped.fields.iter().all(|field| {
        field
            .declaration
            .as_ref()
            .is_none_or(|text| !text.contains(" = "))
    }));
    let mut limits = complete.limits.clone();
    limits.ir_items = complete.usage.ir_items.saturating_sub(1);
    let OperationOutcome::Performed(stopped) =
        outcome(&bytes, "em06/FieldOrder", &mut Budget::new(limits))
    else {
        panic!("proof-stage IR stop retains class report")
    };
    assert!(matches!(
        stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::IrItems
            },
            ..
        }
    ));
    // The static group was proved before the optional class map stopped, so the whole
    // projection stays committed exactly as in the complete run; only the map is partial.
    assert_eq!(stopped.initializer_proof, complete.initializer_proof);
    assert_eq!(stopped.text, complete.text);
    assert_eq!(stopped.fields.len(), complete.fields.len());
    assert!(
        stopped
            .fields
            .iter()
            .zip(&complete.fields)
            .all(|(stopped, full)| stopped.declaration == full.declaration)
    );
    assert!(matches!(
        stopped.class_map.state(),
        ClassSourceMapState::Partial {
            omitted_records: 1,
            ..
        }
    ));
    assert_eq!(
        stopped
            .class_map
            .gaps()
            .iter()
            .filter(|gap| gap.kind == ClassSourceMapGapKind::MappingBudgetTruncated)
            .count(),
        1
    );
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = outcome(
        &bytes,
        "em06/FieldOrder",
        &mut Budget::with_cancellation_token(complete.limits, token),
    );
    assert!(matches!(cancelled, OperationOutcome::Incomplete(_)));
    fs::remove_dir_all(dir).expect("remove scratch directory");
}
