use super::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const CHILD: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt21-parameterized-parent/outputs/classes/Child.class"
);
const PARENT: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt21-parameterized-parent/outputs/classes/Parent.class"
);

fn limits() -> Limits {
    Limits {
        input_bytes: u64::MAX,
        archive_entries: u64::MAX,
        entry_bytes: u64::MAX,
        read_bytes: u64::MAX,
        class_bytes: u64::MAX,
        attribute_bytes: u64::MAX,
        code_bytes: u64::MAX,
        result_items: u64::MAX,
        output_bytes: u64::MAX,
        class_headers: u64::MAX,
        method_bodies: u64::MAX,
        ir_items: u64::MAX,
        ir_edges: u64::MAX,
        analysis_steps: u64::MAX,
        normalization_clones: u64::MAX,
        nested_depth: u64::MAX,
        dependency_depth: u64::MAX,
        elapsed_millis: u64::MAX,
    }
}

fn jar(include_parent: bool) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    let mut zip = ZipArchiveWriter::new(&mut output);
    let mut entries = vec![(b"dt21parent/Child.class".as_slice(), CHILD)];
    if include_parent {
        entries.push((b"dt21parent/Parent.class".as_slice(), PARENT));
    }
    for (name, bytes) in entries {
        let (mut entry, config) = zip
            .new_file(EntryPath::verbatim(name.to_vec()))
            .compression_method(CompressionMethod::new(0))
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(bytes).unwrap();
        let (_, descriptor) = writer.finish().unwrap();
        entry.finish(descriptor).unwrap();
    }
    zip.finish().unwrap();
    output.into_inner()
}

fn class_source(
    engine: &Engine,
    snapshot: &ArtifactSnapshot,
    budget: &mut Budget,
) -> Result<OperationOutcome<ClassSourceReport>> {
    let environment = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    engine.class_source(
        std::slice::from_ref(snapshot),
        &ClassSourceRequest {
            source_target: crate::SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal("dt21parent/Child"),
            },
            environment,
        },
        budget,
    )
}

fn snapshot(engine: &Engine, budget: &mut Budget, include_parent: bool) -> ArtifactSnapshot {
    engine
        .open(ArtifactInput::bytes(jar(include_parent)), budget)
        .unwrap()
}

#[test]
fn selected_parent_signature_projects_one_direct_string_argument() {
    let engine = Engine::new();
    let mut budget = Budget::new(limits());
    let snapshot = snapshot(&engine, &mut budget, true);
    let OperationOutcome::Performed(report) =
        class_source(&engine, &snapshot, &mut budget).unwrap()
    else {
        panic!("the selected Child class should be presented")
    };
    assert!(
        report
            .text
            .contains("class Child extends dt21parent.Parent<java.lang.String> {")
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    let declaration = report.declaration.unwrap();
    assert_eq!(
        declaration.generic_signature.unwrap().0,
        b"Ldt21parent/Parent<Ljava/lang/String;>;".to_vec()
    );
    assert!(declaration.generic_refusal.is_none());
}

#[test]
fn missing_parent_keeps_the_physical_raw_class_header() {
    let engine = Engine::new();
    let mut budget = Budget::new(limits());
    let snapshot = snapshot(&engine, &mut budget, false);
    let OperationOutcome::Performed(report) =
        class_source(&engine, &snapshot, &mut budget).unwrap()
    else {
        panic!("the physical Child declaration remains reportable")
    };
    assert!(
        report
            .text
            .contains("class Child extends dt21parent.Parent {"),
        "{}",
        report.text
    );
    assert!(report.text.contains("class Signature projection refused"));
    assert_eq!(report.class.class_bytes.length, CHILD.len() as u64);
}

#[test]
fn dependency_budget_stop_does_not_publish_a_partial_generic_header() {
    let engine = Engine::new();
    let mut open_budget = Budget::new(limits());
    let snapshot = snapshot(&engine, &mut open_budget, true);
    let mut limited = limits();
    limited.class_headers = 1;
    let mut budget = Budget::new(limited);
    let outcome = class_source(&engine, &snapshot, &mut budget).unwrap();
    let OperationOutcome::Performed(report) = outcome else {
        panic!("class-source retains the already selected physical declaration")
    };
    assert!(
        report
            .text
            .contains("class Child extends dt21parent.Parent {")
    );
    assert!(!report.text.contains("Parent<java.lang.String>"));
    assert!(report.text.contains("class Signature projection refused"));
    assert!(!matches!(
        report.execution,
        ExecutionReport::Complete { .. }
    ));
    assert_eq!(report.class.class_bytes.length, CHILD.len() as u64);
}

#[test]
fn cancellation_during_parent_proof_does_not_publish_a_generic_header() {
    let engine = Engine::new();
    let mut open_budget = Budget::new(limits());
    let snapshot = snapshot(&engine, &mut open_budget, true);
    let OperationOutcome::Performed(report) =
        class_source(&engine, &snapshot, &mut open_budget).unwrap()
    else {
        panic!("the complete physical Child declaration should be available")
    };
    let mut declaration = report.declaration.unwrap();
    let raw_header = "public class Child extends dt21parent.Parent";
    declaration.declaration = raw_header.to_owned();
    let facts = class_member_facts(CHILD, &mut open_budget).unwrap();
    let pool = class_constant_pool(CHILD, &open_budget).unwrap();
    let error = declaration
        .project_generic_signature(
            jarde_java::class_unit::source_model::ClassGenericSignatureInput {
                source_target: crate::SourceTarget::JAVA_8,
                bytes: CHILD,
                shells: &facts.attributes,
                pool: &pool,
                nesting: &class_source::ClassSourceAssemblyContext::default(),
            },
            &mut open_budget,
            |_, _, _, _| {
                Err(Error::Cancelled {
                    reason: "controlled parent-proof stop".to_owned(),
                })
            },
        )
        .unwrap_err();
    assert!(matches!(error, Error::Cancelled { .. }));
    assert_eq!(declaration.declaration, raw_header);
    assert!(declaration.generic_refusal.is_some());
}
