use super::*;
use crate::{ClassNameQuery, ClassRef, EnvironmentPolicy, EnvironmentRequest, MethodRef};
use jarde_reader::budget::{BudgetDimension, CancellationToken};
use jarde_reader::ledger::{
    LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
};
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::cell::RefCell;
use std::io::{Cursor, Write};
use std::rc::Rc;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

// Only the selected method's real proof entry can consume this scoped test callback. A normal
// build has neither the callback nor its call site; an unconfigured test does nothing here.
type ProofStart = Box<dyn FnOnce(&mut Budget)>;
thread_local! {
    static PROOF_START: RefCell<Option<ProofStart>> = const { RefCell::new(None) };
    static PROOF_OBSERVER: RefCell<Option<Arc<ProofObserver>>> = const { RefCell::new(None) };
}

pub(super) fn at_proof_start(request: &crate::ir::MethodAnalysisRequest, budget: &mut Budget) {
    if request.method.name.0 != b"defaultCall" || request.method.descriptor.0 != b"()I" {
        return;
    }
    let start = PROOF_START.with(|slot| slot.borrow_mut().take());
    if let Some(start) = start {
        start(budget);
    }
}

#[derive(Clone, Debug)]
struct LocalDepthStop {
    dimension: BudgetDimension,
    limit: u64,
    consumed: u64,
    requested: u64,
    usage: UsageSnapshot,
    observer_entries: Vec<LedgerSite>,
}

struct ProofStartGuard;

impl Drop for ProofStartGuard {
    fn drop(&mut self) {
        PROOF_START.with(|slot| {
            slot.replace(None);
        });
        PROOF_OBSERVER.with(|slot| {
            slot.replace(None);
        });
    }
}

#[derive(Clone, Copy, Debug)]
enum Control {
    CancelAfterCharge,
    AnalysisSteps,
    ClassHeaders,
    ExpiredLedger,
    LocalDependencyDepth,
}

#[derive(Debug)]
struct ProofObserver {
    cancel_after_charge: bool,
    token: CancellationToken,
    charges: AtomicUsize,
    entries: Mutex<Vec<LedgerSite>>,
    refusals: Mutex<Vec<Option<BudgetDimension>>>,
    refused_entries: Mutex<Vec<usize>>,
    local_depth_stop: Mutex<Option<LocalDepthStop>>,
}

impl LedgerObserver for ProofObserver {
    fn entry(&self, site: LedgerSite, _timing: Option<LedgerEntryTiming>) {
        self.entries.lock().unwrap().push(site);
        if matches!(site, LedgerSite::Charge(_)) {
            let previous = self.charges.fetch_add(1, Ordering::SeqCst);
            if self.cancel_after_charge && previous == 0 {
                self.token.cancel();
            }
        }
    }

    fn refusal(&self, _site: LedgerSite, dimension: Option<BudgetDimension>) {
        self.refusals.lock().unwrap().push(dimension);
        self.refused_entries
            .lock()
            .unwrap()
            .push(self.entries.lock().unwrap().len() - 1);
    }
}

struct ObservedProof {
    before: UsageSnapshot,
    ledger: OperationLedger,
    observer: Arc<ProofObserver>,
}

type ProofObservation = Rc<RefCell<Option<ObservedProof>>>;

/// Called only from the real proof `Err` arm. It records the local Budget error and the
/// operation-ledger observer position without polling or manufacturing a stop.
pub(super) fn at_local_depth_stop(error: &Error, budget: &Budget) {
    let Error::BudgetExceeded {
        dimension: BudgetDimension::DependencyDepth,
        limit,
        consumed,
        requested,
    } = error
    else {
        return;
    };
    PROOF_OBSERVER.with(|slot| {
        let Some(observer) = slot.borrow().as_ref().cloned() else {
            return;
        };
        let observer_entries = observer.entries.lock().unwrap().clone();
        let stop = LocalDepthStop {
            dimension: BudgetDimension::DependencyDepth,
            limit: *limit,
            consumed: *consumed,
            requested: *requested,
            usage: budget.usage(),
            observer_entries,
        };
        let previous = observer.local_depth_stop.lock().unwrap().replace(stop);
        assert!(
            previous.is_none(),
            "the proof records only its first local stop"
        );
    });
}

fn install(control: Control) -> (ProofStartGuard, ProofObservation) {
    let observed = Rc::new(RefCell::new(None));
    let output = Rc::clone(&observed);
    PROOF_START.with(|slot| {
        let mut slot = slot.borrow_mut();
        assert!(slot.is_none(), "proof start controls do not nest");
        *slot = Some(Box::new(move |budget| {
            let before = budget.usage();
            let token = budget.cancellation_token();
            assert!(
                !token.is_cancelled(),
                "cancellation starts clear at the actual proof"
            );
            let mut limits = budget.limits().clone();
            // A later emitter would fail too. It must never replace the proof's first stop.
            if !matches!(control, Control::LocalDependencyDepth) {
                limits.output_bytes = 0;
            }
            match control {
                Control::AnalysisSteps => limits.analysis_steps = 0,
                Control::ClassHeaders => limits.class_headers = 0,
                Control::ExpiredLedger => limits.elapsed_millis = 0,
                Control::CancelAfterCharge => {}
                // The caller's local depth limit remains zero; only this attached operation
                // ledger sees a wide depth bound, so a local stop cannot latch it.
                Control::LocalDependencyDepth => limits.dependency_depth = u64::MAX,
            }
            // This new *operation ledger* starts at this precise boundary. The caller's
            // existing local Budget, usage, token and completed analysis remain untouched.
            // In the deadline case the next real proof poll observes its actual elapsed=0
            // bound; no clock, StopReason or Error is injected by the test.
            let entry = Budget::with_cancellation_token(limits, token.clone());
            let observer = Arc::new(ProofObserver {
                cancel_after_charge: matches!(control, Control::CancelAfterCharge),
                token,
                charges: AtomicUsize::new(0),
                entries: Mutex::new(Vec::new()),
                refusals: Mutex::new(Vec::new()),
                refused_entries: Mutex::new(Vec::new()),
                local_depth_stop: Mutex::new(None),
            });
            let ledger = OperationLedger::new(&entry).with_observer(observer.clone());
            if matches!(control, Control::LocalDependencyDepth) {
                PROOF_OBSERVER.with(|slot| {
                    assert!(slot.borrow().is_none(), "proof observer is scoped");
                    slot.replace(Some(observer.clone()));
                });
            }
            budget.with_ledger(ledger.clone(), UsageOwner::Methods);
            *output.borrow_mut() = Some(ObservedProof {
                before,
                ledger,
                observer,
            });
        }));
    });
    (ProofStartGuard, observed)
}

fn budget() -> Budget {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    Budget::new(limits)
}

fn local_dependency_depth_zero_budget() -> Budget {
    let mut limits = crate::task_budget(&[]).unwrap().limits().clone();
    limits.elapsed_millis = u64::MAX;
    limits.dependency_depth = 0;
    Budget::new(limits)
}

fn open() -> ArtifactSnapshot {
    let mut archive = Cursor::new(Vec::new());
    {
        let mut writer = ZipArchiveWriter::new(&mut archive);
        let entries: &[(&[u8], &[u8])] = &[
            (
                b"SpecialProbe.class",
                include_bytes!("../../../tests/fixtures/p3-special-dispatch/v8/SpecialProbe.class"),
            ),
            (
                b"BaseProbe.class",
                include_bytes!("../../../tests/fixtures/p3-special-dispatch/v8/BaseProbe.class"),
            ),
            (
                b"DefaultProbe.class",
                include_bytes!("../../../tests/fixtures/p3-special-dispatch/v8/DefaultProbe.class"),
            ),
        ];
        for (name, bytes) in entries {
            let (mut entry, config) = writer
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .unwrap();
            let mut output = config.wrap(&mut entry);
            output.write_all(bytes).unwrap();
            let (_, descriptor) = output.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        writer.finish().unwrap();
    }
    Engine::new()
        .open(ArtifactInput::bytes(archive.into_inner()), &mut budget())
        .unwrap()
}

fn request(snapshot: &ArtifactSnapshot) -> MethodOperationRequest {
    MethodOperationRequest {
        method: MethodRef::Name {
            class: ClassNameQuery::internal("SpecialProbe"),
            name: JvmBytes(b"defaultCall".to_vec()),
            descriptor: Some(JvmBytes(b"()I".to_vec())),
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
    }
}

fn recover(snapshot: &ArtifactSnapshot) -> MethodRecoveryReport {
    let crate::OperationOutcome::Performed(report) = Engine::new()
        .recover_target_with_evidence(
            slice::from_ref(snapshot),
            crate::SourceTarget::JAVA_8,
            &request(snapshot),
            &RecoveryEvidenceRequest::all(),
            &mut budget(),
        )
        .unwrap()
    else {
        panic!("one physical method is selected");
    };
    report
}

fn without_elapsed(mut value: serde_json::Value) -> serde_json::Value {
    fn clear(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                for (key, value) in fields {
                    if key == "elapsed_millis" {
                        *value = 0.into();
                    } else {
                        clear(value);
                    }
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    clear(value);
                }
            }
            _ => {}
        }
    }
    clear(&mut value);
    value
}

fn assert_no_post_proof_work(report: &MethodRecoveryReport, observed: &ObservedProof) {
    let recovery = report.recovered.recovery();
    assert!(matches!(
        report.recovered.analysis().execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(matches!(
        recovery.outcome,
        jarde_java::RecoveryOutcome::Stopped(_)
    ));
    assert_eq!(recovery.content, RecoveryContent::NotProduced);
    assert!(recovery.text.is_empty());
    assert!(recovery.source_map.is_empty());
    assert!(recovery.declaration.is_none());
    assert!(recovery.artifact.binding().is_none());
    assert_eq!(report.presentation.execution, recovery.execution);
    assert!(report.presentation.stop.is_some());
    let proof_usage = observed.ledger.usage();
    for dimension in CountedBudgetDimension::ALL {
        assert_eq!(
            report.usage.counted_usage(dimension),
            observed.before.counted_usage(dimension) + proof_usage.counted_usage(dimension),
            "only the real proof's admitted work follows the completed analysis: {dimension:?}"
        );
    }
    assert_eq!(report.usage.output_bytes, observed.before.output_bytes);
    assert_eq!(report.usage.output_bytes, 0);
    let entries = observed.observer.entries.lock().unwrap();
    let refused = observed.observer.refused_entries.lock().unwrap();
    let first_refusal = *refused
        .first()
        .expect("the real proof observed its first stop");
    for (index, entry) in entries.iter().enumerate().skip(first_refusal + 1) {
        if matches!(entry, LedgerSite::Charge(_)) {
            assert!(
                refused.contains(&index),
                "no new work can receive a charge permit after the first proof refusal"
            );
        }
    }
    for category in recovery.evidence.categories() {
        assert_eq!(category.state, jarde_java::EvidenceState::NotPerformed);
    }
}

#[test]
fn public_proof_charge_cancellation_keeps_analysis_and_no_artifact() {
    let snapshot = open();
    let wide = recover(&snapshot);
    assert!(
        wide.recovered
            .recovery()
            .text
            .contains("DefaultProbe.super.value()")
    );
    let (_guard, observed) = install(Control::CancelAfterCharge);
    let report = recover(&snapshot);
    let observed = observed.borrow();
    let observed = observed
        .as_ref()
        .expect("the public path reached the actual interface proof");
    assert_no_post_proof_work(&report, observed);
    assert!(matches!(
        report.presentation.execution,
        ExecutionReport::Cancelled { .. }
    ));
    assert!(matches!(
        report.recovered.recovery().outcome,
        jarde_java::RecoveryOutcome::Stopped(StopReason::Cancelled { at: None })
    ));
    assert_eq!(observed.observer.charges.load(Ordering::SeqCst), 1);
    assert_eq!(observed.ledger.usage().analysis_steps, 1);
    assert!(observed.observer.token.is_cancelled());
    assert!(!observed.observer.refusals.lock().unwrap().is_empty());
    assert_eq!(
        without_elapsed(serde_json::to_value(report.recovered.analysis()).unwrap()),
        without_elapsed(serde_json::to_value(wide.recovered.analysis()).unwrap())
    );
}

#[test]
fn public_proof_counted_limits_preserve_analysis_and_metadata_dimensions() {
    for (control, dimension) in [
        (Control::AnalysisSteps, BudgetDimension::AnalysisSteps),
        (Control::ClassHeaders, BudgetDimension::ClassHeaders),
    ] {
        let snapshot = open();
        let (_guard, observed) = install(control);
        let report = recover(&snapshot);
        let observed = observed.borrow();
        let observed = observed
            .as_ref()
            .expect("the public path reached the actual proof");
        assert_no_post_proof_work(&report, observed);
        assert!(
            matches!(report.presentation.execution, ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded { dimension: actual }, .. } if actual == dimension)
        );
        match dimension {
            BudgetDimension::AnalysisSteps => assert!(matches!(
                report.recovered.recovery().outcome,
                jarde_java::RecoveryOutcome::Stopped(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    written: 0,
                    limit: 0,
                    at: None,
                    ..
                })
            )),
            BudgetDimension::ClassHeaders => assert!(matches!(
                report.recovered.recovery().outcome,
                jarde_java::RecoveryOutcome::Stopped(StopReason::Interrupted {
                    code: "jre_budget_interrupted",
                    at: None,
                })
            )),
            _ => unreachable!("this test selects the original-error and report-only channels"),
        }
        assert!(
            observed
                .observer
                .refusals
                .lock()
                .unwrap()
                .contains(&Some(dimension))
        );
        assert_eq!(
            report.recovered.recovery().diagnostics[0].message,
            format!("budget exceeded for {dimension:?}: limit=0, consumed=0, requested=1")
        );
        // The ledger latches a budget refusal by cancelling its shared token. Keep the
        // original Budget record/report even though a later poll would return Cancelled.
        assert!(observed.observer.token.is_cancelled());
        assert_eq!(
            *observed.observer.refusals.lock().unwrap(),
            vec![Some(dimension)],
            "the original proof refusal is not followed by a synthetic re-charge"
        );
        let entries = observed.observer.entries.lock().unwrap();
        let refused = observed.observer.refused_entries.lock().unwrap();
        let first_refusal = *refused.first().expect("a real proof charge refused");
        assert_eq!(
            entries.len(),
            first_refusal + 1,
            "no poll, charge or proof work follows the first refusal"
        );
        drop(refused);
        drop(entries);
        let first_stop = observed
            .ledger
            .stop_reason()
            .expect("the ledger records its budget stop");
        assert_eq!(first_stop.kind, jarde_reader::ledger::BulkStopKind::Budget);
        assert_eq!(first_stop.dimension, Some(dimension));
    }
}

#[test]
fn public_proof_first_poll_observes_the_actual_expired_ledger_deadline() {
    let snapshot = open();
    let (_guard, observed) = install(Control::ExpiredLedger);
    let report = recover(&snapshot);
    let observed = observed.borrow();
    let observed = observed
        .as_ref()
        .expect("analysis completed before the deadline control attached");
    assert_no_post_proof_work(&report, observed);
    assert!(matches!(
        report.presentation.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::ElapsedMillis
            },
            ..
        }
    ));
    assert!(matches!(
        report.recovered.recovery().outcome,
        jarde_java::RecoveryOutcome::Stopped(StopReason::Budget {
            dimension: BudgetDimension::ElapsedMillis,
            at: None,
            ..
        })
    ));
    assert_eq!(
        *observed.observer.entries.lock().unwrap(),
        vec![LedgerSite::Checkpoint]
    );
    assert_eq!(observed.observer.charges.load(Ordering::SeqCst), 0);
    assert_eq!(
        *observed.observer.refusals.lock().unwrap(),
        vec![Some(BudgetDimension::ElapsedMillis)]
    );
    assert!(
        report.recovered.recovery().diagnostics[0]
            .message
            .contains("ElapsedMillis: limit=0")
    );
    assert!(observed.observer.token.is_cancelled());
    let first_stop = observed
        .ledger
        .stop_reason()
        .expect("the ledger records its budget stop");
    assert_eq!(first_stop.kind, jarde_reader::ledger::BulkStopKind::Budget);
    assert_eq!(first_stop.dimension, Some(BudgetDimension::ElapsedMillis));

    assert!(observed.before.method_bodies > 0);
    assert!(observed.before.analysis_steps > 0);
}

#[test]
fn class_source_public_proof_cancellation_retains_the_reliable_prefix() {
    let snapshot = open();
    let request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("SpecialProbe"),
        },
        environment: request(&snapshot).environment,
    };
    let crate::OperationOutcome::Performed(wide) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget(),
        )
        .unwrap()
    else {
        panic!("the wide control selects one physical class");
    };
    assert!(matches!(wide.execution, ExecutionReport::Complete { .. }));
    let position = wide
        .methods
        .iter()
        .position(|method| method.item.identity.name.0 == b"defaultCall")
        .unwrap();
    assert!(
        wide.methods[position]
            .text
            .contains("DefaultProbe.super.value()")
    );

    let (_guard, observed) = install(Control::CancelAfterCharge);
    let crate::OperationOutcome::Performed(report) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget(),
        )
        .unwrap()
    else {
        panic!("one physical class is selected");
    };
    let observed = observed.borrow();
    let observed = observed
        .as_ref()
        .expect("defaultCall reached its real interface proof");
    assert_eq!(observed.observer.charges.load(Ordering::SeqCst), 1);
    assert_eq!(observed.ledger.usage().analysis_steps, 1);
    assert!(observed.observer.token.is_cancelled());
    assert!(matches!(
        report.execution,
        ExecutionReport::Cancelled { .. }
    ));

    // The stop is merged before the member publication permit. With the token cancelled,
    // ResultItems cannot be acquired, so defaultCall itself is not a published member.
    assert_eq!(report.methods.len(), position);
    for (published, completed) in report.methods.iter().zip(&wide.methods[..position]) {
        assert_eq!(published.item.identity, completed.item.identity);
        assert_eq!(published.text, completed.text);
    }
    assert!(report.methods.iter().any(|member|
        matches!(&member.outcome, crate::ClassSourceOutcome::Recovered { report, .. } if report.produced())));

    // Body coverage records work actually entered, including the unpublishable method.
    // No body after defaultCall was entered, decoded or charged.
    let attempted = u64::try_from(position + 1).unwrap();
    assert!(
        report
            .coverage
            .artifact_structural
            .scanned
            .iter()
            .any(|range| range.label == "class_source_bodies"
                && range.start == 0
                && range.end == attempted)
    );
    assert!(
        report
            .coverage
            .artifact_structural
            .skipped
            .iter()
            .any(|range| range.label == "class_source_bodies"
                && range.start == attempted
                && range.end == u64::try_from(wide.methods.len()).unwrap())
    );
    assert_eq!(report.usage.method_bodies, observed.before.method_bodies);
    assert_eq!(report.usage.code_bytes, observed.before.code_bytes);
    assert_eq!(report.usage.result_items, observed.before.result_items);
    assert_eq!(report.usage.output_bytes, observed.before.output_bytes);
    let proof_usage = observed.ledger.usage();
    for dimension in CountedBudgetDimension::ALL {
        assert_eq!(
            report.usage.counted_usage(dimension),
            observed.before.counted_usage(dimension) + proof_usage.counted_usage(dimension),
            "the admitted prefix and one real proof charge are the only charged work: {dimension:?}"
        );
    }
}

#[test]
fn class_source_local_dependency_depth_stop_is_nonsticky_and_publishes_only_the_stop_record() {
    let snapshot = open();
    let class_request = ClassSourceRequest {
        source_target: crate::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("SpecialProbe"),
        },
        environment: request(&snapshot).environment,
    };
    let engine = Engine::new();
    let crate::OperationOutcome::Performed(wide) = engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &class_request,
            &RecoveryEvidenceRequest::all(),
            &mut budget(),
        )
        .unwrap()
    else {
        panic!("the wide control selects one physical class");
    };
    assert!(matches!(&wide.execution, ExecutionReport::Complete { .. }));
    let position = wide
        .methods
        .iter()
        .position(|method| method.item.identity.name.0 == b"defaultCall")
        .expect("proof member is present");
    assert!(
        position > 0,
        "the control has a genuinely retained earlier member"
    );
    assert!(
        wide.methods[position]
            .text
            .contains("DefaultProbe.super.value()")
    );

    let (_guard, observed) = install(Control::LocalDependencyDepth);
    let mut local_budget = local_dependency_depth_zero_budget();
    let crate::OperationOutcome::Performed(report) = engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &class_request,
            &RecoveryEvidenceRequest::all(),
            &mut local_budget,
        )
        .unwrap()
    else {
        panic!("local proof stop retains the selected class report");
    };
    let observed = observed.borrow();
    let observed = observed
        .as_ref()
        .expect("the selected member reached the real proof");
    let stop = observed
        .observer
        .local_depth_stop
        .lock()
        .unwrap()
        .clone()
        .expect("the real catch branch captured its DependencyDepth error");
    assert_eq!(stop.dimension, BudgetDimension::DependencyDepth);
    assert_eq!((stop.limit, stop.consumed, stop.requested), (0, 0, 1));
    assert_eq!(stop.usage.dependency_depth, 0);
    assert!(!observed.observer.token.is_cancelled());
    assert!(
        observed.observer.refusals.lock().unwrap().is_empty(),
        "the wide operation ledger did not refuse or latch the local depth error"
    );
    assert_eq!(
        observed.ledger.usage().dependency_depth,
        0,
        "local rejection occurs before the attached ledger's depth observer"
    );
    assert_eq!(
        stop.observer_entries.last(),
        Some(&LedgerSite::Checkpoint),
        "the captured observer position ends at the actual poll before the local check"
    );

    assert!(
        matches!(
            &report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::DependencyDepth
                },
                ..
            }
        ),
        "{:?}",
        report.execution
    );
    assert_eq!(
        report.methods.len(),
        position + 1,
        "the already-admitted stopped member is published, but no later body is entered"
    );
    for (published, completed) in report.methods[..position]
        .iter()
        .zip(&wide.methods[..position])
    {
        assert_eq!(published.item.identity, completed.item.identity);
        assert_eq!(published.text, completed.text);
    }
    assert_eq!(
        report.methods[position].item.identity,
        wide.methods[position].item.identity
    );
    let crate::ClassSourceOutcome::Recovered {
        report: stopped,
        analysis,
    } = &report.methods[position].outcome
    else {
        panic!("the selected proof stop is retained in its member result");
    };
    assert!(matches!(
        &analysis.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(matches!(
        &stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::DependencyDepth
            },
            ..
        }
    ));
    assert!(matches!(
        &stopped.outcome,
        jarde_java::RecoveryOutcome::Stopped(jarde_java::StopReason::Budget {
            dimension: BudgetDimension::DependencyDepth,
            at: None,
            ..
        })
    ));
    assert_eq!(stopped.content, RecoveryContent::NotProduced);
    assert!(stopped.text.is_empty());
    assert!(stopped.source_map.is_empty());
    assert_eq!(stopped.diagnostics.len(), 1);
    assert!(stopped.diagnostics[0].message.contains("DependencyDepth"));
    let attempted = u64::try_from(position + 1).unwrap();
    assert!(
        report
            .coverage
            .artifact_structural
            .scanned
            .iter()
            .any(|range| range.label == "class_source_bodies"
                && range.start == 0
                && range.end == attempted)
    );
    assert!(
        report
            .coverage
            .artifact_structural
            .skipped
            .iter()
            .any(|range| range.label == "class_source_bodies"
                && range.start == attempted
                && range.end == u64::try_from(wide.methods.len()).unwrap())
    );

    // The only post-catch counted work permitted is publishing this one stopped member's
    // ResultItems record. Analysis/IR/class metadata/body work and output remain at catch values.
    for dimension in CountedBudgetDimension::ALL {
        let before = stop.usage.counted_usage(dimension);
        let after = report.usage.counted_usage(dimension);
        if dimension == CountedBudgetDimension::ResultItems {
            assert_eq!(after, before + 1, "one stopped member is published");
        } else {
            assert_eq!(after, before, "no post-stop work for {dimension:?}");
        }
    }
    assert_eq!(report.usage.dependency_depth, stop.usage.dependency_depth);
    assert_eq!(report.usage.output_bytes, stop.usage.output_bytes);
    let entries = observed.observer.entries.lock().unwrap();
    assert!(entries.len() >= stop.observer_entries.len());
    let after_catch = &entries[stop.observer_entries.len()..];
    assert!(
        after_catch.iter().all(|entry| matches!(
            entry,
            LedgerSite::Checkpoint | LedgerSite::Charge(UsageOwner::Methods)
        )),
        "only result-record publication may touch the ledger after the local stop: {after_catch:?}"
    );
    assert_eq!(
        after_catch
            .iter()
            .filter(|entry| matches!(entry, LedgerSite::Charge(_)))
            .count(),
        1,
        "publication uses one existing result-item charge"
    );
}
