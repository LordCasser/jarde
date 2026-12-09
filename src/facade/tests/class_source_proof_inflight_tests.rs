use super::*;
use jarde_reader::budget::{BudgetDimension, CancellationToken};
use jarde_reader::ledger::{
    BulkStop, BulkStopKind, LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger,
    UsageOwner,
};
use std::cell::RefCell;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug)]
pub(super) enum InFlightControl {
    CancelAfterRealCharge,
    ExpiredLedgerCheckpoint,
    CountedClassHeaders,
}

#[derive(Debug)]
pub(super) struct Observation {
    pub token: CancellationToken,
    pub budget_token: CancellationToken,
    pub usage_at_entry: UsageSnapshot,
    pub method: PhysicalMethodId,
    pub original_usage: Mutex<Option<UsageSnapshot>>,
    pub original_report: Mutex<Option<(ExecutionReport, Vec<Diagnostic>)>>,
    pub original_error: Mutex<Option<(String, String)>>,
    pub handoff_method: Mutex<Option<PhysicalMethodId>>,
    pub handoff_analysis: Mutex<Option<ExecutionReport>>,
    pub pending_recovery: Mutex<Option<jarde_java::RecoveryReport>>,
    pub usage_at_stop: Mutex<Option<UsageSnapshot>>,
    pub stop_from_report: Mutex<Option<bool>>,
    pub report_diagnostics: Mutex<Option<Vec<Diagnostic>>>,
    pub error_code_message: Mutex<Option<(String, String)>>,
    pub first_ledger_stop: Mutex<Option<BulkStop>>,
    pub stages: Mutex<Vec<ClassProofStage>>,
    pub header_reads: Mutex<Vec<Vec<u8>>>,
    pub entries: Mutex<Vec<LedgerSite>>,
    pub refusals: Mutex<Vec<Option<BudgetDimension>>>,
    pub first_refusal_index: Mutex<Option<usize>>,
    charge_count: AtomicUsize,
    control: InFlightControl,
}

impl LedgerObserver for Observation {
    fn entry(&self, site: LedgerSite, _timing: Option<LedgerEntryTiming>) {
        self.entries.lock().unwrap().push(site);
        if matches!(site, LedgerSite::Charge(_)) {
            let prior = self.charge_count.fetch_add(1, Ordering::SeqCst);
            if matches!(self.control, InFlightControl::CancelAfterRealCharge) && prior == 0 {
                self.token.cancel();
            }
        }
    }
    fn refusal(&self, _site: LedgerSite, dimension: Option<BudgetDimension>) {
        let mut refusals = self.refusals.lock().unwrap();
        if refusals.is_empty() {
            *self.first_refusal_index.lock().unwrap() =
                Some(self.entries.lock().unwrap().len().saturating_sub(1));
        }
        refusals.push(dimension);
    }
}

#[derive(Clone)]
struct Armed {
    stage: ClassProofStage,
    control: InFlightControl,
    method: Option<PhysicalMethodId>,
}
type HeaderEvent = (ClassProofStage, PhysicalMethodId, Vec<u8>, bool);

thread_local! {
    static ARMED: RefCell<Option<Armed>> = const { RefCell::new(None) };
    static OBSERVED: RefCell<Option<Arc<Observation>>> = const { RefCell::new(None) };
    static CURRENT_STAGE: RefCell<Option<ClassProofStage>> = const { RefCell::new(None) };
    static HEADER_EVENTS: RefCell<Option<Vec<HeaderEvent>>> = const { RefCell::new(None) };
}

pub(super) struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        ARMED.with(|slot| {
            slot.replace(None);
        });
        OBSERVED.with(|slot| {
            slot.replace(None);
        });
    }
}

pub(super) fn arm(stage: ClassProofStage, control: InFlightControl) -> Guard {
    ARMED.with(|slot| {
        assert!(
            slot.borrow().is_none(),
            "class-source proof controls do not nest"
        );
        slot.replace(Some(Armed {
            stage,
            control,
            method: None,
        }));
    });
    Guard
}

fn arm_method(method: &PhysicalMethodId, control: InFlightControl) -> Guard {
    let guard = arm(ClassProofStage::ReferenceOverloadPrebody, control);
    ARMED.with(|slot| slot.borrow_mut().as_mut().unwrap().method = Some(method.clone()));
    guard
}

/// Called at the real proof boundary. The new operation ledger uses the current limits and
/// shared or independent token. Deadline/header modes change only their ledger limits; no stop
/// is injected.
pub(super) fn at(stage: ClassProofStage, method: &PhysicalMethodId, budget: &mut Budget) {
    CURRENT_STAGE.with(|slot| slot.replace(Some(stage)));
    // Once active, observe every subsequent stage of exactly this physical method. The
    // historical main/set selectors must not hide a later stage of the new run() control.
    let selected = OBSERVED
        .with(|slot| slot.borrow().as_ref().map(|o| &o.method == method))
        .or_else(|| {
            ARMED.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .and_then(|a| a.method.as_ref().map(|expected| expected == method))
            })
        })
        .unwrap_or_else(|| match stage {
            ClassProofStage::ReferenceOverloadPrebody | ClassProofStage::BodyRecovery => false,
            ClassProofStage::SnapshotPrebody | ClassProofStage::DoubleBracePostbody => {
                method.name.0 == b"main" && method.descriptor.0 == b"([Ljava/lang/String;)V"
            }
            ClassProofStage::DirectParentAccessorPrebody
            | ClassProofStage::DirectParentFieldsPrebody => {
                method.name.0 == b"set"
                    && (method.descriptor.0 == b"(ZZ)V"
                        || method.descriptor.0 == b"(Ldt29/FieldCast$B;Z)V")
            }
        });
    if !selected {
        return;
    }
    OBSERVED.with(|slot| {
        if let Some(observer) = slot.borrow().as_ref() {
            observer.stages.lock().unwrap().push(stage);
        }
    });
    let armed = ARMED.with(|slot| {
        if slot
            .borrow()
            .as_ref()
            .is_some_and(|armed| armed.stage == stage)
        {
            slot.borrow_mut().take()
        } else {
            None
        }
    });
    let Some(armed) = armed else {
        return;
    };
    let usage_at_entry = budget.usage();
    let budget_token = budget.cancellation_token();
    assert!(
        !budget_token.is_cancelled(),
        "control starts with a clear local token"
    );
    // with_ledger accepts a caller-owned ledger with its own cancellation token. Exercise
    // that real API boundary for both prebody controls; postbody retains the shared token.
    let token = if matches!(
        stage,
        ClassProofStage::ReferenceOverloadPrebody
            | ClassProofStage::SnapshotPrebody
            | ClassProofStage::DirectParentAccessorPrebody
            | ClassProofStage::DirectParentFieldsPrebody
    ) {
        CancellationToken::new()
    } else {
        budget_token.clone()
    };
    assert!(!token.is_cancelled(), "the ledger token also starts clear");
    let mut limits = budget.limits().clone();
    match armed.control {
        InFlightControl::CancelAfterRealCharge => {}
        InFlightControl::ExpiredLedgerCheckpoint => limits.elapsed_millis = 0,
        InFlightControl::CountedClassHeaders => limits.class_headers = 0,
    }
    let entry = Budget::with_cancellation_token(limits, token.clone());
    let observer = Arc::new(Observation {
        token,
        budget_token,
        usage_at_entry,
        method: method.clone(),
        original_usage: Mutex::new(None),
        original_report: Mutex::new(None),
        original_error: Mutex::new(None),
        handoff_method: Mutex::new(None),
        handoff_analysis: Mutex::new(None),
        pending_recovery: Mutex::new(None),
        usage_at_stop: Mutex::new(None),
        stop_from_report: Mutex::new(None),
        report_diagnostics: Mutex::new(None),
        error_code_message: Mutex::new(None),
        first_ledger_stop: Mutex::new(None),
        stages: Mutex::new(vec![stage]),
        header_reads: Mutex::new(Vec::new()),
        entries: Mutex::new(Vec::new()),
        refusals: Mutex::new(Vec::new()),
        first_refusal_index: Mutex::new(None),
        charge_count: AtomicUsize::new(0),
        control: armed.control,
    });
    let ledger = OperationLedger::new(&entry).with_observer(observer.clone());
    budget.with_ledger(ledger, UsageOwner::Methods);
    OBSERVED.with(|slot| {
        assert!(
            slot.borrow().is_none(),
            "one proof-control observer is active"
        );
        slot.replace(Some(observer));
    });
}

// Observe the original proof handoff without polling, charging, or changing its result.
pub(super) fn at_stop(budget: &Budget, failure: &DependencyProofFailure) {
    OBSERVED.with(|slot| {
        if let Some(observer) = slot.borrow().as_ref() {
            let mut stopped = observer.usage_at_stop.lock().unwrap();
            if stopped.is_none() {
                *stopped = Some(budget.usage());
                *observer.first_ledger_stop.lock().unwrap() =
                    budget.ledger().and_then(OperationLedger::stop_reason);
                *observer.stop_from_report.lock().unwrap() =
                    Some(matches!(failure, DependencyProofFailure::Report { .. }));
                match failure {
                    DependencyProofFailure::Report { diagnostics, .. } => {
                        *observer.report_diagnostics.lock().unwrap() = Some(diagnostics.clone());
                    }
                    DependencyProofFailure::Error(error) => {
                        *observer.error_code_message.lock().unwrap() =
                            Some((error_code(error), error.to_string()));
                    }
                }
            }
        }
    });
}

// The resolver closure is reached only after both the IR and memoized-header shortcuts.
pub(super) fn note_header_read(method: &PhysicalMethodId, owner: &[u8]) {
    note_header_event(method, owner, false);
    OBSERVED.with(|slot| {
        if let Some(observer) = slot.borrow().as_ref().filter(|o| &o.method == method) {
            observer.header_reads.lock().unwrap().push(owner.to_vec());
        }
    });
}

pub(super) fn note_header_hit(method: &PhysicalMethodId, owner: &[u8]) {
    note_header_event(method, owner, true);
}

fn note_header_event(method: &PhysicalMethodId, owner: &[u8], cache_hit: bool) {
    CURRENT_STAGE.with(|stage| {
        if let Some(stage) = *stage.borrow() {
            HEADER_EVENTS.with(|events| {
                if let Some(events) = events.borrow_mut().as_mut()
                    && events.len() < 256
                {
                    events.push((stage, method.clone(), owner.to_vec(), cache_hit));
                }
            });
        }
    });
}

pub(super) fn clear_header_events() {
    HEADER_EVENTS.with(|events| *events.borrow_mut() = Some(Vec::new()));
    CURRENT_STAGE.with(|stage| stage.replace(None));
}

pub(super) fn header_events() -> Vec<(ClassProofStage, PhysicalMethodId, Vec<u8>, bool)> {
    HEADER_EVENTS.with(|events| events.borrow_mut().take().unwrap_or_default())
}

pub(super) fn note_original_report(
    method: Option<&PhysicalMethodId>,
    execution: &ExecutionReport,
    diagnostics: &[Diagnostic],
    budget: &Budget,
) {
    if !ends_the_request(execution) {
        return;
    }
    OBSERVED.with(|slot| {
        if let Some(o) = slot.borrow().as_ref().filter(|o| Some(&o.method) == method) {
            let mut usage = o.original_usage.lock().unwrap();
            if usage.is_none() {
                *usage = Some(budget.usage());
                *o.original_report.lock().unwrap() =
                    Some((execution.clone(), diagnostics.to_vec()));
            }
        }
    });
}

pub(super) fn note_original_error(method: &PhysicalMethodId, error: &Error, budget: &Budget) {
    if !error_ends_the_request(error, budget) {
        return;
    }
    OBSERVED.with(|slot| {
        if let Some(o) = slot.borrow().as_ref().filter(|o| &o.method == method) {
            let mut usage = o.original_usage.lock().unwrap();
            if usage.is_none() {
                *usage = Some(budget.usage());
                *o.original_error.lock().unwrap() = Some((error_code(error), error.to_string()));
            }
        }
    });
}

pub(super) fn at_method_stop(
    method: &PhysicalMethodId,
    analysis: &ExecutionReport,
    budget: &Budget,
    failure: &DependencyProofFailure,
) {
    OBSERVED.with(|slot| {
        if let Some(o) = slot.borrow().as_ref().filter(|o| &o.method == method) {
            *o.handoff_method.lock().unwrap() = Some(method.clone());
            *o.handoff_analysis.lock().unwrap() = Some(analysis.clone());
        }
    });
    at_stop(budget, failure);
}

pub(super) fn note_pending_recovery(
    method: &PhysicalMethodId,
    report: &jarde_java::RecoveryReport,
) {
    OBSERVED.with(|slot| {
        if let Some(o) = slot.borrow().as_ref().filter(|o| &o.method == method) {
            *o.pending_recovery.lock().unwrap() = Some(report.clone());
        }
    });
}

pub(super) fn observation() -> Arc<Observation> {
    OBSERVED.with(|slot| {
        slot.borrow()
            .as_ref()
            .expect("proof boundary was reached")
            .clone()
    })
}

const H1_JAR: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-02/user-hierarchy-widening-patrol/fixture/hier/hier-fam.jar"
);

fn open_h1() -> (ArtifactSnapshot, ClassSourceRequest) {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    let snapshot = Engine::new()
        .open(
            ArtifactInput::bytes(H1_JAR.to_vec()),
            &mut Budget::new(limits),
        )
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("H1"),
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
            loader: LoaderId("app".to_owned()),
        },
    };
    (snapshot, request)
}

fn run_h1(snapshot: &ArtifactSnapshot, request: &ClassSourceRequest) -> ClassSourceReport {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.class_headers = u64::MAX;
    let crate::OperationOutcome::Performed(report) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            request,
            &RecoveryEvidenceRequest::all(),
            &mut Budget::new(limits),
        )
        .unwrap()
    else {
        panic!("H1 public class-source request is selected");
    };
    report
}

fn main_position(report: &ClassSourceReport) -> usize {
    report
        .methods
        .iter()
        .position(|member| {
            member.item.identity.name.0 == b"main"
                && member.item.identity.descriptor.0 == b"([Ljava/lang/String;)V"
        })
        .expect("H1.main([Ljava/lang/String;)V is in the physical class method table")
}

fn assert_execution_stop(report: &ClassSourceReport, control: InFlightControl) {
    match control {
        InFlightControl::CancelAfterRealCharge => assert!(
            matches!(report.execution, ExecutionReport::Cancelled { .. }),
            "{:?}",
            report.execution
        ),
        InFlightControl::ExpiredLedgerCheckpoint => assert!(
            matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::ElapsedMillis
                    },
                    ..
                }
            ),
            "{:?}",
            report.execution
        ),
        InFlightControl::CountedClassHeaders => assert!(
            matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::ClassHeaders
                    },
                    ..
                }
            ),
            "{:?}",
            report.execution
        ),
    }
}

fn assert_observer_stopped(observer: &Observation, control: InFlightControl) {
    let entries = observer.entries.lock().unwrap();
    let refusals = observer.refusals.lock().unwrap();
    let first = observer
        .first_refusal_index
        .lock()
        .unwrap()
        .expect("the attached ledger observed a real refusal");
    assert!(!entries.is_empty());
    assert!(first < entries.len());
    match control {
        InFlightControl::CancelAfterRealCharge => {
            assert!(
                entries[..=first]
                    .iter()
                    .any(|site| matches!(site, LedgerSite::Charge(_))),
                "cancellation is triggered only after an accepted real charge"
            );
            assert!(observer.token.is_cancelled());
            assert_eq!(refusals.first(), Some(&None), "first stop is cancellation");
        }
        InFlightControl::ExpiredLedgerCheckpoint => {
            assert_eq!(
                entries[first],
                LedgerSite::Checkpoint,
                "deadline is checked at a real checkpoint"
            );
            assert_eq!(
                refusals.first(),
                Some(&Some(BudgetDimension::ElapsedMillis))
            );
            assert!(
                observer.token.is_cancelled(),
                "recording the first ledger stop cancels its shared token"
            );
        }
        InFlightControl::CountedClassHeaders => {
            assert_eq!(
                entries[first],
                LedgerSite::Charge(UsageOwner::Methods),
                "the class-header bound refuses the actual proof's header charge"
            );
            assert_eq!(
                refusals.first(),
                Some(&Some(BudgetDimension::ClassHeaders)),
                "preserve the first counted refusal dimension"
            );
            assert_eq!(
                *refusals,
                vec![Some(BudgetDimension::ClassHeaders)],
                "the first refusal remains the only refusal"
            );
            assert!(
                observer.token.is_cancelled(),
                "the real counted ledger refusal cancels its independent ledger token"
            );
        }
    }
    let tail = &entries[first + 1..];
    assert!(
        tail.is_empty(),
        "these real ledger stops already cancelled the token; no subsequent poll or charge is allowed: {tail:?}"
    );
}

fn assert_no_post_stop_body_work(report: &ClassSourceReport, observer: &Observation) {
    let at_stop = observer
        .usage_at_stop
        .lock()
        .unwrap()
        .clone()
        .expect("the actual original error/report reached the stop handoff");
    for dimension in CountedBudgetDimension::ALL {
        assert_eq!(
            report.usage.counted_usage(dimension),
            at_stop.counted_usage(dimension),
            "no work after the actual proof stop for {dimension:?}"
        );
        assert!(
            at_stop.counted_usage(dimension) >= observer.usage_at_entry.counted_usage(dimension),
            "already admitted proof work is retained for {dimension:?}"
        );
    }
}

fn without_elapsed(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(fields) => serde_json::Value::Object(
            fields
                .into_iter()
                .filter(|(key, _)| key != "elapsed_millis")
                .map(|(key, value)| (key, without_elapsed(value)))
                .collect(),
        ),
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(without_elapsed).collect())
        }
        other => other,
    }
}

fn exercise_h1_stage(stage: ClassProofStage, control: InFlightControl) {
    let (snapshot, request) = open_h1();
    let wide = run_h1(&snapshot, &request);
    assert!(matches!(wide.execution, ExecutionReport::Complete { .. }));
    let main_at = main_position(&wide);
    let wide_main = &wide.methods[main_at];
    let guard = arm(stage, control);
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.class_headers = u64::MAX;
    let crate::OperationOutcome::Performed(stopped) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut Budget::new(limits),
        )
        .unwrap()
    else {
        panic!("the public class-source request preserves its report");
    };
    let observer = observation();
    drop(guard);
    assert_execution_stop(&stopped, control);
    if stage == ClassProofStage::SnapshotPrebody {
        assert!(
            !observer.budget_token.is_cancelled(),
            "the attached ledger's independent stop must not require a matching local token"
        );
    } else {
        assert!(observer.budget_token.is_cancelled());
    }
    assert_observer_stopped(&observer, control);
    assert_no_post_stop_body_work(&stopped, &observer);
    assert!(
        !stopped.diagnostics.is_empty(),
        "the proof stop remains diagnosed"
    );
    if matches!(control, InFlightControl::CountedClassHeaders) {
        assert!(
            stopped.diagnostics.iter().any(|diagnostic| {
                diagnostic.message
                    == "budget exceeded for ClassHeaders: limit=0, consumed=0, requested=1"
            }),
            "the original class-header refusal remains in diagnostics: {:?}",
            stopped.diagnostics
        );
        assert!(
            !observer.budget_token.is_cancelled(),
            "the independent ledger stop does not cancel the caller's local token"
        );
    }
    match stage {
        ClassProofStage::ReferenceOverloadPrebody | ClassProofStage::BodyRecovery => {
            unreachable!("separate EM11 control")
        }
        ClassProofStage::DirectParentAccessorPrebody
        | ClassProofStage::DirectParentFieldsPrebody => {
            unreachable!("direct-parent stages use their own original fixture controls");
        }
        ClassProofStage::SnapshotPrebody => {
            // Snapshot proof stops before recovery of H1.main. Physical records before it are
            // reliable; cancellation may refuse publication of main's own stopped record.
            assert!(
                stopped
                    .methods
                    .iter()
                    .all(|member| member.item.index <= wide_main.item.index)
            );
            let expected_prefix: Vec<_> = wide
                .methods
                .iter()
                .filter(|member| member.item.index < wide_main.item.index)
                .collect();
            let actual_prefix: Vec<_> = stopped
                .methods
                .iter()
                .filter(|member| member.item.index < wide_main.item.index)
                .collect();
            assert_eq!(
                expected_prefix.len(),
                5,
                "the pinned H1 fixture has exactly five reliable siblings before main"
            );
            assert_eq!(
                actual_prefix.len(),
                expected_prefix.len(),
                "all five earlier physical methods remain in the reliable prefix"
            );
            for (actual, expected) in actual_prefix.iter().zip(expected_prefix.iter()) {
                assert_eq!(actual.item.identity, expected.item.identity);
                assert_eq!(actual.text, expected.text);
            }
            let stop_record = stopped
                .methods
                .iter()
                .find(|member| member.item.identity.name.0 == b"main");
            if let Some(member) = stop_record {
                let class_source::ClassSourceOutcome::Recovered { report: body, .. } =
                    &member.outcome
                else {
                    panic!("an emitted main stop record retains its typed outcome");
                };
                assert_eq!(body.content, RecoveryContent::NotProduced);
                assert!(body.text.is_empty() && body.source_map.segments().is_empty());
            }
            assert!(
                stopped
                    .coverage
                    .artifact_structural
                    .scanned
                    .iter()
                    .any(|range| range.label == "class_source_bodies"
                        && range.end > wide_main.item.index)
            );
            let expected_suffix: Vec<_> = wide
                .methods
                .iter()
                .filter(|member| member.item.index > wide_main.item.index)
                .collect();
            let skipped_suffix: Vec<_> = stopped
                .coverage
                .artifact_structural
                .skipped
                .iter()
                .filter(|range| {
                    range.label == "class_source_bodies" && range.start > wide_main.item.index
                })
                .collect();
            if expected_suffix.is_empty() {
                assert!(
                    skipped_suffix.is_empty(),
                    "the pinned H1.main is the last physical method; do not invent skipped suffix coverage"
                );
            } else {
                assert!(
                    skipped_suffix
                        .iter()
                        .any(|range| range.start == wide_main.item.index + 1
                            && range.end == expected_suffix.last().unwrap().item.index + 1),
                    "a real physical suffix after main must be represented as skipped"
                );
            }
        }
        ClassProofStage::DoubleBracePostbody => {
            // The stage runs after recovery has committed. Preserve every method identity and
            // raw body/source map, including H1.main; only aggregate execution is stopped.
            assert_eq!(stopped.methods.len(), wide.methods.len());
            for (actual, expected) in stopped.methods.iter().zip(&wide.methods) {
                assert_eq!(actual.item.identity, expected.item.identity);
                assert_eq!(actual.text, expected.text);
                assert_eq!(
                    without_elapsed(serde_json::to_value(&actual.outcome).unwrap()),
                    without_elapsed(serde_json::to_value(&expected.outcome).unwrap())
                );
            }
            let class_source::ClassSourceOutcome::Recovered { report: body, .. } =
                &stopped.methods[main_at].outcome
            else {
                panic!("H1.main's completed raw recovery remains committed");
            };
            let class_source::ClassSourceOutcome::Recovered {
                report: wide_body, ..
            } = &wide_main.outcome
            else {
                panic!("wide H1.main has its raw recovery report");
            };
            assert!(body.produced());
            assert!(
                !wide_body.source_map.is_empty(),
                "wide all-evidence map is nonempty"
            );
            assert!(!body.source_map.is_empty());
            assert_eq!(body.text, wide_body.text);
            assert_eq!(body.source_map.segments(), wide_body.source_map.segments());
            assert!(stopped.text.contains("public static void main"));
        }
    }
}

#[test]
fn public_h1_snapshot_proof_cancel_after_charge_retains_only_reliable_prefix() {
    exercise_h1_stage(
        ClassProofStage::SnapshotPrebody,
        InFlightControl::CancelAfterRealCharge,
    );
}

#[test]
fn public_h1_snapshot_proof_expired_checkpoint_stops_before_body_recovery() {
    exercise_h1_stage(
        ClassProofStage::SnapshotPrebody,
        InFlightControl::ExpiredLedgerCheckpoint,
    );
}

#[test]
fn public_h1_snapshot_proof_class_header_charge_refusal_keeps_partial_and_five_siblings() {
    exercise_h1_stage(
        ClassProofStage::SnapshotPrebody,
        InFlightControl::CountedClassHeaders,
    );
}

#[test]
fn public_h1_double_brace_cancel_after_charge_keeps_committed_main_and_siblings() {
    exercise_h1_stage(
        ClassProofStage::DoubleBracePostbody,
        InFlightControl::CancelAfterRealCharge,
    );
}

#[test]
fn public_h1_double_brace_expired_checkpoint_keeps_committed_main_and_siblings() {
    exercise_h1_stage(
        ClassProofStage::DoubleBracePostbody,
        InFlightControl::ExpiredLedgerCheckpoint,
    );
}

const DIRECT_PARENT_JAR: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt29-same-package-parent-field-writes/outputs/input.jar"
);
const EXTERNAL_PARENT_SOURCE_JAR: &[u8] = include_bytes!(
    "../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/dt29-same-package-parent-field-writes/outputs/combined-input.jar"
);

fn open_direct_parent(external_source: bool) -> (ArtifactSnapshot, ClassSourceRequest) {
    let (bytes, class) = if external_source {
        (EXTERNAL_PARENT_SOURCE_JAR, "dt29/FieldCast$C")
    } else {
        (DIRECT_PARENT_JAR, "dt29/SamePackageParentFamily$B")
    };
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.class_headers = u64::MAX;
    let snapshot = Engine::new()
        .open(
            ArtifactInput::bytes(bytes.to_vec()),
            &mut Budget::new(limits),
        )
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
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
            loader: LoaderId("app".to_owned()),
        },
    };
    (snapshot, request)
}

#[test]
fn public_dt29_successful_accessor_and_field_proofs_share_parent_header() {
    let (snapshot, request) = open_direct_parent(false);
    class_source_proof_inflight_tests::clear_header_events();
    let report = run_h1(&snapshot, &request);
    let events = class_source_proof_inflight_tests::header_events();
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    let setter = report
        .methods
        .iter()
        .find(|member| {
            member.item.identity.name.0 == b"set" && member.item.identity.descriptor.0 == b"(ZZ)V"
        })
        .expect("the selected physical setter is present");
    let class_source::ClassSourceOutcome::Recovered { report: body, .. } = &setter.outcome else {
        panic!("the successful setter recovery is present");
    };
    assert!(body.produced());
    assert!(setter.text.contains("publicField = arg1;"));
    assert!(setter.text.contains("access$002("));

    let owner: &[u8] = b"dt29/SamePackageParentFamily$A";
    let method = &setter.item.identity;
    assert!(
        events.iter().any(|(stage, seen_method, seen_owner, hit)| {
            *stage == ClassProofStage::DirectParentAccessorPrebody
                && seen_method == method
                && seen_owner.as_slice() == owner
                && !*hit
        }),
        "the accessor proof reads the selected parent header: {events:?}"
    );
    assert!(
        events.iter().any(|(stage, seen_method, seen_owner, hit)| {
            *stage == ClassProofStage::DirectParentFieldsPrebody
                && seen_method == method
                && seen_owner.as_slice() == owner
                && *hit
        }),
        "the field proof reuses that parent's cached header: {events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|(_, seen_method, seen_owner, hit)| {
                seen_method == method && seen_owner.as_slice() == owner && !*hit
            })
            .count(),
        1,
        "both proof families share one selected-header resolver read"
    );
}

// 消除原 fixture 的 accessor 调用，只保留三个真实父字段写。
// Header 预算停止必须发生在尚未取得的事实上，不能要求 memo hit 再付读取费。
fn open_direct_parent_field_only() -> (ArtifactSnapshot, ClassSourceRequest) {
    use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
    use std::io::{Cursor, Write};
    let (original, mut request) = open_direct_parent(false);
    let mut budget = crate::task_budget(&[]).unwrap();
    let declarations = Engine::new()
        .list_class_declarations(&original, &PhysicalScope::SnapshotAll, &mut budget)
        .unwrap();
    let mut output = Cursor::new(Vec::new());
    let mut archive = ZipArchiveWriter::new(&mut output);
    let mut changed = false;
    for item in declarations.items {
        let entry = item.definition.entry().unwrap();
        let read = original.prepared_class(entry, &mut budget).unwrap();
        let mut bytes = read.bytes().to_vec();
        if entry.raw_name.0 == b"dt29/SamePackageParentFamily$B.class" {
            let facts = jarde_reader::classfile::class_facts(&bytes, &mut budget).unwrap();
            let setter = facts
                .methods
                .iter()
                .find(|method| method.name.raw().0 == b"set")
                .unwrap();
            let code =
                jarde_reader::classfile::method_code_facts(&bytes, setter, &mut budget).unwrap();
            let call = code
                .instructions
                .iter()
                .position(|instruction| instruction.opcode == 0xb8)
                .unwrap();
            assert_eq!(code.instructions[call - 2].opcode, 0x2a); // aload_0
            assert_eq!(code.instructions[call - 1].opcode, 0x1c); // iload_2
            assert_eq!(code.instructions[call + 1].opcode, 0x57); // pop
            let start = code.code_span.start as usize + code.instructions[call - 2].bci as usize;
            let end = code.code_span.start as usize + code.instructions[call + 1].bci as usize + 1;
            bytes[start..end].fill(0x00);
            changed = true;
        }
        let (mut entry, config) = archive
            .new_file(EntryPath::verbatim(entry.raw_name.0.clone()))
            .compression_method(CompressionMethod::new(0))
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(&bytes).unwrap();
        let (_, descriptor) = writer.finish().unwrap();
        entry.finish(descriptor).unwrap();
    }
    assert!(changed);
    archive.finish().unwrap();
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(output.into_inner()), &mut budget)
        .unwrap();
    request.environment.snapshot = snapshot.id().clone();
    (snapshot, request)
}

fn exercise_direct_parent_stage(
    stage: ClassProofStage,
    control: InFlightControl,
    external_source: bool,
) {
    let (snapshot, request) = if stage == ClassProofStage::DirectParentFieldsPrebody
        && matches!(control, InFlightControl::CountedClassHeaders)
        && !external_source
    {
        open_direct_parent_field_only()
    } else {
        open_direct_parent(external_source)
    };
    let wide = run_h1(&snapshot, &request);
    assert!(matches!(wide.execution, ExecutionReport::Complete { .. }));
    let descriptor: &[u8] = if external_source {
        b"(Ldt29/FieldCast$B;Z)V"
    } else {
        b"(ZZ)V"
    };
    let wide_set = wide
        .methods
        .iter()
        .find(|member| {
            member.item.identity.name.0 == b"set" && member.item.identity.descriptor.0 == descriptor
        })
        .expect("the exact physical setter is selected");
    let class_source::ClassSourceOutcome::Recovered { analysis, .. } = &wide_set.outcome else {
        panic!("wide control retains a completed analysis of the selected setter");
    };
    assert!(matches!(
        analysis.execution,
        ExecutionReport::Complete { .. }
    ));
    let guard = arm(stage, control);
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.class_headers = u64::MAX;
    let mut budget = Budget::new(limits);
    let crate::OperationOutcome::Performed(stopped) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    else {
        panic!("the selected class keeps its public report after a real proof stop");
    };
    let observer = observation();
    drop(guard);
    assert_execution_stop(&stopped, control);
    assert_observer_stopped(&observer, control);
    assert_no_post_stop_body_work(&stopped, &observer);
    assert!(
        !observer.budget_token.is_cancelled(),
        "both prebody stages use an independent ledger token"
    );
    assert_eq!(
        *observer.stages.lock().unwrap(),
        vec![stage],
        "the first stop must block every later proof stage"
    );
    let expected_report_channel = matches!(control, InFlightControl::CountedClassHeaders);
    assert_eq!(
        *observer.stop_from_report.lock().unwrap(),
        Some(expected_report_channel),
        "observe the actual typed Error or resolver Report channel"
    );
    let first_stop = observer
        .first_ledger_stop
        .lock()
        .unwrap()
        .clone()
        .expect("a real ledger refusal was already recorded at handoff");
    assert_eq!(
        budget.ledger().unwrap().stop_reason(),
        Some(first_stop.clone()),
        "later token notification must not replace the first ledger stop"
    );
    match control {
        InFlightControl::CancelAfterRealCharge => {
            assert_eq!(first_stop.kind, BulkStopKind::Cancelled);
            assert_eq!(first_stop.dimension, None);
            assert_eq!(observer.charge_count.load(Ordering::SeqCst), 1);
            let at_stop = observer.usage_at_stop.lock().unwrap();
            assert!(
                at_stop.as_ref().unwrap().analysis_steps > observer.usage_at_entry.analysis_steps,
                "the triggering accepted proof charge stays paid"
            );
        }
        InFlightControl::ExpiredLedgerCheckpoint => {
            assert_eq!(first_stop.kind, BulkStopKind::Budget);
            assert_eq!(first_stop.dimension, Some(BudgetDimension::ElapsedMillis));
        }
        InFlightControl::CountedClassHeaders => {
            assert_eq!(first_stop.kind, BulkStopKind::Budget);
            assert_eq!(first_stop.dimension, Some(BudgetDimension::ClassHeaders));
            let expected: &[u8] = if external_source {
                b"dt29/FieldCast$B"
            } else {
                b"dt29/SamePackageParentFamily$A"
            };
            assert_eq!(
                *observer.header_reads.lock().unwrap(),
                vec![expected.to_vec()],
                "the actual resolver callback proves source B or owner A was attempted"
            );
            let original = observer.report_diagnostics.lock().unwrap();
            let original = original.as_ref().expect("the original Report was observed");
            assert!(!original.is_empty());
            for diagnostic in original {
                let expected = serde_json::to_value(diagnostic).unwrap();
                assert!(
                    stopped
                        .diagnostics
                        .iter()
                        .any(|actual| { serde_json::to_value(actual).unwrap() == expected }),
                    "every original resolver diagnostic is retained: {diagnostic:?}"
                );
            }
            assert!(stopped.diagnostics.iter().any(|diagnostic| {
                diagnostic.message
                    == "budget exceeded for ClassHeaders: limit=0, consumed=0, requested=1"
            }));
        }
    }
    if !expected_report_channel {
        assert!(observer.header_reads.lock().unwrap().is_empty());
        let original = observer.error_code_message.lock().unwrap();
        let (code, message) = original.as_ref().expect("the original Error was observed");
        assert!(
            stopped
                .diagnostics
                .iter()
                .any(|diagnostic| { &diagnostic.code == code && &diagnostic.message == message })
        );
    }
    let expected_prefix: Vec<_> = wide
        .methods
        .iter()
        .filter(|member| member.item.index < wide_set.item.index)
        .collect();
    assert_eq!(
        expected_prefix.len(),
        1,
        "the physical constructor is the reliable prefix"
    );
    assert_eq!(
        stopped.methods.len(),
        expected_prefix.len(),
        "no unpaid stopped setter record is force-published after ledger refusal"
    );
    for (actual, expected) in stopped.methods.iter().zip(expected_prefix) {
        assert_eq!(actual.item.identity, expected.item.identity);
        assert_eq!(actual.text, expected.text);
        assert!(stopped.text.contains("super();"));
        let class_source::ClassSourceOutcome::Recovered { report: body, .. } = &actual.outcome
        else {
            panic!("the admitted prefix retains its actual recovery");
        };
        let class_source::ClassSourceOutcome::Recovered {
            report: wide_body, ..
        } = &expected.outcome
        else {
            panic!("the wide prefix retains its actual recovery");
        };
        assert!(!wide_body.source_map.is_empty());
        assert_eq!(body.source_map.segments(), wide_body.source_map.segments());
    }
    assert!(
        stopped
            .coverage
            .artifact_structural
            .scanned
            .iter()
            .any(|range| {
                range.label == "class_source_bodies" && range.end > wide_set.item.index
            })
    );
    assert!(
        !stopped
            .coverage
            .artifact_structural
            .skipped
            .iter()
            .any(|range| {
                range.label == "class_source_bodies" && range.start > wide_set.item.index
            }),
        "the setter is the last physical method; do not invent a skipped suffix"
    );
}

#[test]
fn public_dt29_accessor_real_charge_cancellation_stops_before_field_proof() {
    exercise_direct_parent_stage(
        ClassProofStage::DirectParentAccessorPrebody,
        InFlightControl::CancelAfterRealCharge,
        false,
    );
}

#[test]
fn public_dt29_accessor_real_deadline_stops_before_field_proof() {
    exercise_direct_parent_stage(
        ClassProofStage::DirectParentAccessorPrebody,
        InFlightControl::ExpiredLedgerCheckpoint,
        false,
    );
}

#[test]
fn public_dt29_accessor_header_report_stop_preserves_first_dimension() {
    exercise_direct_parent_stage(
        ClassProofStage::DirectParentAccessorPrebody,
        InFlightControl::CountedClassHeaders,
        false,
    );
}

#[test]
fn public_dt29_field_real_charge_cancellation_keeps_constructor_prefix() {
    exercise_direct_parent_stage(
        ClassProofStage::DirectParentFieldsPrebody,
        InFlightControl::CancelAfterRealCharge,
        false,
    );
}

#[test]
fn public_dt29_field_real_deadline_keeps_constructor_prefix() {
    exercise_direct_parent_stage(
        ClassProofStage::DirectParentFieldsPrebody,
        InFlightControl::ExpiredLedgerCheckpoint,
        false,
    );
}

#[test]
fn public_dt29_field_header_report_stop_preserves_first_dimension() {
    exercise_direct_parent_stage(
        ClassProofStage::DirectParentFieldsPrebody,
        InFlightControl::CountedClassHeaders,
        false,
    );
}

#[test]
fn public_external_source_header_report_stop_precedes_owner_and_field_work() {
    exercise_direct_parent_stage(
        ClassProofStage::DirectParentAccessorPrebody,
        InFlightControl::CountedClassHeaders,
        true,
    );
}
const EM11_JAR: &[u8] = include_bytes!("../../../tests/fixtures/em11-reference-overload.jar");

fn open_em11_reference() -> (ArtifactSnapshot, ClassSourceRequest) {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.class_headers = u64::MAX;
    let snapshot = Engine::new()
        .open(
            ArtifactInput::bytes(EM11_JAR.to_vec()),
            &mut Budget::new(limits),
        )
        .unwrap();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("em11/InputHierarchyCalls"),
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
            loader: LoaderId("app".to_owned()),
        },
    };
    (snapshot, request)
}

fn exercise_em11_reference_stop(control: InFlightControl) {
    let (snapshot, request) = open_em11_reference();
    let wide = run_h1(&snapshot, &request);
    assert!(matches!(wide.execution, ExecutionReport::Complete { .. }));
    let run = wide
        .methods
        .iter()
        .find(|member| {
            member.item.identity.name.0 == b"run"
                && member.item.identity.descriptor.0 == b"()Ljava/lang/String;"
        })
        .expect("the selected physical overload caller exists");
    assert!(run.text.contains("take((em11.HMid) new em11.HLeaf())"));
    let method = run.item.identity.clone();
    let guard = arm_method(&method, control);
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.class_headers = u64::MAX;
    let mut budget = Budget::new(limits);
    let crate::OperationOutcome::Performed(stopped) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    else {
        panic!("a legal public request retains its report");
    };
    let observer = observation();
    drop(guard);
    eprintln!(
        "EM11 proof stop observation {}",
        serde_json::json!({
            "control": format!("{control:?}"), "method": method,
            "original_report": *observer.original_report.lock().unwrap(),
            "original_error": *observer.original_error.lock().unwrap(),
            "original_usage": *observer.original_usage.lock().unwrap(),
            "handoff_usage": *observer.usage_at_stop.lock().unwrap(),
            "handoff_report_channel": *observer.stop_from_report.lock().unwrap(),
            "handoff_method": *observer.handoff_method.lock().unwrap(),
            "header_reads": *observer.header_reads.lock().unwrap(),
            "stages": observer.stages.lock().unwrap().iter().map(|s|format!("{s:?}")).collect::<Vec<_>>(),
            "ledger_entries": observer.entries.lock().unwrap().iter().map(|s|format!("{s:?}")).collect::<Vec<_>>(),
            "class_execution": stopped.execution,
        })
    );
    let from_report = matches!(control, InFlightControl::CountedClassHeaders);
    assert_eq!(
        observer.original_report.lock().unwrap().is_some(),
        from_report,
        "the real resolver report is observed before any lossy adapter"
    );
    assert_eq!(
        observer.original_error.lock().unwrap().is_some(),
        !from_report,
        "the real directly returned error is observed before its old catch arm"
    );
    assert_execution_stop(&stopped, control);
    assert_observer_stopped(&observer, control);
    assert_eq!(
        *observer.stages.lock().unwrap(),
        vec![ClassProofStage::ReferenceOverloadPrebody],
        "same-method direct-parent, snapshot and postbody stages must stay observable and unentered"
    );
    assert_eq!(
        *observer.handoff_method.lock().unwrap(),
        Some(method.clone())
    );
    assert!(
        matches!(
            *observer.handoff_analysis.lock().unwrap(),
            Some(ExecutionReport::Complete { .. })
        ),
        "the unpublished stopped member retains its completed analysis"
    );
    assert_eq!(
        *observer.stop_from_report.lock().unwrap(),
        Some(from_report)
    );
    assert!(
        !observer.budget_token.is_cancelled(),
        "the local budget token stays independent"
    );
    assert_no_post_stop_body_work(&stopped, &observer);
    let original_usage = observer.original_usage.lock().unwrap().clone().unwrap();
    let handoff_usage = observer.usage_at_stop.lock().unwrap().clone().unwrap();
    for dimension in CountedBudgetDimension::ALL {
        assert_eq!(
            original_usage.counted_usage(dimension),
            handoff_usage.counted_usage(dimension),
            "the first origin reaches handoff with no extra work for {dimension:?}"
        );
    }
    let pending = observer.pending_recovery.lock().unwrap();
    let pending = pending
        .as_ref()
        .expect("the existing prebody factory returned its actual report");
    assert!(!pending.produced());
    assert_eq!(pending.content, jarde_java::RecoveryContent::NotProduced);
    assert!(pending.text.is_empty() && pending.source_map.is_empty());
    if from_report {
        assert_eq!(
            *observer.header_reads.lock().unwrap(),
            vec![b"em11/HLeaf".to_vec()]
        );
        let original = observer.original_report.lock().unwrap();
        let (execution, diagnostics) = original.as_ref().unwrap();
        assert!(!diagnostics.is_empty());
        assert_eq!(
            serde_json::to_value(&pending.execution).unwrap(),
            serde_json::to_value(execution).unwrap()
        );
        assert_eq!(
            serde_json::to_value(pending.diagnostics.as_slice()).unwrap(),
            serde_json::to_value(diagnostics).unwrap()
        );
        for d in diagnostics {
            assert!(
                stopped
                    .diagnostics
                    .iter()
                    .any(|actual| serde_json::to_value(actual).unwrap()
                        == serde_json::to_value(d).unwrap())
            );
        }
    } else {
        assert!(observer.header_reads.lock().unwrap().is_empty());
        let original = observer.original_error.lock().unwrap();
        assert_eq!(*original, *observer.error_code_message.lock().unwrap());
        let (code, message) = original.as_ref().unwrap();
        assert!(
            pending
                .diagnostics
                .iter()
                .any(|d| &d.code == code && &d.message == message)
        );
    }
    let first = observer.first_ledger_stop.lock().unwrap().clone().unwrap();
    assert_eq!(budget.ledger().unwrap().stop_reason(), Some(first.clone()));
    match control {
        InFlightControl::CancelAfterRealCharge => {
            assert_eq!(first.kind, BulkStopKind::Cancelled);
            assert_eq!(observer.charge_count.load(Ordering::SeqCst), 1);
            assert!(original_usage.analysis_steps > observer.usage_at_entry.analysis_steps);
        }
        InFlightControl::ExpiredLedgerCheckpoint => {
            assert_eq!(first.dimension, Some(BudgetDimension::ElapsedMillis))
        }
        InFlightControl::CountedClassHeaders => {
            assert_eq!(first.dimension, Some(BudgetDimension::ClassHeaders))
        }
    }
    let prefix: Vec<_> = wide
        .methods
        .iter()
        .filter(|m| m.item.index < run.item.index)
        .collect();
    assert_eq!(
        prefix.len(),
        3,
        "constructor and two take overloads precede run"
    );
    assert_eq!(
        stopped.methods.len(),
        prefix.len(),
        "do not publish an unpaid stopped record"
    );
    for (actual, expected) in stopped.methods.iter().zip(prefix) {
        assert_eq!(actual.item.identity, expected.item.identity);
        assert_eq!(actual.text, expected.text);
        let (
            class_source::ClassSourceOutcome::Recovered { report: a, .. },
            class_source::ClassSourceOutcome::Recovered { report: b, .. },
        ) = (&actual.outcome, &expected.outcome)
        else {
            panic!("the paid prefix retains recovered method results");
        };
        assert_eq!(a.source_map.segments(), b.source_map.segments());
    }
}

#[test]
fn public_em11_reference_real_charge_cancellation_has_no_later_proof_work() {
    exercise_em11_reference_stop(InFlightControl::CancelAfterRealCharge);
}

#[test]
fn public_em11_reference_real_deadline_preserves_first_error() {
    exercise_em11_reference_stop(InFlightControl::ExpiredLedgerCheckpoint);
}

#[test]
fn public_em11_reference_header_report_preserves_original_stop_and_diagnostics() {
    exercise_em11_reference_stop(InFlightControl::CountedClassHeaders);
}
