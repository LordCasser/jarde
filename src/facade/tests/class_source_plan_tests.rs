use super::{
    CandidatePlan, ClassModificationPlan, ClassSourceReport, Declaration, Edit, Engine,
    FirstPassBoundary, PhysicalDefinitionId, Placement, ProjectionKind, RelatedUses,
};
use crate::{
    ArtifactInput, ClassNameQuery, ClassRef, ClassSourceRequest, EnvironmentPolicy,
    EnvironmentRequest, LayoutMode, LoaderId, OperationOutcome, PhysicalScope, RuntimeProfile,
    SourceTarget,
};
use jarde_java::class_unit::plan::Receipt;
use jarde_reader::model::MemberKey;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::cell::RefCell;
use std::fs;
use std::io::{Cursor, Write};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static DEPTH: RefCell<usize> = const { RefCell::new(0) };
    static OBSERVED: RefCell<Vec<Receipt>> = const { RefCell::new(Vec::new()) };
    static INJECT: RefCell<Option<FirstPassBoundary>> = const { RefCell::new(None) };
    static POST_INJECT: RefCell<Option<ProjectionKind>> = const { RefCell::new(None) };
}

pub(crate) struct Observation {
    _private: (),
}

impl Observation {
    pub(crate) fn enter() -> Self {
        DEPTH.with(|depth| {
            let mut depth = depth.borrow_mut();
            if *depth == 0 {
                OBSERVED.with(|observed| observed.borrow_mut().clear());
            }
            *depth += 1;
        });
        Self { _private: () }
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        DEPTH.with(|depth| {
            let mut depth = depth.borrow_mut();
            *depth = depth.saturating_sub(1);
        });
    }
}

pub(crate) fn record(plan: ClassModificationPlan) {
    DEPTH.with(|depth| {
        if *depth.borrow() == 1 {
            OBSERVED.with(|observed| *observed.borrow_mut() = plan.committed().to_vec());
        }
    });
}

pub(crate) fn before_boundary(
    boundary: FirstPassBoundary,
    definition: &PhysicalDefinitionId,
    plan: &mut ClassModificationPlan,
    candidate: &CandidatePlan<()>,
) {
    let armed = INJECT.with(|slot| {
        let armed = slot.borrow().as_ref() == Some(&boundary);
        if armed {
            *slot.borrow_mut() = None;
        }
        armed
    });
    if !armed {
        return;
    }
    let Some(edit) = candidate
        .edits
        .iter()
        .find(|edit| matches!(edit, Edit::Hide { .. } | Edit::Write { .. }))
    else {
        return;
    };
    let edit = edit.clone();
    let primary = match &edit {
        Edit::Hide { target, .. } => target.clone(),
        Edit::Write { slot, .. } => slot.owner_declaration(),
        Edit::Marker { .. } => Declaration::Class(definition.clone()),
    };
    let _ = plan.commit(CandidatePlan {
        channel: ProjectionKind::MemberFamily,
        primary,
        uses: RelatedUses::NoAffectedUses,
        effects: Vec::new(),
        dependencies: Vec::new(),
        edits: vec![edit],
        placement: Placement::MemberSlots,
        require_closed_uses: false,
    });
}

/// Pre-claims the post-assembly candidate's target as hidden, so the real commit is refused
/// without installing its text. A composing write does not get past a hide.
pub(crate) fn before_post_assembly(
    channel: ProjectionKind,
    plan: &mut ClassModificationPlan,
    candidate: &CandidatePlan<()>,
) {
    let armed = POST_INJECT.with(|slot| {
        let armed = slot.borrow().as_ref() == Some(&channel);
        if armed {
            *slot.borrow_mut() = None;
        }
        armed
    });
    if !armed {
        return;
    }
    let Some(target) = candidate.edits.iter().find_map(|edit| match edit {
        Edit::Hide { target, .. } => Some(target.clone()),
        Edit::Write { slot, .. } => Some(slot.owner_declaration()),
        Edit::Marker { .. } => None,
    }) else {
        return;
    };
    let _ = plan.commit(CandidatePlan::<()> {
        channel: ProjectionKind::MemberFamily,
        primary: target.clone(),
        uses: RelatedUses::NoAffectedUses,
        effects: Vec::new(),
        dependencies: Vec::new(),
        edits: vec![Edit::Hide {
            target,
            rendering: jarde_java::class_unit::plan::HiddenRendering::Omitted,
            origins: Vec::new(),
        }],
        placement: Placement::MemberSlots,
        require_closed_uses: false,
    });
}

fn arm(boundary: FirstPassBoundary) {
    INJECT.with(|slot| *slot.borrow_mut() = Some(boundary));
}

fn arm_post(channel: ProjectionKind) {
    POST_INJECT.with(|slot| *slot.borrow_mut() = Some(channel));
}

fn disarm() {
    INJECT.with(|slot| *slot.borrow_mut() = None);
    POST_INJECT.with(|slot| *slot.borrow_mut() = None);
}

fn observed() -> Vec<Receipt> {
    OBSERVED.with(|observed| observed.borrow().clone())
}

struct Disarm;
impl Drop for Disarm {
    fn drop(&mut self) {
        disarm();
    }
}

static NEXT: AtomicU64 = AtomicU64::new(0);

fn compiled(name: &str, text: &str) -> Vec<u8> {
    compiled_classes(name, text)
        .into_iter()
        .find(|(class_name, _)| class_name == &format!("{name}.class"))
        .map(|(_, bytes)| bytes)
        .unwrap()
}

fn compiled_classes(name: &str, text: &str) -> Vec<(String, Vec<u8>)> {
    let dir = std::env::temp_dir().join(format!(
        "jarde-plan-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let java = dir.join(format!("{name}.java"));
    fs::write(&java, text).unwrap();
    let result = Command::new("javac")
        .args(["--release", "8", "-g", "-parameters", "-d"])
        .arg(&dir)
        .arg(&java)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut classes = Vec::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        let file_name = entry.file_name().into_string().unwrap();
        if file_name.ends_with(".class") {
            classes.push((file_name, fs::read(entry.path()).unwrap()));
        }
    }
    fs::remove_dir_all(dir).unwrap();
    classes
}

fn source(bytes: &[u8], name: &str) -> (ClassSourceReport, Vec<Receipt>) {
    let mut budget = crate::task_budget(&[]).unwrap();
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .unwrap();
    let request = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::SingleClass,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: jarde_reader::view::MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let _resolved = request.build(std::slice::from_ref(&snapshot)).unwrap();
    let OperationOutcome::Performed(report) = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(name),
                },
                environment: request,
            },
            &mut budget,
        )
        .unwrap()
    else {
        panic!("class must be unique");
    };
    let _ = budget;
    (report, observed())
}

fn source_jar(classes: &[(String, Vec<u8>)], name: &str) -> (ClassSourceReport, Vec<Receipt>) {
    let mut output = Cursor::new(Vec::new());
    let mut zip = ZipArchiveWriter::new(&mut output);
    for (class_name, bytes) in classes {
        let (mut entry, config) = zip
            .new_file(EntryPath::verbatim(class_name.clone().into_bytes()))
            .compression_method(CompressionMethod::new(0))
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(bytes).unwrap();
        let (_, descriptor) = writer.finish().unwrap();
        entry.finish(descriptor).unwrap();
    }
    zip.finish().unwrap();
    let mut budget = crate::task_budget(&[]).unwrap();
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(output.into_inner()), &mut budget)
        .unwrap();
    let request = EnvironmentRequest {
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
    let _resolved = request.build(std::slice::from_ref(&snapshot)).unwrap();
    let OperationOutcome::Performed(report) = engine
        .class_source(
            std::slice::from_ref(&snapshot),
            &ClassSourceRequest {
                source_target: SourceTarget::JAVA_8,
                class: ClassRef::Name {
                    class: ClassNameQuery::internal(name),
                },
                environment: request,
            },
            &mut budget,
        )
        .unwrap()
    else {
        panic!("class must be unique");
    };
    let _ = budget;
    (report, observed())
}

fn channel<'a>(receipts: &'a [Receipt], kind: ProjectionKind) -> Vec<&'a Receipt> {
    receipts
        .iter()
        .filter(|receipt| receipt.channel == kind)
        .collect()
}

#[test]
fn array_helper_receipt_names_the_helper_its_callers_and_their_sites() {
    let _guard = Disarm;
    let bytes = compiled(
        "PlanArray",
        "import java.util.function.IntFunction; class PlanArray { static IntFunction<int[]> factory(){ return int[]::new; } }",
    );
    let (report, receipts) = source(&bytes, "PlanArray");
    let helpers = channel(&receipts, ProjectionKind::ArrayConstructorHelper);
    assert!(
        helpers.is_empty(),
        "a standalone class is not a closed jar, so the helper is not omitted:\n{}\n{receipts:?}",
        report.text
    );
    assert!(
        !report.text.contains("array-constructor site(s)"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("int[]::new"), "{}", report.text);
    assert!(
        report.text.contains("lambda$factory$0"),
        "the physical helper stays in the text:\n{}",
        report.text
    );
    assert!(!report.text.contains("omitted physical helper"));
}

#[test]
fn assert_receipt_names_the_switch_field_its_guards_and_effects() {
    let _guard = Disarm;
    let bytes = compiled(
        "PlanAssert",
        "class PlanAssert { static void check(boolean ok){ assert ok; } }",
    );
    let (report, receipts) = source(&bytes, "PlanAssert");
    let asserts = channel(&receipts, ProjectionKind::AssertStatement);
    assert_eq!(
        asserts.len(),
        1,
        "text:\n{}\nreceipts: {receipts:?}",
        report.text
    );
    let receipt = asserts[0];
    match &receipt.primary {
        Declaration::Field { id, .. } => match &id.member {
            MemberKey::Field { name, .. } => {
                assert_eq!(name.0.as_slice(), b"$assertionsDisabled")
            }
            other => panic!("assert primary is not a field: {other:?}"),
        },
        other => panic!("assert primary is not the switch field: {other:?}"),
    }
    assert!(receipt.hidden_targets.iter().any(|(target, _)| matches!(
        target,
        Declaration::Field { id, .. }
            if matches!(
                &id.member,
                MemberKey::Field { name, .. } if name.0.as_slice() == b"$assertionsDisabled"
            )
    )));
    assert!(
        receipt
            .written_slots
            .iter()
            .any(|slot| { matches!(slot, jarde_java::class_unit::plan::Slot::MethodBody { .. }) })
    );
    assert!(receipt.effects.iter().any(|effect| {
        matches!(
            effect.kind,
            jarde_java::class_unit::plan::EffectKind::GuardCheckOrder
                | jarde_java::class_unit::plan::EffectKind::ClinitWriteOrder
        )
    }));
    match &receipt.uses {
        RelatedUses::Closed { sites, .. } => assert!(!sites.is_empty(), "{receipt:?}"),
        other => panic!("assert uses are not closed: {other:?}"),
    }
    assert!(!report.text.contains("$assertionsDisabled"));
    assert!(report.text.contains("assert ok;"));
}

#[test]
fn injected_conflict_refuses_one_group_and_keeps_the_earlier_group() {
    let _guard = Disarm;
    let bytes = compiled(
        "PlanBoth",
        "import java.util.function.IntFunction; class PlanBoth { static int value; static { value = 1; } static IntFunction<int[]> factory(){ return int[]::new; } }",
    );
    let (baseline, baseline_receipts) = source(&bytes, "PlanBoth");
    let baseline_static = channel(&baseline_receipts, ProjectionKind::StaticInitializer);
    let baseline_array = channel(&baseline_receipts, ProjectionKind::ArrayConstructorHelper);
    assert_eq!(
        baseline_static.len(),
        1,
        "static group missing:\n{}\n{baseline_receipts:?}",
        baseline.text
    );
    assert!(
        baseline_array.is_empty(),
        "a standalone class keeps the array helper instead of omitting it:\n{}\n{baseline_receipts:?}",
        baseline.text
    );
    assert!(
        !baseline.text.contains("array-constructor site(s)"),
        "{}",
        baseline.text
    );
    assert!(
        baseline.text.contains("lambda$"),
        "the physical helper stays in the text:\n{}",
        baseline.text
    );

    arm(FirstPassBoundary::ArrayConstructorHelper);
    let (refused, refused_receipts) = source(&bytes, "PlanBoth");
    assert!(
        channel(&refused_receipts, ProjectionKind::ArrayConstructorHelper).is_empty(),
        "refused array receipts: {refused_receipts:?}\n{}",
        refused.text
    );
    assert!(!refused.text.contains("array-constructor site(s)"));
    assert!(refused.text.contains("lambda$"));
    let kept = channel(&refused_receipts, ProjectionKind::StaticInitializer);
    assert_eq!(kept.len(), 1, "{refused_receipts:?}");
    assert_eq!(kept[0].written_slots, baseline_static[0].written_slots);
    assert_eq!(kept[0].hidden_targets, baseline_static[0].hidden_targets);
    assert_eq!(kept[0].origins, baseline_static[0].origins);
    assert_eq!(
        refused
            .fields
            .iter()
            .map(|field| field.declaration.clone())
            .collect::<Vec<_>>(),
        baseline
            .fields
            .iter()
            .map(|field| field.declaration.clone())
            .collect::<Vec<_>>()
    );

    let assert_classes = compiled_classes(
        "PlanSwitchAssert",
        "enum PlanColor { RED } class PlanSwitchAssert { static int pick(PlanColor color){ switch(color){ case RED: return 1; default: return 0; } } static void check(boolean ok){ assert ok; } }",
    );
    let (both, both_receipts) = source_jar(&assert_classes, "PlanSwitchAssert");
    let earlier = channel(&both_receipts, ProjectionKind::EnumSwitch);
    let asserted = channel(&both_receipts, ProjectionKind::AssertStatement);
    assert_eq!(
        earlier.len(),
        1,
        "enum switch missing:\n{}\n{both_receipts:?}",
        both.text
    );
    assert_eq!(
        asserted.len(),
        1,
        "assert missing:\n{}\n{both_receipts:?}",
        both.text
    );
    arm(FirstPassBoundary::AssertStatement);
    let (kept_switch, kept_receipts) = source_jar(&assert_classes, "PlanSwitchAssert");
    assert!(channel(&kept_receipts, ProjectionKind::AssertStatement).is_empty());
    assert!(kept_switch.text.contains("$assertionsDisabled"));
    assert!(!kept_switch.text.contains("assert ok;"));
    assert!(
        kept_switch
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "class_projection_conflict"),
        "first-pass assert conflict must emit class_projection_conflict: {:?}",
        kept_switch.diagnostics
    );
    assert!(
        matches!(
            kept_switch.execution,
            jarde_reader::model::ExecutionReport::Partial {
                reason: jarde_reader::model::TerminationReason::Unsupported { ref code },
                ..
            } if code == "independent_commit_kept"
        ),
        "keeping earlier independent enum switch must mark Partial: {:?}",
        kept_switch.execution
    );
    let switch_receipt = channel(&kept_receipts, ProjectionKind::EnumSwitch);
    assert_eq!(switch_receipt.len(), 1, "{kept_receipts:?}");
    assert_eq!(switch_receipt[0].written_slots, earlier[0].written_slots);
    assert_eq!(switch_receipt[0].hidden_targets, earlier[0].hidden_targets);
    assert_eq!(switch_receipt[0].origins, earlier[0].origins);
    assert_eq!(switch_receipt[0].markers, earlier[0].markers);
    let pick = |report: &ClassSourceReport| {
        report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == b"pick")
            .map(|method| method.text.clone())
    };
    assert_eq!(pick(&kept_switch), pick(&both));
}

fn double_brace_expressions(report: &ClassSourceReport) -> Vec<String> {
    let crate::ClassSourceAnonymousInterfaceProjection::Projected { derived } =
        &report.anonymous_interface_projection
    else {
        panic!(
            "double-brace projection missing:\n{}\n{:?}",
            report.text, report.anonymous_interface_projection
        );
    };
    derived
        .iter()
        .map(|projection| {
            let slice = report
                .text
                .get(projection.start..projection.end)
                .unwrap_or("");
            assert_eq!(
                projection.kind,
                crate::class_source::MemberFamilyDerivedKind::NestedAnonymousExpression,
                "{projection:?}\n{}",
                report.text
            );
            assert!(
                slice.starts_with("new java.util.ArrayList"),
                "derived {projection:?} slices {slice:?}\n{}",
                report.text
            );
            slice.to_owned()
        })
        .collect()
}

#[test]
fn double_brace_receipts_name_the_allocation_and_slice_the_expression() {
    let _guard = Disarm;
    let dbs = source_jar(
        &[
            (
                "DBS.class".to_owned(),
                include_bytes!(
                    "../../../tests/fixtures/proved-java-structure/double-brace-allocation-site/v8/controls/single-site/DBS.class"
                )
                .to_vec(),
            ),
            (
                "DBS$1.class".to_owned(),
                include_bytes!(
                    "../../../tests/fixtures/proved-java-structure/double-brace-allocation-site/v8/controls/single-site/DBS$1.class"
                )
                .to_vec(),
            ),
        ],
        "DBS",
    );
    let expressions = double_brace_expressions(&dbs.0);
    assert_eq!(expressions.len(), 1, "{expressions:?}\n{}", dbs.0.text);
    let braces = channel(&dbs.1, ProjectionKind::DoubleBrace);
    assert_eq!(braces.len(), 1, "{:?}\n{}", dbs.1, dbs.0.text);
    assert!(matches!(braces[0].primary, Declaration::Method { .. }));
    assert!(
        braces[0]
            .written_slots
            .iter()
            .any(|slot| { matches!(slot, jarde_java::class_unit::plan::Slot::MethodBody { .. }) })
    );
    assert!(braces[0].hidden_targets.iter().any(|(target, rendering)| {
        matches!(
            (target, rendering),
            (
                Declaration::Child(_),
                jarde_java::class_unit::plan::HiddenRendering::Omitted
            )
        )
    }));

    let db = source_jar(
        &[
            (
                "DB.class".to_owned(),
                include_bytes!(
                    "../../../tests/fixtures/proved-java-structure/double-brace-capture/v8/DB.class"
                )
                .to_vec(),
            ),
            (
                "DB$1.class".to_owned(),
                include_bytes!(
                    "../../../tests/fixtures/proved-java-structure/double-brace-capture/v8/DB$1.class"
                )
                .to_vec(),
            ),
            (
                "DB$2.class".to_owned(),
                include_bytes!(
                    "../../../tests/fixtures/proved-java-structure/double-brace-capture/v8/DB$2.class"
                )
                .to_vec(),
            ),
        ],
        "DB",
    );
    let expressions = double_brace_expressions(&db.0);
    assert_eq!(
        expressions.len(),
        2,
        "two allocations, got {expressions:?}\n{}",
        db.0.text
    );
    assert_eq!(
        channel(&db.1, ProjectionKind::DoubleBrace).len(),
        2,
        "{:?}\n{}",
        db.1,
        db.0.text
    );
}

#[test]
fn injected_post_assembly_conflict_refuses_the_later_channel() {
    let _guard = Disarm;
    let classes = compiled_classes(
        "PlanOverride",
        "class PlanParent { void run() {} } class PlanOverride extends PlanParent { void run() {} static void check(boolean ok) { assert ok; } }",
    );
    let (baseline, baseline_receipts) = source_jar(&classes, "PlanOverride");
    let baseline_assert = channel(&baseline_receipts, ProjectionKind::AssertStatement);
    let baseline_override = channel(&baseline_receipts, ProjectionKind::DirectOverride);
    assert_eq!(
        baseline_assert.len(),
        1,
        "assert missing:\n{}\n{baseline_receipts:?}",
        baseline.text
    );
    assert_eq!(
        baseline_override.len(),
        1,
        "override missing:\n{}\n{baseline_receipts:?}",
        baseline.text
    );
    assert!(baseline.text.contains("@Override"));
    assert!(baseline.text.contains("assert ok;"));

    arm_post(ProjectionKind::DirectOverride);
    let (refused, refused_receipts) = source_jar(&classes, "PlanOverride");
    assert!(
        channel(&refused_receipts, ProjectionKind::DirectOverride).is_empty(),
        "{refused_receipts:?}\n{}",
        refused.text
    );
    assert!(!refused.text.contains("@Override"), "{}", refused.text);
    assert!(refused.text.contains("assert ok;"), "{}", refused.text);
    assert!(
        refused
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "class_projection_conflict"),
        "refused direct override must record a conflict diagnostic: {:?}",
        refused.diagnostics
    );
    assert!(
        matches!(
            refused.execution,
            jarde_reader::model::ExecutionReport::Partial {
                reason: jarde_reader::model::TerminationReason::Unsupported { ref code },
                ..
            } if code == "independent_commit_kept"
        ),
        "keeping earlier independent assert must mark Partial: {:?}",
        refused.execution
    );
    let kept = channel(&refused_receipts, ProjectionKind::AssertStatement);
    assert_eq!(kept.len(), 1, "{refused_receipts:?}");
    assert_eq!(kept[0].written_slots, baseline_assert[0].written_slots);
    assert_eq!(kept[0].hidden_targets, baseline_assert[0].hidden_targets);
    assert_eq!(kept[0].origins, baseline_assert[0].origins);
    assert_eq!(kept[0].markers, baseline_assert[0].markers);
    let check = |report: &ClassSourceReport| {
        report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == b"check")
            .map(|method| method.text.clone())
    };
    assert_eq!(check(&refused), check(&baseline));
}

#[test]
fn generic_call_receipt_names_only_the_slots_it_rewrote_and_the_uses_it_verified() {
    use jarde_java::class_unit::plan::{Slot, UseDisposition, UseScope, UseSite};

    let _guard = Disarm;
    // A deferred generic method whose body needs no cast: the component owns the
    // declaration it projects and nothing else, and the caller's spelling is a fact the
    // proof verified, not a text it replaced.
    let bytes = compiled(
        "PlanGcReceipt",
        "class PlanGcReceipt { <T> T id(T x) { return x; } Object caller(Object x) { return id(x); } }",
    );
    let (report, receipts) = source(&bytes, "PlanGcReceipt");
    let components = channel(&receipts, ProjectionKind::GenericCallComponent);
    assert_eq!(components.len(), 1, "text:\n{}\n{receipts:?}", report.text);
    let receipt = components[0];
    let RelatedUses::Closed { scope, sites } = &receipt.uses else {
        panic!("a generic component always commits a closed use set: {receipt:?}");
    };
    assert!(matches!(scope, UseScope::CurrentClass(_)), "{receipt:?}");
    assert_eq!(sites.len(), 1, "{receipt:?}");
    let (site_caller, _site_bci, site_disposition) = match sites.first().expect("one site") {
        UseSite::MethodPoint {
            caller,
            bci,
            disposition,
        } => (caller, *bci, *disposition),
        other => panic!("the id call site is a method point: {other:?}"),
    };
    let caller = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"caller")
        .expect("the caller is a class member");
    assert_eq!(site_caller, &caller.item.identity, "{receipt:?}");
    assert_eq!(
        site_disposition,
        UseDisposition::VerifiedUnchanged,
        "the caller body is not part of the component: {receipt:?}"
    );
    let id = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"id")
        .expect("the generic member is a class member");
    assert_eq!(
        receipt.written_slots,
        vec![Slot::MethodDeclaration {
            id: id.item.identity.clone(),
            index: id.item.index,
        }],
        "a declaration-only projection never claims the body slot: {receipt:?}"
    );
    assert!(
        receipt.dependencies.iter().any(|dependency| matches!(
            dependency,
            jarde_java::class_unit::plan::Dependency::SourceSpellingPreserved(slot)
                if slot.key() == Slot::MethodBody { id: caller.item.identity.clone(), index: caller.item.index }.key()
        )),
        "the verified caller spelling is pinned: {receipt:?}"
    );
    assert!(
        report
            .text
            .contains("<T extends java.lang.Object> T id(T x)"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("return this.id(x);"),
        "{}",
        report.text
    );
}

#[test]
fn generic_call_receipt_records_rewritten_caller_sites_and_replayed_siblings() {
    use jarde_java::class_unit::plan::{Slot, UseDisposition, UseSite};

    let _guard = Disarm;
    // The competition between the erased `pick(Number)` sibling and the staged generic
    // `pick` groups the caller and its competitor into one component; the caller's body
    // carries the proved cast and is the one rewritten site.
    let bound = include_bytes!(
        "../../../tests/fixtures/recovered-inputs/evidence/same-class-generic-call-consumers-2026-10-09/frozen-inputs-v1/openjdk23/debug/BoundOverload/BoundOverload.original.java"
    );
    let bytes = compiled(
        "BoundOverload",
        std::str::from_utf8(bound).expect("the frozen fixture is UTF-8 source"),
    );
    let (report, receipts) = source(&bytes, "BoundOverload");
    let components = channel(&receipts, ProjectionKind::GenericCallComponent);
    assert_eq!(
        components.len(),
        1,
        "one component stages the caller with its competitor:\n{}\n{receipts:?}",
        report.text
    );
    let receipt = components[0];
    // `relay` spells a class-scope binder, so its declaration is projected before the
    // transaction; only its body (the proved cast) changes. The deferred competitor's
    // declaration is what the transaction projects.
    assert_eq!(receipt.written_slots.len(), 2, "{receipt:?}");
    let relay = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"relay")
        .expect("the generic caller is a class member");
    let pick = report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0 == b"pick"
                && method.item.descriptor.raw().0 != b"(Ljava/lang/Number;)V"
        })
        .expect("the generic competitor is a class member");
    assert!(
        !receipt.written_slots.iter().any(|slot| matches!(
            slot,
            Slot::MethodDeclaration { id, .. } if id == &relay.item.identity
        )),
        "a declaration the record already carries is not re-claimed: {receipt:?}"
    );
    assert!(
        receipt.written_slots.iter().any(|slot| matches!(
            slot,
            Slot::MethodBody { id, .. } if id == &relay.item.identity
        )),
        "the caller body carries the proved cast: {receipt:?}"
    );
    assert!(
        receipt.written_slots.iter().any(|slot| matches!(
            slot,
            Slot::MethodDeclaration { id, .. } if id == &pick.item.identity
        )),
        "the competitor declaration is claimed: {receipt:?}"
    );
    assert!(
        !receipt.written_slots.iter().any(|slot| matches!(
            slot,
            Slot::MethodBody { id, .. } if id == &pick.item.identity
        )),
        "a competitor whose body is unchanged never claims the body slot: {receipt:?}"
    );
    let RelatedUses::Closed { sites, .. } = &receipt.uses else {
        panic!("a generic component always commits a closed use set: {receipt:?}");
    };
    assert!(
        sites.iter().any(|site| matches!(
            site,
            UseSite::MethodPoint {
                caller,
                disposition: UseDisposition::Rewritten,
                ..
            } if caller == &relay.item.identity
        )),
        "the cast-carrying caller site is rewritten: {receipt:?}"
    );
    let erased_sibling = report
        .methods
        .iter()
        .find(|method| method.item.descriptor.raw().0 == b"(Ljava/lang/Number;)V")
        .expect("the erased sibling is a class member");
    assert!(
        receipt.dependencies.iter().any(|dependency| matches!(
            dependency,
            jarde_java::class_unit::plan::Dependency::SourceSpellingPreserved(
                Slot::MethodDeclaration { id, .. }
            ) if id == &erased_sibling.item.identity
        )),
        "the erased sibling spelling the overload proof read is pinned: {receipt:?}"
    );
    assert!(
        report.text.contains("(java.lang.Number) value")
            && report
                .text
                .contains("public void pick(java.lang.Comparable<T> value)")
            && report
                .text
                .contains("public void pick(java.lang.Number value)")
            && report.text.contains("public void relay(T value)"),
        "{}",
        report.text
    );
}

#[test]
fn declared_header_slot_conflict_keeps_only_the_disjoint_component() {
    let _guard = Disarm;
    let mut classes = compiled_classes(
        "PlanDeclaredSplit",
        "class PlanDeclaredSplit<T> extends PlanDeclaredParent<T> {
            public T scoped;
            public PlanDeclaredBox<PlanDeclaredValue> labels;
            public PlanDeclaredBox<PlanDeclaredValue> read() { return labels; }
            public static PlanDeclaredValue owner(PlanDeclaredSplit<PlanDeclaredValue> value) { return value.payload(); }
            public PlanDeclaredSplit() { super(); }
        }
        class PlanDeclaredParent<T> implements java.io.Serializable {
            public PlanDeclaredParent() {}
            public T payload() { return null; }
        }
        class PlanDeclaredBox<T> {}
        class PlanDeclaredValue {}",
    );
    classes.extend([
        ("java/lang/Object.class".to_owned(), include_bytes!("../../../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Object.class").to_vec()),
        ("java/io/Serializable.class".to_owned(), include_bytes!("../../../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/io/Serializable.class").to_vec()),
    ]);
    let (baseline, baseline_receipts) = source_jar(&classes, "PlanDeclaredSplit");
    let baseline_components = channel(&baseline_receipts, ProjectionKind::DeclaredGenericTypes);
    assert_eq!(
        baseline_components.len(),
        2,
        "{}\n{baseline_receipts:?}",
        baseline.text
    );
    assert!(baseline.text.contains("extends PlanDeclaredParent<T>"));
    assert!(baseline.text.contains("public T scoped"));
    assert!(
        baseline
            .text
            .contains("static PlanDeclaredValue owner(PlanDeclaredSplit<PlanDeclaredValue>"),
        "{}",
        baseline.text
    );
    assert!(
        baseline
            .text
            .contains("PlanDeclaredBox<PlanDeclaredValue> read(")
    );

    arm(FirstPassBoundary::DeclaredGenericTypes);
    let (report, receipts) = source_jar(&classes, "PlanDeclaredSplit");
    let surviving = channel(&receipts, ProjectionKind::DeclaredGenericTypes);
    assert_eq!(surviving.len(), 1, "{}\n{receipts:?}", report.text);
    assert_eq!(
        surviving[0].written_slots,
        baseline_components[1].written_slots
    );
    assert_eq!(surviving[0].uses, baseline_components[1].uses);
    assert!(report.text.contains("extends PlanDeclaredParent {"));
    assert!(report.text.contains("java.lang.Object scoped"));
    assert!(
        report
            .text
            .contains("static PlanDeclaredValue owner(PlanDeclaredSplit value)"),
        "{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("PlanDeclaredBox<PlanDeclaredValue> labels")
    );
    assert!(
        report
            .text
            .contains("PlanDeclaredBox<PlanDeclaredValue> read(")
    );
    assert_eq!(
        report.projection_inputs.member_texts.len(),
        1,
        "{}",
        report.text
    );
    let emission = report.projection_inputs.member_texts[0]
        .emission
        .as_ref()
        .unwrap();
    assert!(emission.body.contains("return this.labels;"));
    assert!(!emission.segments.is_empty());
}

#[test]
fn injected_conflict_refuses_one_generic_component_and_keeps_the_disjoint_one() {
    let _guard = Disarm;
    let bytes = compiled(
        "PlanGcSplit",
        "class PlanGcSplit { <A> A left(A x) { return x; } Object useLeft(Object x) { return left(x); } <B> B right(B y) { return y; } Object useRight(Object y) { return right(y); } }",
    );
    let (baseline, baseline_receipts) = source(&bytes, "PlanGcSplit");
    let baseline_components = channel(&baseline_receipts, ProjectionKind::GenericCallComponent);
    assert_eq!(
        baseline_components.len(),
        2,
        "both disjoint components commit:\n{}\n{baseline_receipts:?}",
        baseline.text
    );
    assert!(
        baseline
            .text
            .contains("<A extends java.lang.Object> A left(A x)")
            && baseline
                .text
                .contains("<B extends java.lang.Object> B right(B y)"),
        "{}",
        baseline.text
    );

    arm(FirstPassBoundary::GenericCallComponent);
    let (report, kept_receipts) = source(&bytes, "PlanGcSplit");
    let kept_components = channel(&kept_receipts, ProjectionKind::GenericCallComponent);
    assert_eq!(
        kept_components.len(),
        1,
        "the first component is refused, the disjoint one still commits:\n{}\n{kept_receipts:?}",
        report.text
    );
    let kept = kept_components[0];
    assert!(
        matches!(&kept.uses, RelatedUses::Closed { .. }),
        "the surviving component still commits its closed use set: {kept:?}"
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "class_projection_conflict"),
        "first-pass generic component conflict must emit class_projection_conflict: {:?}",
        report.diagnostics
    );
    assert!(
        matches!(
            report.execution,
            jarde_reader::model::ExecutionReport::Partial {
                reason: jarde_reader::model::TerminationReason::Unsupported { ref code },
                ..
            } if code == "independent_commit_kept"
        ),
        "keeping disjoint generic component must mark Partial: {:?}",
        report.execution
    );
    assert!(
        report
            .text
            .contains("<B extends java.lang.Object> B right(B y)"),
        "the second component publishes its projection:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("left(A"),
        "the refused component leaves no partial declaration:\n{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("// jarde: generic Signature projection refused for `left("),
        "the refused component carries its refusal marker:\n{}",
        report.text
    );
    assert!(
        report.text.contains("return this.left(x);"),
        "the refused component's caller keeps its raw spelling:\n{}",
        report.text
    );
    // The surviving receipt is exactly the baseline's second component, its slots,
    // origins and markers included.
    let baseline_right = baseline_components
        .iter()
        .find(|receipt| receipt.primary == kept.primary)
        .expect("the surviving component matches a baseline component");
    assert_eq!(kept.written_slots, baseline_right.written_slots);
    assert_eq!(kept.origins, baseline_right.origins);
    assert_eq!(kept.markers, baseline_right.markers);
    assert_eq!(kept.dependencies, baseline_right.dependencies);
}
