use super::*;
use jarde_reader::ledger::{OperationLedger, UsageOwner};
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::cell::RefCell;
use std::io::{Cursor, Write};
fn zip_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("the fixture entry starts");
            let mut writer = config.wrap(&mut entry);
            writer
                .write_all(data)
                .expect("the fixture entry is written");
            let (_, descriptor) = writer.finish().expect("the fixture entry closes");
            entry
                .finish(descriptor)
                .expect("the fixture entry finishes");
        }
        archive.finish().expect("the fixture archive finishes");
    }
    output.into_inner()
}

fn basic() -> Vec<u8> {
    zip_of(&[
        (
            b"AnonymousInterfaceBasic.class",
            include_bytes!(
                "../../../tests/fixtures/proved-java-structure/anonymous-interface-basic/AnonymousInterfaceBasic.class"
            ),
        ),
        (
            b"AnonymousInterfaceBasic$1.class",
            include_bytes!(
                "../../../tests/fixtures/proved-java-structure/anonymous-interface-basic/AnonymousInterfaceBasic$1.class"
            ),
        ),
        (
            b"I.class",
            include_bytes!(
                "../../../tests/fixtures/proved-java-structure/anonymous-interface-basic/I.class"
            ),
        ),
    ])
}

thread_local! {
    static CONTROL: RefCell<Option<&'static str>> = const { RefCell::new(None) };
    static OBSERVED: RefCell<Option<Observation>> = const { RefCell::new(None) };
}
struct Observation {
    mode: &'static str,
    text: String,
    methods: serde_json::Value,
    start: Option<(u64, [u64; 6])>,
    points: Vec<(&'static str, Option<(u64, [u64; 6])>)>,
}
fn starts() -> Option<(u64, [u64; 6])> {
    #[cfg(feature = "test-support")]
    {
        Some((
            jarde_reader::observation::snapshot().body_decode_attempts,
            jarde_jvm::observation::snapshot().starts,
        ))
    }
    #[cfg(not(feature = "test-support"))]
    {
        None
    }
}
fn mode() -> Option<&'static str> {
    OBSERVED.with(|x| x.borrow().as_ref().map(|o| o.mode))
}
fn point(name: &'static str) {
    OBSERVED.with(|x| {
        if let Some(o) = x.borrow_mut().as_mut() {
            o.points.push((name, starts()));
        }
    });
}
pub(super) fn at_start(root: &ClassSourceReport) {
    let Some(mode) = CONTROL.with(|x| x.borrow_mut().take()) else {
        return;
    };
    OBSERVED.with(|x| {
        *x.borrow_mut() = Some(Observation {
            mode,
            text: root.text.clone(),
            methods: serde_json::to_value(&root.methods).unwrap(),
            start: starts(),
            points: Vec::new(),
        })
    });
}
pub(super) fn root_nesting(
    value: &class_source::ClassSourceAssemblyContext,
) -> Option<class_source::ClassSourceAssemblyContext> {
    if mode() != Some("root-row") {
        return None;
    }
    let mut value = value.clone();
    value
        .resolved_inner_classes
        .push(value.resolved_inner_classes[0].clone());
    Some(value)
}
pub(super) fn child_facts(mut facts: ClassMemberFacts) -> ClassMemberFacts {
    point("child-read");
    match mode() {
        Some("child-fields") => facts.field_count = 1,
        Some("contract-method") => {
            facts
                .methods
                .iter_mut()
                .find(|m| m.name.raw().0 != b"<init>")
                .unwrap()
                .name = JvmString::from_unicode("wrong")
        }
        _ => {}
    }
    facts
}
pub(super) fn child_nesting(
    mut value: class_source::ClassSourceAssemblyContext,
) -> class_source::ClassSourceAssemblyContext {
    point("child-nesting");
    if mode() == Some("child-row") {
        value
            .resolved_inner_classes
            .push(value.resolved_inner_classes[0].clone());
    }
    value
}
pub(super) fn prepared(
    mut child: ClassSourceReport,
    mut asts: Vec<(
        PhysicalMethodId,
        jarde_java::report::ClassSourceMethodAst,
        Option<jarde_java::report::GenericConstructorCandidate>,
        Option<jarde_java::report::AnonymousAllocationScan>,
    )>,
) -> (
    ClassSourceReport,
    Vec<(
        PhysicalMethodId,
        jarde_java::report::ClassSourceMethodAst,
        Option<jarde_java::report::GenericConstructorCandidate>,
        Option<jarde_java::report::AnonymousAllocationScan>,
    )>,
) {
    point("prepared");
    match mode() {
        Some("method-declaration") => {
            child
                .methods
                .iter_mut()
                .find(|m| m.item.name.raw().0 != b"<init>")
                .unwrap()
                .declaration = None
        }
        Some("method-marker") => child
            .methods
            .iter_mut()
            .find(|m| m.item.name.raw().0 != b"<init>")
            .unwrap()
            .markers
            .push("// CC refusal".into()),
        Some("constructor-ast") => {
            asts.iter_mut()
                .find(|(m, _, _, _)| m.name.0 == b"<init>")
                .unwrap()
                .2 = None
        }
        _ => {}
    }
    (child, asts)
}
pub(super) fn at_emit(budget: &mut Budget) {
    if let Some(mode @ ("output" | "cancel" | "elapsed")) = mode() {
        let mut limits = budget.limits().clone();
        if mode == "output" {
            limits.output_bytes = 0;
        }
        if mode == "elapsed" {
            limits.elapsed_millis = 0;
        }
        if mode == "cancel" {
            budget.cancellation_token().cancel();
        }
        let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
        budget.with_ledger(OperationLedger::new(&entry), UsageOwner::Methods);
    }
    point("emit");
}
fn run(mode: &'static str, jar: &[u8], name: &str) -> (ClassSourceReport, Observation) {
    let mut budget = task_budget(&[]).unwrap();
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".into()),
        },
    };
    CONTROL.with(|x| *x.borrow_mut() = Some(mode));
    let OperationOutcome::Performed(report) = engine
        .class_source_with_evidence(
            &[snapshot],
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    else {
        panic!("selected root did not run")
    };
    let o = OBSERVED
        .with(|x| x.borrow_mut().take())
        .expect("actual interface entry reached");
    CONTROL.with(|x| *x.borrow_mut() = None);
    (report, o)
}
const INTERFACE: &[u8] =
    include_bytes!("../../../tests/fixtures/s1-raw-anonymous/interface-supp/input.jar");
fn delta(
    before: Option<(u64, [u64; 6])>,
    after: Option<(u64, [u64; 6])>,
) -> Option<(u64, [u64; 6])> {
    before
        .zip(after)
        .map(|(a, b)| (b.0 - a.0, std::array::from_fn(|i| b.1[i] - a.1[i])))
}
fn record(report: &ClassSourceReport, o: &Observation) {
    println!(
        "CC_INTERFACE_CONTROL {}",
        serde_json::json!({"mode":o.mode,"text":report.text,"projection":report.anonymous_interface_projection,"execution":report.execution,"diagnostics":report.diagnostics,"usage":report.usage,"points":o.points.iter().map(|(n,v)|(*n,delta(o.start,*v))).collect::<Vec<_>>(),"after":delta(o.start,starts()),"physical_methods_unchanged":serde_json::to_value(&report.methods).unwrap()==o.methods})
    );
}
#[test]
fn cc_interface_existing_no_capture_outer_and_nested_paths_remain_projected() {
    let basic = basic();
    for (jar, name) in [
        (basic.as_slice(), "AnonymousInterfaceBasic"),
        (INTERFACE, "p/Use"),
        (
            include_bytes!("../../../tests/fixtures/s1-raw-anonymous/outer-supp/input.jar")
                .as_slice(),
            "p/𐐀Inner",
        ),
        (
            include_bytes!("../../../tests/fixtures/s1-raw-anonymous/nested-root/input.jar")
                .as_slice(),
            "p/𐐀Nested",
        ),
    ] {
        let (report, o) = run("positive", jar, name);
        assert!(
            matches!(&report.anonymous_interface_projection,class_source::ClassSourceAnonymousInterfaceProjection::Projected{derived} if !derived.is_empty())
        );
        record(&report, &o);
    }
}
#[test]
fn cc_interface_early_and_late_refusals_never_publish_partial_source() {
    for mode in [
        "root-row",
        "child-row",
        "child-fields",
        "contract-method",
        "method-declaration",
        "constructor-ast",
        "method-marker",
    ] {
        let (report, o) = run(mode, &basic(), "AnonymousInterfaceBasic");
        assert!(
            matches!(
                report.anonymous_interface_projection,
                class_source::ClassSourceAnonymousInterfaceProjection::Refused { .. }
            ),
            "{mode}"
        );
        assert_eq!(report.text, o.text, "{mode}");
        assert_eq!(
            serde_json::to_value(&report.methods).unwrap(),
            o.methods,
            "{mode}"
        );
        if matches!(
            mode,
            "root-row" | "child-row" | "child-fields" | "contract-method"
        ) {
            if let Some((body, ir)) = delta(o.start, starts()) {
                assert_eq!((body, ir), (0, [0; 6]), "{mode}");
            }
        }
        record(&report, &o);
    }
}
#[test]
fn cc_interface_emission_stops_keep_physical_prefix_and_end_actual_body_work() {
    for mode in ["output", "cancel", "elapsed"] {
        let (report, o) = run(mode, &basic(), "AnonymousInterfaceBasic");
        assert!(matches!(
            report.anonymous_interface_projection,
            class_source::ClassSourceAnonymousInterfaceProjection::Refused { .. }
        ));
        assert_eq!(report.text, o.text);
        assert_eq!(serde_json::to_value(&report.methods).unwrap(), o.methods);
        let before = o.points.iter().find(|(n, _)| *n == "emit").unwrap().1;
        if let Some((body, ir)) = delta(before, starts()) {
            assert_eq!((body, ir), (0, [0; 6]));
        }
        record(&report, &o);
    }
}
