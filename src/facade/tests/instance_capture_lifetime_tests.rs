use super::*;
use jarde_reader::ledger::{OperationLedger, UsageOwner};
use std::cell::RefCell;
type Work = (u64, u64, u64, [u64; 6]);
struct Observation {
    mode: &'static str,
    definition: Option<PhysicalDefinitionId>,
    expected: usize,
    entry_live: u64,
    requests: Vec<PhysicalMethodId>,
    snapshots: Vec<serde_json::Value>,
    prefix: Option<(String, serde_json::Value)>,
    stopped: Option<Work>,
    selected: bool,
}
thread_local! { static OBSERVED: RefCell<Option<Observation>> = const { RefCell::new(None) }; }
fn work() -> Work {
    let r = jarde_reader::observation::snapshot();
    (
        r.read_attempts,
        r.read_bytes,
        r.body_decode_attempts,
        jarde_jvm::observation::snapshot().starts,
    )
}
fn delta(a: Work, b: Work) -> Work {
    (
        b.0 - a.0,
        b.1 - a.1,
        b.2 - a.2,
        std::array::from_fn(|i| b.3[i] - a.3[i]),
    )
}
fn snapshot(stage: &str) -> serde_json::Value {
    serde_json::json!({"stage":stage,"ir_live":jarde_jvm::observation::live_method_irs(),"class_facts_live":jarde_reader::observation::snapshot().class_facts_live})
}
pub(super) fn begin(
    definition: &PhysicalDefinitionId,
    facts: &ClassMemberFacts,
    root: &ClassSourceReport,
) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        assert!(o.definition.is_none(), "one selected instance demand");
        o.definition = Some(definition.clone());
        o.expected = facts
            .methods
            .iter()
            .filter(|m| m.attributes.iter().any(|a| a.name.raw().0 == b"Code"))
            .count();
        o.entry_live = jarde_jvm::observation::live_method_irs();
        o.prefix = Some((
            root.text.clone(),
            serde_json::to_value(&root.methods).unwrap(),
        ));
        o.snapshots.push(snapshot("entry"));
    });
}
fn install(mode: &str, budget: &mut Budget) {
    let mut limits = budget.limits().clone();
    match mode {
        "analysis" | "proof-analysis" => limits.analysis_steps = 0,
        "body" => limits.method_bodies = 0,
        "elapsed" => limits.elapsed_millis = 0,
        "cancel" => budget.cancellation_token().cancel(),
        _ => unreachable!(),
    }
    let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
    budget.with_ledger(OperationLedger::new(&entry), UsageOwner::Methods);
}
pub(super) fn before_ir(id: &PhysicalMethodId, budget: &mut Budget) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        o.selected = o.definition.as_ref() == Some(&id.owner);
        if !o.selected {
            return;
        }
        o.requests.push(id.clone());
        if o.requests.len() == 1 && !matches!(o.mode, "none" | "proof-analysis") {
            install(o.mode, budget);
        }
    });
}
pub(super) fn after_ir(analysis: &jarde_jvm::method_ir::MethodIrAnalysis, budget: &mut Budget) {
    OBSERVED.with(|x| {
        let mut x = x.borrow_mut();
        let Some(o) = x.as_mut() else {
            return;
        };
        if !o.selected {
            return;
        }
        let mut value = snapshot("ir");
        value["method"] = serde_json::to_value(&analysis.report().method).unwrap();
        value["execution"] = serde_json::to_value(&analysis.report().execution).unwrap();
        o.snapshots.push(value);
        if o.mode == "proof-analysis" && o.requests.len() == o.expected {
            assert!(matches!(
                analysis.report().execution,
                ExecutionReport::Complete { .. }
            ));
            install(o.mode, budget);
            o.stopped = Some(work());
        } else if ends_the_request(&analysis.report().execution) {
            o.stopped = Some(work());
        }
    });
}
pub(super) fn point(stage: &str) {
    OBSERVED.with(|x| {
        if let Some(o) = x.borrow_mut().as_mut() {
            if o.definition.is_some() {
                o.snapshots.push(snapshot(stage));
            }
        }
    });
}
fn fixture() -> Vec<u8> {
    capture_stop_consumer_tests::zip_of(&[
        (
            b"N1.class",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/inner-class-folding-patrol/fixture/N1.class"
            ),
        ),
        (
            b"N1$Inner.class",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/inner-class-folding-patrol/fixture/N1$Inner.class"
            ),
        ),
        (
            b"N1$Stat.class",
            include_bytes!(
                "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-03/inner-class-folding-patrol/fixture/N1$Stat.class"
            ),
        ),
    ])
}
fn run(mode: &'static str) -> serde_json::Value {
    let mut setup = task_budget(&[]).unwrap();
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(fixture()), &mut setup)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("N1"),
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
    OBSERVED.with(|x| {
        *x.borrow_mut() = Some(Observation {
            mode,
            definition: None,
            expected: 0,
            entry_live: 0,
            requests: Vec::new(),
            snapshots: Vec::new(),
            prefix: None,
            stopped: None,
            selected: false,
        })
    });
    let mut budget = task_budget(&[]).unwrap();
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap();
    point("returned");
    let o = OBSERVED.with(|x| x.borrow_mut().take()).unwrap();
    let OperationOutcome::Performed(report) = outcome else {
        panic!("physical root must return");
    };
    assert!(o.definition.is_some() && o.expected > 0);
    let released = jarde_jvm::observation::live_method_irs() == o.entry_live;
    let prefix = o.prefix.as_ref().is_some_and(|(text, methods)| {
        *text == report.text && *methods == serde_json::to_value(&report.methods).unwrap()
    });
    let expected = match mode {
        "none" => {
            matches!(report.execution, ExecutionReport::Complete { .. })
                && matches!(
                    report.member_family,
                    class_source::ClassSourceMemberFamily::PreparedFold {
                        projection: class_source::ClassSourceMemberProjection::Projected { .. },
                        ..
                    }
                )
        }
        "cancel" => matches!(report.execution, ExecutionReport::Cancelled { .. }),
        _ => {
            matches!(report.execution,ExecutionReport::Partial{reason:TerminationReason::BudgetExceeded{dimension},..} if dimension==match mode{"body"=>jarde_reader::budget::BudgetDimension::MethodBodies,"elapsed"=>jarde_reader::budget::BudgetDimension::ElapsedMillis,_=>jarde_reader::budget::BudgetDimension::AnalysisSteps})
        }
    };
    let later = o.stopped.map(|v| delta(v, work()));
    let points = ["proof", "bridge", "bridge-finished", "census", "done"];
    let early = points.iter().all(|stage| {
        o.snapshots
            .iter()
            .any(|p| p["stage"] == *stage && p["ir_live"] == o.entry_live)
    });
    let requests_complete = o.requests.len()
        == if matches!(mode, "none" | "proof-analysis") {
            o.expected
        } else {
            1
        };
    let passed = expected
        && released
        && requests_complete
        && if mode == "none" {
            early
        } else {
            prefix && later == Some((0, 0, 0, [0; 6]))
        };
    let result = serde_json::json!({"mode":mode,"definition":o.definition,"code_methods":o.expected,"requests":o.requests,"entry_live":o.entry_live,"snapshots":o.snapshots,"execution":report.execution,"diagnostics":report.diagnostics,"usage":report.usage,"fold":report.member_family,"early_release":early,"released_at_return":released,"prefix_unchanged":prefix,"expected_execution":expected,"requests_complete":requests_complete,"actual_after_stop":later,"passed":passed});
    println!("CG_CAPTURE_LIFETIME {}", result);
    result
}
#[test]
fn cg_instance_capture_releases_ir_before_fold_consumers() {
    let record = run("none");
    assert!(
        record["passed"].as_bool().unwrap(),
        "complete capture buffers must be released before bridge/census"
    );
}
#[test]
fn cg_instance_capture_stops_release_ir_and_start_no_later_work() {
    let mut failures = Vec::new();
    for mode in ["analysis", "body", "cancel", "elapsed", "proof-analysis"] {
        let record = run(mode);
        if !record["passed"].as_bool().unwrap() {
            failures.push(mode);
        }
    }
    assert!(failures.is_empty(), "stop lifetime failures: {failures:?}");
}
