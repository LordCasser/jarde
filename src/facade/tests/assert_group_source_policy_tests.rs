use super::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};
const A1: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/assert-stmt-patrol/fixture/A1.class"
);

use jarde_reader::ledger::{
    LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
};
use std::cell::RefCell;
use std::sync::Arc;

type AssertEntrySnapshot = (Vec<ClassSourceMethod>, UsageSnapshot, Option<[u64; 6]>);

thread_local! {
    static CONTROL: RefCell<Option<&'static str>> = const { RefCell::new(None) };
    static ENTRY: RefCell<Option<AssertEntrySnapshot>> = const { RefCell::new(None) };
}

fn ir_starts() -> Option<[u64; 6]> {
    #[cfg(feature = "test-support")]
    {
        Some(jarde_jvm::observation::snapshot().starts)
    }
    #[cfg(not(feature = "test-support"))]
    {
        None
    }
}

#[derive(Debug)]
struct CancelOnCharge(jarde_reader::budget::CancellationToken);
impl LedgerObserver for CancelOnCharge {
    fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
        if matches!(site, LedgerSite::Charge(_)) {
            self.0.cancel();
        }
    }
    fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
}

// Observation-only control at the actual Engine boundary, after body recovery. The caller
// owns the ledger; cancellation is triggered by a real charge, not a fabricated proof result.
pub(super) fn at_boundary(methods: &[ClassSourceMethod], budget: &mut Budget) {
    let Some(mode) = CONTROL.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    ENTRY.with(|slot| *slot.borrow_mut() = Some((methods.to_vec(), budget.usage(), ir_starts())));
    let mut limits = budget.limits().clone();
    match mode {
        "steps" => limits.analysis_steps = 0,
        "output" => limits.output_bytes = 0,
        "elapsed" => limits.elapsed_millis = 0,
        "cancel" => {}
        _ => panic!("unknown test control"),
    }
    let token = budget.cancellation_token();
    let entry = Budget::with_cancellation_token(limits, token.clone());
    let mut ledger = OperationLedger::new(&entry);
    if mode == "cancel" {
        ledger = ledger.with_observer(Arc::new(CancelOnCharge(token)));
    }
    budget.with_ledger(ledger, UsageOwner::Methods);
}

#[cfg(feature = "test-support")]
#[test]
fn public_assert_stop_preserves_completed_members_and_starts_no_more_bodies() {
    for mode in ["steps", "output", "cancel", "elapsed"] {
        let engine = Engine::new();
        let mut budget = crate::task_budget(&[]).unwrap();
        let snapshot = engine
            .open(ArtifactInput::bytes(jar()), &mut budget)
            .unwrap();
        let request = ClassSourceRequest {
            source_target: crate::SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal("A1"),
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
        CONTROL.with(|slot| *slot.borrow_mut() = Some(mode));
        let outcome = engine.class_source(std::slice::from_ref(&snapshot), &request, &mut budget);
        CONTROL.with(|slot| assert!(slot.borrow().is_none(), "real boundary was reached"));
        let (members, entry_usage, entry_ir_starts) =
            ENTRY.with(|slot| slot.borrow_mut().take().unwrap());
        let OperationOutcome::Performed(report) = outcome.unwrap() else {
            panic!("completed prefix is a report");
        };
        assert_eq!(
            report.methods, members,
            "{mode}: no partial assert publication"
        );
        let after = budget.usage();
        assert_eq!(after.method_bodies, entry_usage.method_bodies, "{mode}");
        assert_eq!(
            ir_starts(),
            entry_ir_starts,
            "{mode}: no IR stage starts after entry"
        );
        assert!(
            !report.text.contains("assert "),
            "{mode}: no uncommitted projection"
        );
        assert!(
            report.text.contains("$assertionsDisabled"),
            "{mode}: physical field remains"
        );
        match mode {
            "cancel" => assert!(matches!(
                report.execution,
                ExecutionReport::Cancelled { .. }
            )),
            "steps" => assert!(matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps
                    },
                    ..
                }
            )),
            "output" => assert!(matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: jarde_reader::budget::BudgetDimension::OutputBytes
                    },
                    ..
                }
            )),
            "elapsed" => assert!(matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis
                    },
                    ..
                }
            )),
            _ => unreachable!(),
        }
        assert!(
            !report
                .diagnostics
                .iter()
                .any(|d| d.code == "assert_projection_stopped")
        );
        println!(
            "BW_PUBLIC_STOP mode={mode} execution={:?} methods={} bodies={} ir_items_delta={} ir_starts_delta=[0;6]",
            report.execution,
            report.methods.len(),
            after.method_bodies,
            after.ir_items - entry_usage.ir_items
        );
    }
}

fn jar() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let mut zip = ZipArchiveWriter::new(&mut bytes);
    let (mut entry, config) = zip
        .new_file(EntryPath::verbatim(b"A1.class".to_vec()))
        .compression_method(CompressionMethod::new(0))
        .start()
        .unwrap();
    let mut writer = config.wrap(&mut entry);
    writer.write_all(A1).unwrap();
    let (_, descriptor) = writer.finish().unwrap();
    entry.finish(descriptor).unwrap();
    zip.finish().unwrap();
    bytes.into_inner()
}

fn sample() -> (
    ClassSourceReport,
    ClassMemberFacts,
    Vec<(PhysicalMethodId, jarde_java::report::ClassSourceMethodAst)>,
    Vec<jarde_java::report::ClassSourceEnumSwitchFieldUse>,
    class_source::ClassSourceAssemblyContext,
) {
    let engine = Engine::new();
    let mut budget = crate::task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(jar()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("A1"),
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
    let environment = request
        .environment
        .build(std::slice::from_ref(&snapshot))
        .unwrap();
    let view = PhysicalView {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
    };
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let mut diagnostics = Vec::new();
    let ClassBinding::Bound(bound) = bind_class(
        &snapshot,
        &view.scope,
        &request.class,
        &mut execution,
        &mut diagnostics,
        &mut budget,
    )
    .unwrap() else {
        panic!("fixed class binds uniquely")
    };
    let jarde_java::class_unit::driver::PreparedClassUnit {
        mut report,
        method_asts: asts,
        nesting,
        ..
    } = prepare_physical_class_source_for_test(
        PreparePhysicalClassTestInput {
            content: std::slice::from_ref(&snapshot),
            request: &request,
            evidence: &RecoveryEvidenceRequest::all(),
            environment: &environment,
            snapshot: &snapshot,
            view,
            stages: MethodOperation::Recovery.stages().to_vec(),
            bound: *bound,
            execution,
            diagnostics,
            capture_anonymous_child_asts: true,
            is_root: true,
            ctx: ClassSourceContext::DIRECT,
        },
        &mut budget,
    )
    .unwrap();
    let mut uses = Vec::new();
    for method in &mut report.methods {
        let Some((_, ast, _, _)) = asts
            .iter()
            .find(|(id, _, _, _)| id == &method.item.identity)
        else {
            continue;
        };
        let body =
            jarde_java::class_unit::sidecars::class_source_assert_member_current(ast, &mut budget)
                .unwrap();
        method.text = method.assert_projection_text(&body).unwrap();
        let analyzed = jarde_jvm::analyze_method_ir(
            std::slice::from_ref(&snapshot),
            &crate::ir::MethodAnalysisRequest {
                environment: environment.clone(),
                method: method.item.identity.clone(),
                stages: AnalysisStage::ALL.to_vec(),
            },
            &mut budget,
        )
        .unwrap();
        let facts = recovery_facts(
            analyzed.ir().declaration(),
            analyzed.ir().code(),
            &method.item.identity,
        );
        let recovered = jarde_java::report::recover_for_class_source(
            &jarde_java::RecoveryRequest::new(
                analyzed.ir(),
                &facts,
                crate::SourceTarget::JAVA_8,
                environment.runtime.profile.clone(),
            ),
            &mut budget,
            jarde_java::report::ClassSourceOptions::default(),
            None,
        );
        uses.extend(
            recovered
                .candidates
                .enum_switch_field_uses
                .unwrap_or_default(),
        );
    }
    assert!(asts.len() > 2);
    assert!(
        uses.iter()
            .any(|record| record.name.0 == b"$assertionsDisabled")
    );
    let facts = jarde_reader::classfile::class_member_facts(A1, &mut budget).unwrap();
    (
        report,
        facts,
        asts.into_iter().map(|(id, ast, _, _)| (id, ast)).collect(),
        uses,
        nesting,
    )
}

#[test]
fn late_assert_body_conflict_keeps_every_projection_channel_unchanged() {
    let (report, facts, asts, uses, nesting) = sample();
    let mut methods = report.methods.clone();
    let late = methods
        .iter_mut()
        .find(|m| m.item.identity.name.0 == b"plainAssert")
        .unwrap();
    let at = late.text.find('\n').unwrap() + 1;
    late.text
        .insert_str(at, "        // competing projection\n");
    let original = methods.clone();
    let mut texts = vec![(u64::MAX, "unrelated".into())];
    let mut emissions = vec![(
        u64::MAX,
        "unrelated body".into(),
        vec!["marker".into()],
        Vec::new(),
    )];
    let mut omitted = vec![u64::MAX];
    let original_texts = texts.clone();
    let original_emissions = emissions.clone();
    let original_omitted = omitted.clone();
    let mut budget = crate::task_budget(&[]).unwrap();
    let result = project_class_source_assert_statements(
        facts.access_flags,
        &facts.this_class.raw().0,
        &report.fields,
        &mut methods,
        &asts,
        &uses,
        &nesting,
        None,
        false,
        false,
        &[],
        &[],
        true,
        &ExecutionReport::Complete {
            usage: budget.usage(),
        },
        &mut texts,
        &mut emissions,
        &mut omitted,
        &mut budget,
    )
    .unwrap_or_else(|_| panic!("unexpected projection stop"));
    assert!(result.is_none());
    assert!(
        budget.usage().output_bytes > 0,
        "the earlier member was really staged"
    );
    assert_eq!(methods, original);
    assert_eq!(texts, original_texts);
    assert_eq!(emissions, original_emissions);
    assert_eq!(omitted, original_omitted);
    println!(
        "BV_LATE_CONFLICT output_bytes={}",
        budget.usage().output_bytes
    );
}

#[test]
fn late_assert_output_stop_keeps_every_projection_channel_unchanged() {
    let (report, facts, asts, uses, nesting) = sample();
    let mut methods = report.methods.clone();
    let mut texts = Vec::new();
    let mut emissions = Vec::new();
    let mut omitted = Vec::new();
    let mut wide = crate::task_budget(&[]).unwrap();
    let result = project_class_source_assert_statements(
        facts.access_flags,
        &facts.this_class.raw().0,
        &report.fields,
        &mut methods,
        &asts,
        &uses,
        &nesting,
        None,
        false,
        false,
        &[],
        &[],
        true,
        &ExecutionReport::Complete {
            usage: wide.usage(),
        },
        &mut texts,
        &mut emissions,
        &mut omitted,
        &mut wide,
    )
    .unwrap_or_else(|_| panic!("unexpected projection stop"));
    assert!(result.is_some());
    assert_eq!(texts.len(), 2);
    assert!(!omitted.is_empty());
    let mut limits = wide.limits().clone();
    limits.output_bytes = wide.usage().output_bytes - 1;
    let mut limited = Budget::new(limits);
    let mut methods = report.methods.clone();
    let mut texts = Vec::new();
    let mut emissions = Vec::new();
    let mut omitted = Vec::new();
    let result = project_class_source_assert_statements(
        facts.access_flags,
        &facts.this_class.raw().0,
        &report.fields,
        &mut methods,
        &asts,
        &uses,
        &nesting,
        None,
        false,
        false,
        &[],
        &[],
        true,
        &ExecutionReport::Complete {
            usage: limited.usage(),
        },
        &mut texts,
        &mut emissions,
        &mut omitted,
        &mut limited,
    );
    let Err(error) = result else {
        panic!("the output cutoff must stop the stage")
    };
    assert!(limited.usage().output_bytes > 0);
    assert_eq!(methods, report.methods);
    assert!(texts.is_empty() && emissions.is_empty() && omitted.is_empty());
    println!(
        "BV_LATE_OUTPUT wide={} stopped={} cap={} error={}",
        wide.usage().output_bytes,
        limited.usage().output_bytes,
        wide.usage().output_bytes - 1,
        match error {
            InitializerProjectionFailure::Stopped(StopReason::Budget { .. }) =>
                "typed_output_budget",
            _ => panic!("output cutoff lost its typed stop"),
        }
    );
}

#[test]
fn audit_nested_scan_stop_records_the_existing_private_boundary_result() {
    fn kind(
        result: &std::result::Result<Option<AssertSugarProjection>, InitializerProjectionFailure>,
    ) -> String {
        match result {
            Ok(None) => "refused".into(),
            Ok(Some(_)) => "proved".into(),
            Err(InitializerProjectionFailure::Error(error)) => error_code(error),
            Err(_) => "other_projection_failure".into(),
        }
    }
    let nesting = class_source::ClassSourceAssemblyContext {
        major_version: Some(52),
        resolved_inner_classes: vec![class_source::ResolvedInnerClass {
            class: b"Other".to_vec(),
            outer_class: None,
            inner_name: None,
            access_flags: 0,
        }],
        ..Default::default()
    };
    for mode in ["budget", "cancel"] {
        let mut limits = crate::task_limits(&[]).unwrap();
        if mode == "budget" {
            limits.analysis_steps = 0;
        }
        let token = jarde_reader::budget::CancellationToken::new();
        if mode == "cancel" {
            token.cancel();
        }
        let mut direct = Budget::with_cancellation_token(limits.clone(), token.clone());
        let direct = jarde_java::class_unit::channels::nested_family::scan_nested_enum_root(
            b"A1",
            &nesting,
            &mut direct,
        );
        let Err(direct_error) = direct else {
            panic!("the scanner actually stops")
        };
        let mut budget = Budget::with_cancellation_token(limits, token);
        let mut methods = Vec::new();
        let mut texts = Vec::new();
        let mut emissions = Vec::new();
        let mut omitted = Vec::new();
        let result = project_class_source_assert_statements(
            0,
            b"A1",
            &[],
            &mut methods,
            &[],
            &[],
            &nesting,
            None,
            false,
            false,
            &[],
            &[],
            true,
            &ExecutionReport::Complete {
                usage: budget.usage(),
            },
            &mut texts,
            &mut emissions,
            &mut omitted,
            &mut budget,
        );
        assert_eq!(kind(&result), error_code(&direct_error));
        assert!(texts.is_empty() && emissions.is_empty() && omitted.is_empty());
        println!(
            "BW_SCAN_STOP mode={mode} scanner={} boundary={}",
            error_code(&direct_error),
            kind(&result)
        );
    }
}
