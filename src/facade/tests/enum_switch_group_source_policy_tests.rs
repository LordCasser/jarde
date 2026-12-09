use super::*;
use jarde_reader::ledger::{
    LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
};
use std::cell::RefCell;
use std::sync::Arc;
const GROUP: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt31-grouped-enum-switch-impl/grouped-input.jar"
);
thread_local! {
    static CONTROL: RefCell<Option<(&'static str,u64)>> = const { RefCell::new(None) };
    static OBSERVED: RefCell<Option<Observation>> = const { RefCell::new(None) };
}
type ObservationStarts = Option<(u64, [u64; 6])>;
type BoundarySnapshot = Option<(UsageSnapshot, ObservationStarts)>;

struct Observation {
    mode: &'static str,
    cap: u64,
    methods: Vec<ClassSourceMethod>,
    real_maps: usize,
    helper_runs: Vec<serde_json::Value>,
    class_stops: Vec<serde_json::Value>,
    first_stop: BoundarySnapshot,
    at_prepared: BoundarySnapshot,
    at_maps: BoundarySnapshot,
}
fn starts() -> ObservationStarts {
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
#[derive(Debug)]
struct CancelOnMarker(jarde_reader::budget::CancellationToken);
impl LedgerObserver for CancelOnMarker {
    fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
        if matches!(site, LedgerSite::Charge(_)) {
            self.0.cancel();
        }
    }
    fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
}
pub(super) fn at_start(
    methods: &[ClassSourceMethod],
    candidates: &[jarde_java::class_unit::sidecars::ClassSourceEnumSwitchCandidate],
    uses: &mut Vec<jarde_java::report::ClassSourceEnumSwitchFieldUse>,
    _: &Budget,
) {
    let Some((mode, cap)) = CONTROL.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    assert_eq!(
        candidates.len(),
        2,
        "the actual class has two same-method candidates"
    );
    assert_eq!(candidates[0].member, candidates[1].member);
    if mode == "extra-use" {
        let mut extra = uses
            .iter()
            .find(|u| u.owner == candidates[0].table.owner && u.name == candidates[0].table.name)
            .unwrap()
            .clone();
        extra.write = true;
        extra.bci = extra.bci.saturating_add(1);
        uses.push(extra);
    }
    OBSERVED.with(|slot| {
        *slot.borrow_mut() = Some(Observation {
            mode,
            cap,
            methods: methods.to_vec(),
            real_maps: 0,
            helper_runs: Vec::new(),
            class_stops: Vec::new(),
            first_stop: None,
            at_prepared: None,
            at_maps: None,
        })
    });
}
pub(super) fn at_prepared(prepared: &mut [(usize, PreparedEnumSwitchMap)], budget: &mut Budget) {
    OBSERVED.with(|slot| {
        let mut observed = slot.borrow_mut();
        let Some(o) = observed.as_mut() else {
            return;
        };
        assert!(o.at_prepared.is_none());
        assert_eq!(prepared.len(), 2);
        assert_eq!(prepared[0].1.helper, prepared[1].1.helper);
        o.at_prepared = Some((budget.usage(), starts()));
        if o.mode.starts_with("helper-report-") {
            // A second real clinit from the same jar is a later demand; it must not be attempted.
            prepared[1].1.helper = prepared[1].1.enum_definition.clone();
            install_helper_stop(o.mode, budget);
        }
        if o.mode == "closed-set" {
            prepared[0]
                .1
                .helper_table_names
                .push(b"BZ_unselected_table".to_vec());
        }
        if o.mode == "definition-conflict" {
            let table = prepared[0].1.table_name.clone();
            assert_ne!(prepared[0].1.enum_definition, prepared[1].1.enum_definition);
            for (_, input) in prepared {
                input.table_name = table.clone();
                input.helper_table_names = vec![table.0.clone()];
            }
        }
    });
}
fn install_helper_stop(mode: &str, budget: &mut Budget) {
    let mut limits = budget.limits().clone();
    if mode.ends_with("analysis") {
        limits.analysis_steps = 0;
    }
    if mode.ends_with("ir") {
        limits.ir_items = 0;
    }
    if mode.ends_with("body") {
        limits.method_bodies = 0;
    }
    if mode.ends_with("elapsed") {
        limits.elapsed_millis = 0;
    }
    let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
    budget.with_ledger(OperationLedger::new(&entry), UsageOwner::Methods);
    if mode.ends_with("cancel") {
        budget.cancellation_token().cancel();
    }
}
pub(super) fn at_helper_result(
    result: &Result<jarde_jvm::method_ir::MethodIrAnalysis>,
    budget: &mut Budget,
) {
    OBSERVED.with(|slot| {
        let mut observed=slot.borrow_mut();let Some(o)=observed.as_mut() else {return;};
        if !o.mode.starts_with("helper-") {return;}
        let (value, stopped)=match result {
            Ok(analysis)=>(serde_json::json!({"channel":"report","method":analysis.report().method,
                "execution":analysis.report().execution,"diagnostics":analysis.report().diagnostics}),
                ends_the_request(&analysis.report().execution)),
            Err(error)=>(serde_json::json!({"channel":"error","code":error_code(error),"text":error.to_string()}),true),
        };
        o.helper_runs.push(value);
        if stopped && o.first_stop.is_none() {o.first_stop=Some((budget.usage(),starts()));}
        if o.mode.starts_with("helper-proof-") && o.helper_runs.len()==1 {
            assert!(matches!(result,Ok(analysis) if matches!(analysis.report().execution,ExecutionReport::Complete{..})));
            install_helper_stop(o.mode,budget);
        }
    });
}
pub(super) fn at_class_error(error: &Error, budget: &Budget) {
    OBSERVED.with(|slot| {
        let mut observed=slot.borrow_mut();let Some(o)=observed.as_mut() else {return;};
        if !o.mode.starts_with("helper-") {return;}
        o.class_stops.push(serde_json::json!({"channel":"error","code":error_code(error),"text":error.to_string()}));
        if o.first_stop.is_none() {o.first_stop=Some((budget.usage(),starts()));}
    });
}
pub(super) fn at_class_report(
    execution: &ExecutionReport,
    diagnostics: &[Diagnostic],
    budget: &Budget,
) {
    OBSERVED.with(|slot| {
        let mut observed = slot.borrow_mut();
        let Some(o) = observed.as_mut() else {
            return;
        };
        if !o.mode.starts_with("helper-") {
            return;
        }
        o.class_stops.push(
            serde_json::json!({"channel":"report","execution":execution,"diagnostics":diagnostics}),
        );
        if o.first_stop.is_none() {
            o.first_stop = Some((budget.usage(), starts()));
        }
    });
}
pub(super) fn at_maps(
    results: &mut [std::result::Result<ProvedEnumSwitchMap, String>],
    budget: &mut Budget,
) {
    OBSERVED.with(|slot| {
        let mut observed = slot.borrow_mut();
        let Some(o) = observed.as_mut() else {
            return;
        };
        assert!(o.at_maps.is_none(), "one real grouped proof completes");
        o.real_maps = results.iter().filter(|m| m.is_ok()).count();
        assert_eq!(
            o.real_maps,
            if matches!(o.mode, "closed-set" | "definition-conflict")
                || o.mode.starts_with("helper-")
            {
                0
            } else {
                2
            }
        );
        o.at_maps = Some((budget.usage(), starts()));
        if o.mode == "late-map" {
            results[1] = Err("BY injected late map refusal".into());
        }
        if matches!(o.mode, "output" | "cancel" | "elapsed") {
            let mut limits = budget.limits().clone();
            if o.mode == "output" {
                limits.output_bytes = o.cap;
            }
            if o.mode == "elapsed" {
                limits.elapsed_millis = 0;
            }
            let entry = Budget::with_cancellation_token(limits, budget.cancellation_token());
            let mut ledger = OperationLedger::new(&entry);
            if o.mode == "cancel" {
                ledger =
                    ledger.with_observer(Arc::new(CancelOnMarker(budget.cancellation_token())));
            }
            budget.with_ledger(ledger, UsageOwner::Methods);
        }
    });
}
pub(crate) fn placement_declaration<'a>(
    method: &PhysicalMethodId,
    declaration: Option<&'a str>,
) -> Option<&'a str> {
    let refuse = OBSERVED.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|o| o.mode == "placement")
    });
    if refuse && method.name.0 == b"select" {
        None
    } else {
        declaration
    }
}
fn run(
    mode: &'static str,
    cap: u64,
) -> (
    ClassSourceReport,
    Observation,
    UsageSnapshot,
    Option<(u64, [u64; 6])>,
) {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(GROUP.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("grouped/Subject"),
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
    CONTROL.with(|slot| {
        assert!(slot.borrow().is_none());
        *slot.borrow_mut() = Some((mode, cap));
    });
    let result = engine
        .class_source_with_evidence(
            std::slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap();
    CONTROL.with(|slot| assert!(slot.borrow().is_none(), "real enum stage was reached"));
    let o = OBSERVED.with(|slot| slot.borrow_mut().take().unwrap());
    let OperationOutcome::Performed(report) = result else {
        panic!("physical report remains");
    };
    assert_eq!(
        o.real_maps,
        if matches!(mode, "closed-set" | "definition-conflict") || mode.starts_with("helper-") {
            0
        } else {
            2
        }
    );
    (report, o, budget.usage(), starts())
}
fn unchanged(report: &ClassSourceReport, o: &Observation) {
    assert_eq!(
        report.methods, o.methods,
        "neither body nor marker may be half-published"
    );
    assert_eq!(report.enum_switch_proofs.len(), 2);
    assert!(
        report
            .enum_switch_proofs
            .iter()
            .all(|p| !p.projected && p.refusal.is_some())
    );
    assert!(report.text.contains("$SwitchMap$grouped$Count"));
    assert!(!report.text.contains("jarde: enum switch projected at BCI"));
}
#[test]
fn by_late_map_refusal_withholds_both_sites() {
    let (wide, _, _, _) = run("wide", 0);
    assert!(wide.enum_switch_proofs.iter().all(|p| p.projected));
    let (report, o, _, _) = run("late-map", 0);
    unchanged(&report, &o);
    assert!(
        report.enum_switch_proofs[0]
            .refusal
            .as_ref()
            .unwrap()
            .contains("another site")
    );
    assert_eq!(
        report.enum_switch_proofs[1].refusal.as_deref(),
        Some("BY injected late map refusal")
    );
    println!(
        "BY_LATE_MAP real_maps={} withheld={}",
        o.real_maps,
        report.enum_switch_proofs.len()
    );
}
#[test]
fn by_extra_table_use_refuses_after_the_real_group_proof() {
    let (report, o, _, _) = run("extra-use", 0);
    unchanged(&report, &o);
    assert!(report.enum_switch_proofs.iter().any(|p| {
        p.refusal
            .as_ref()
            .unwrap()
            .contains("outside the proved candidate")
    }));
    println!(
        "BY_EXTRA_USE real_maps={} refused={}",
        o.real_maps,
        report.enum_switch_proofs.len()
    );
}
#[cfg(feature = "test-support")]
#[test]
fn by_marker_stops_keep_prefix_and_actual_body_ir_starts() {
    let (wide, _, _, _) = run("wide", 0);
    let markers: Vec<_> = wide
        .methods
        .iter()
        .flat_map(|m| m.markers.iter())
        .filter(|s| s.starts_with("// jarde: enum switch projected at BCI"))
        .collect();
    assert_eq!(markers.len(), 2);
    let cap = markers[0].len() as u64;
    let mut mismatches = Vec::new();
    for mode in ["output", "cancel", "elapsed"] {
        let (report, o, usage, after) = run(mode, cap);
        unchanged(&report, &o);
        assert!(matches!(&report.initializer_proof,
        ClassSourceInitializerProof::Refused { reason }
            if reason == "initializer proof was not attempted after a global request stop"));
        println!("BY_INITIALIZER_STOP mode={mode} refused=true");
        let (before, actual) = o.at_maps.as_ref().unwrap();
        assert!(actual.is_some());
        assert_eq!(&after, actual);
        let paid = usage.output_bytes - before.output_bytes;
        assert_eq!(paid, if mode == "elapsed" { 0 } else { cap });
        let expected = match mode {
            "cancel" => matches!(report.execution, ExecutionReport::Cancelled { .. }),
            "output" => matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: jarde_reader::budget::BudgetDimension::OutputBytes
                    },
                    ..
                }
            ),
            "elapsed" => matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis
                    },
                    ..
                }
            ),
            _ => unreachable!(),
        };
        println!(
            "BY_EXECUTION_AUDIT mode={mode} expected={expected} actual={:?}",
            report.execution
        );
        if !expected {
            mismatches.push(mode);
        }
        println!(
            "BY_MARKER_STOP {}",
            serde_json::json!({"mode":mode,"first_marker_bytes":cap,"paid_output":paid,"real_maps":o.real_maps,"body_decode_delta":0,"ir_starts_delta":[0,0,0,0,0,0],"proofs":report.enum_switch_proofs,"diagnostic_codes":report.diagnostics.iter().map(|d|d.code.as_str()).collect::<Vec<_>>()})
        );
    }
    assert!(
        mismatches.is_empty(),
        "public marker-stop state mismatches: {mismatches:?}"
    );
}
#[test]
fn by_placement_refusal_keeps_the_batch_physical() {
    let (report, o, usage, _) = run("placement", 0);
    unchanged(&report, &o);
    assert!(
        report.enum_switch_proofs.iter().all(|p| p
            .refusal
            .as_ref()
            .unwrap()
            .contains("atomically placed"))
    );
    assert!(usage.output_bytes > o.at_maps.as_ref().unwrap().0.output_bytes);
    println!(
        "BY_PLACEMENT real_maps={} refused={}",
        o.real_maps,
        report.enum_switch_proofs.len()
    );
}
#[cfg(feature = "test-support")]
fn helper_work(o: &Observation) -> (u64, [u64; 6]) {
    let (_, before) = o.at_prepared.as_ref().unwrap();
    let (_, after) = o.at_maps.as_ref().unwrap();
    let (body_before, ir_before) = before.unwrap();
    let (body_after, ir_after) = after.unwrap();
    (
        body_after - body_before,
        std::array::from_fn(|i| ir_after[i] - ir_before[i]),
    )
}
#[cfg(feature = "test-support")]
#[test]
fn bz_closed_table_set_refuses_before_helper_ir() {
    let (report, o, _, _) = run("closed-set", 0);
    unchanged(&report, &o);
    assert!(
        report
            .enum_switch_proofs
            .iter()
            .all(|p| p.refusal.as_deref()
                == Some("the selected candidates do not form the helper's closed int[] table set"))
    );
    assert_eq!(helper_work(&o), (0, [0; 6]));
    println!(
        "BZ_HELPER_CONTROL {}",
        serde_json::json!({"mode":"closed-set", "real_maps":o.real_maps,
        "actual_body_decode_delta":helper_work(&o).0, "actual_ir_starts_delta":helper_work(&o).1,
        "proofs":report.enum_switch_proofs})
    );
}
#[cfg(feature = "test-support")]
#[test]
fn bz_same_table_conflicting_enum_refuses_after_one_shared_ir() {
    let (wide, positive, _, _) = run("wide", 0);
    assert!(wide.enum_switch_proofs.iter().all(|p| p.projected));
    let (report, o, _, _) = run("definition-conflict", 0);
    unchanged(&report, &o);
    assert!(
        report
            .enum_switch_proofs
            .iter()
            .all(|p| p.refusal.as_deref()
                == Some(
                    "one selected helper table is associated with conflicting enum definitions"
                ))
    );
    assert_eq!(helper_work(&o), helper_work(&positive));
    assert_eq!(helper_work(&o).0, 1);
    assert!(helper_work(&o).1.iter().any(|&n| n > 0));
    println!(
        "BZ_HELPER_CONTROL {}",
        serde_json::json!({"mode":"definition-conflict", "real_maps":o.real_maps,
        "actual_body_decode_delta":helper_work(&o).0, "actual_ir_starts_delta":helper_work(&o).1,
        "positive_real_maps":positive.real_maps,"proofs":report.enum_switch_proofs})
    );
}
#[cfg(feature = "test-support")]
#[test]
fn ca_helper_stops_preserve_first_cause_and_no_later_work() {
    let mut failures = Vec::new();
    for mode in [
        "helper-report-analysis",
        "helper-report-body",
        "helper-report-cancel",
        "helper-report-elapsed",
        "helper-proof-ir",
        "helper-proof-cancel",
    ] {
        let (report, o, _, after) = run(mode, 0);
        unchanged(&report, &o);
        let expected = if mode.ends_with("cancel") {
            matches!(report.execution, ExecutionReport::Cancelled { .. })
        } else {
            let dimension = if mode.ends_with("analysis") {
                jarde_reader::budget::BudgetDimension::AnalysisSteps
            } else if mode.ends_with("ir") {
                jarde_reader::budget::BudgetDimension::IrItems
            } else if mode.ends_with("body") {
                jarde_reader::budget::BudgetDimension::MethodBodies
            } else {
                jarde_reader::budget::BudgetDimension::ElapsedMillis
            };
            matches!(&report.execution,ExecutionReport::Partial{reason:TerminationReason::BudgetExceeded{dimension:d},..} if *d==dimension)
        };
        let (_, original_starts) = o.first_stop.as_ref().expect("actual stop was observed");
        let no_later_work = after == *original_starts && o.helper_runs.len() == 1;
        let refused = matches!(&report.initializer_proof,ClassSourceInitializerProof::Refused{reason}
            if reason=="initializer proof was not attempted after a global request stop");
        let channel_preserved = o.class_stops.len() == 1
            && if mode.starts_with("helper-report-") {
                let original = &o.helper_runs[0];
                let stopped = &o.class_stops[0];
                original["channel"] == "report"
                    && stopped["channel"] == "report"
                    && stopped["execution"] == original["execution"]
                    && stopped["diagnostics"] == original["diagnostics"]
                    && original["diagnostics"].as_array().unwrap().iter().all(|d| {
                        serde_json::to_value(&report.diagnostics)
                            .unwrap()
                            .as_array()
                            .unwrap()
                            .contains(d)
                    })
            } else {
                o.class_stops[0]["channel"] == "error"
            };
        if !(expected && no_later_work && refused && channel_preserved) {
            failures.push(mode);
        }
        let (before_body, before_ir) = original_starts.unwrap();
        let (after_body, after_ir) = after.unwrap();
        println!(
            "CA_HELPER_STOP {}",
            serde_json::json!({"mode":mode,"expected_execution":expected,"channel_preserved":channel_preserved,
            "helper_requests":o.helper_runs.len(),"no_later_work":no_later_work,"initializer_refused":refused,
            "actual_body_after_stop":after_body-before_body,"actual_ir_after_stop":std::array::from_fn::<_,6,_>(|i|after_ir[i]-before_ir[i]),
            "original_helpers":o.helper_runs,"class_stop_channel":o.class_stops,"class_execution":report.execution,
            "diagnostic_codes":report.diagnostics.iter().map(|d|d.code.as_str()).collect::<Vec<_>>(),"proofs":report.enum_switch_proofs})
        );
    }
    assert!(
        failures.is_empty(),
        "typed helper stop mismatches: {failures:?}"
    );
}
