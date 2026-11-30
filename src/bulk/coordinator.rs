//! Bulk coordinator stream delivery, confirmed class-delivery phase state machine, and window draining.

use super::*;

// ---------------------------------------------------------------------------------------------
// Delivery: the coordinator's own half, and the two ways a class task is run
// ---------------------------------------------------------------------------------------------

/// One record the coordinator hands to the sink.
pub(super) enum Record<'a> {
    Header(&'a BulkHeaderEvent),
    Prepared(&'a ClassPreparedEvent),
    Method(&'a MethodResultEvent),
    ClassEnd(&'a ClassEndEvent),
    Diagnostic(&'a BulkDiagnosticEvent),
    Final(&'a BulkFinalEvent),
}

/// Confirmed sink-delivery phase of the currently active class ordinal on the coordinator stream.
///
/// Owned exclusively by [`Delivery`] so a class's terminal [`ClassEndEvent`] is strictly governed
/// by what the sink has already confirmed, never by unconfirmed worker-side counts:
/// 1. a non-`Refused` normal class end (`Completed`) requires a sink-confirmed `Prepared` and all
///    declared methods confirmed delivered;
/// 2. a mid-class stop after confirmed `Prepared` preserves that `Prepared` and reports the exact
///    confirmed method prefix (`Stopped { methods: delivered_methods, .. }`);
/// 3. a pre-prepare refusal/cancellation/panic never impersonates a post-prepare `Stopped` frame;
/// 4. once the sink stops or fails (`Delivery::closed`), zero follow-up events are delivered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ClassDeliveryPhase {
    /// No `ClassPreparedEvent` has been confirmed by the sink for this class ordinal.
    NotPrepared,
    /// `ClassPreparedEvent` was confirmed by the sink; tracks declared and confirmed methods.
    PreparedDelivered {
        expected_methods: u64,
        delivered_methods: u64,
    },
    /// The class ended before `ClassPreparedEvent` could be delivered (`ClassCompletion::Refused`).
    RefusedAtPrepare,
}

/// The delivery side of one operation: the sink, the entry budget and the registry.
///
/// Only the coordinator holds one, which is the whole reason a sink implementation needs no `Send`
/// and no `Sync`: every callback of a stream runs on the thread that called
/// [`crate::Engine::recover_all`].
pub(super) struct Delivery<'a> {
    pub(super) sink: &'a mut dyn RecoverySink,
    pub(super) budget: &'a mut Budget,
    /// The operation's one output account, handed to the sink with the header: the consumer's own
    /// bytes are charged to the same total every read and every method bills to.
    pub(super) account: DeliveryAccount,
    /// The consumer refused (`Stop`) or failed: nothing further may be handed to it, including the
    /// records that would have stated why. What it confirmed stands.
    pub(super) closed: bool,
    /// Confirmed sink-delivery phase of the active class ordinal (classes deliver in strict order).
    pub(super) active_class: Option<(u64, ClassDeliveryPhase)>,
    /// The operation's observation port, empty unless its caller attached a probe.
    pub(super) observation: Observation,
}

impl Delivery<'_> {
    pub(super) fn phase_for(&self, class_ordinal: u64) -> ClassDeliveryPhase {
        match self.active_class {
            Some((ordinal, phase)) if ordinal == class_ordinal => phase,
            _ => ClassDeliveryPhase::NotPrepared,
        }
    }

    pub(super) fn mark_refused_at_prepare(&mut self, class_ordinal: u64) {
        debug_assert!(
            matches!(
                self.phase_for(class_ordinal),
                ClassDeliveryPhase::NotPrepared | ClassDeliveryPhase::RefusedAtPrepare
            ),
            "class {class_ordinal} cannot be refused after Prepared was confirmed delivered"
        );
        self.active_class = Some((class_ordinal, ClassDeliveryPhase::RefusedAtPrepare));
    }

    fn note_prepared_delivered(&mut self, class_ordinal: u64, expected_methods: u64) {
        debug_assert!(
            matches!(
                self.phase_for(class_ordinal),
                ClassDeliveryPhase::NotPrepared
            ),
            "duplicate Prepared delivery for class {class_ordinal}"
        );
        self.active_class = Some((
            class_ordinal,
            ClassDeliveryPhase::PreparedDelivered {
                expected_methods,
                delivered_methods: 0,
            },
        ));
    }

    fn note_method_delivered(&mut self, class_ordinal: u64) {
        match &mut self.active_class {
            Some((
                ordinal,
                ClassDeliveryPhase::PreparedDelivered {
                    delivered_methods, ..
                },
            )) if *ordinal == class_ordinal => {
                *delivered_methods = delivered_methods.saturating_add(1);
            }
            other => {
                debug_assert!(
                    false,
                    "method delivered for class {class_ordinal} without confirmed Prepared (phase={other:?})"
                );
            }
        }
    }

    fn finish_class(&mut self, class_ordinal: u64) {
        if matches!(self.active_class, Some((ordinal, _)) if ordinal == class_ordinal) {
            self.active_class = None;
        }
    }

    /// Hands one record to the sink, or answers why it was not handed over.
    ///
    /// The charge comes first and it is the operation's own: a record the total cannot pay for is
    /// not published, and the `Final` event is no exception — a stream is not completed by a record
    /// the quota refused, and a charge refusal is a stop like any other.
    ///
    /// The sink's callback is called with the operation's output account, and the call happens
    /// without the ledger's lock: taking a permit is the sink's own decision inside the callback.
    pub(super) fn deliver(
        &mut self,
        record: Record<'_>,
    ) -> std::result::Result<SinkControl, Closing> {
        let started = self.observation.delivery_started();
        self.budget.set_owner(UsageOwner::Delivery);
        self.budget
            .charge(CountedBudgetDimension::ResultItems, 1)
            .map_err(Closing::Stopped)?;
        let in_sink = started.map(|_| std::time::Instant::now());
        let control = match record {
            Record::Header(event) => {
                let account = self.account.clone();
                self.sink.header(event, account)
            }
            Record::Prepared(event) => self.sink.class_prepared(event),
            Record::Method(event) => self.sink.method(event),
            Record::ClassEnd(event) => self.sink.class_end(event),
            Record::Diagnostic(event) => self.sink.diagnostic(event),
            Record::Final(event) => self.sink.final_event(event),
        }
        .map_err(Closing::Consumer)?;
        self.observation.delivered(started, in_sink);
        if control == SinkControl::Stop {
            self.closed = true;
        } else {
            match record {
                Record::Prepared(event) => {
                    self.note_prepared_delivered(event.class_ordinal, event.declared_methods);
                }
                Record::Method(event) => {
                    self.note_method_delivered(event.class_ordinal);
                }
                Record::ClassEnd(event) => {
                    self.finish_class(event.class_ordinal);
                }
                Record::Header(_) | Record::Diagnostic(_) | Record::Final(_) => {}
            }
        }
        Ok(control)
    }
}

/// Publishes one record, recording the stop when the consumer (or the operation) stopped the stream.
///
/// The answer is whether the operation may go on: a `Stop`, a refusal or a sink failure all end it.
pub(super) fn publish(
    operation: &Operation<'_>,
    delivery: &mut Delivery<'_>,
    record: Record<'_>,
    delivered_method: Option<&MethodResultEvent>,
) -> bool {
    if delivery.closed {
        return false;
    }
    match delivery.deliver(record) {
        Ok(SinkControl::Continue) => {
            if delivered_method.is_some() {
                operation.registry.note_delivered();
            }
            true
        }
        Ok(SinkControl::Stop) => {
            operation.ledger.cancel(BulkStopKind::Sink);
            operation.registry.close(Ending::Stopped);
            false
        }
        Err(closing) => {
            // A consumer that failed is not asked again, whatever the rest of the stream would have
            // said: the failure itself is the operation's end.
            delivery.closed = true;
            operation.registry.close(closing_ending(&closing));
            false
        }
    }
}

/// The ending one closing leaves on the operation.
pub(super) fn closing_ending(closing: &Closing) -> Ending {
    match closing {
        Closing::Consumer(_) => Ending::Infrastructure {
            code: closing.code(),
            message: closing.error().to_string(),
        },
        Closing::Stopped(_) => Ending::Stopped,
    }
}

/// The serial path's consumer: every record goes straight to the sink, where it was produced.
pub(super) struct DirectConsumer<'a, 'o, 'd> {
    pub(super) operation: &'a Operation<'o>,
    pub(super) delivery: &'a mut Delivery<'d>,
}

impl ResultConsumer for DirectConsumer<'_, '_, '_> {
    fn prepared(&mut self, event: ClassPreparedEvent) -> std::result::Result<bool, Closing> {
        Ok(publish(
            self.operation,
            self.delivery,
            Record::Prepared(&event),
            None,
        ))
    }

    fn method(&mut self, event: MethodResultEvent) -> std::result::Result<bool, Closing> {
        self.operation.registry.note_direct_result(event.weight);
        Ok(publish(
            self.operation,
            self.delivery,
            Record::Method(&event),
            Some(&event),
        ))
    }
}

/// One worker's handover into its own class's slot.
pub(super) struct SlotConsumer<'a> {
    pub(super) registry: &'a Registry,
    pub(super) index: u64,
}

impl ResultConsumer for SlotConsumer<'_> {
    fn prepared(&mut self, event: ClassPreparedEvent) -> std::result::Result<bool, Closing> {
        self.registry.place_control(self.index, event)
    }

    fn method(&mut self, event: MethodResultEvent) -> std::result::Result<bool, Closing> {
        self.registry.place_method(self.index, event)
    }
}

/// What the coordinator found at the front of the window.
pub(super) enum Front {
    /// One control record to deliver.
    Control(Box<ClassPreparedEvent>),
    /// One method record to deliver.
    Method(Box<MethodResultEvent>),
    /// The front class task ended, and its `ClassEnd` is what the coordinator publishes next.
    Ended(Box<EndedClass>),
    /// The window is empty.
    Empty,
    /// The operation was already closing.
    Closed,
}

// ---------------------------------------------------------------------------------------------
// The coordinator
// ---------------------------------------------------------------------------------------------

/// How the classes of one operation are executed.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Dispatch {
    /// The coordinator runs each class task itself, on the calling thread.
    Serial,
    /// A worker takes each class task; the coordinator dispatches and delivers.
    Workers,
}

/// The end of one class's part of the stream, as the coordinator reads it back from the window.
pub(super) struct EndedClass {
    /// The ordinal the class delivers under.
    pub(super) ordinal: u64,
    pub(super) ending: ClassEnding,
    pub(super) class: ScopeClass,
}

/// What one operation's traversal and stream reached.
pub(super) struct Stream {
    /// Discovery reached the end of the scope and every container it holds was walked.
    pub(super) traversal_complete: bool,
}

/// Takes the next record of the earliest active class, waiting — bounded — for one to exist.
///
/// The wait observes both the operation's close signal and the caller's own cancellation token, and
/// it never holds the ledger's lock: a caller that cancels mid-operation is noticed by the token
/// this function reads directly, and the ledger records the stop at the next checkpoint that takes
/// its lock.
pub(super) fn take_front(registry: &Registry, budget: &Budget) -> Front {
    registry.observation.window_call(WindowSite::TakeFront);
    let mut state = registry.lock();
    loop {
        if state.ending.is_some() {
            return Front::Closed;
        }
        // The front slot's control record is delivered before its method records, and taking one
        // never removes the others: a worker that produced its result while the coordinator had not
        // yet taken the class's `ClassPrepared` record has both pending, and the method records must
        // survive that delivery. The method records of one class leave in production order.
        let taken = state
            .slots
            .front_mut()
            .and_then(|slot| slot.preparation.hand_off())
            .map(|control| Front::Control(Box::new(control)))
            .or_else(|| take_pending_method(&mut state).map(Front::Method));
        if let Some(front) = taken {
            registry.changed.notify_all();
            return front;
        }
        let ended = state.slots.front_mut().and_then(|slot| {
            slot.ending
                .take()
                .map(|ending| (ending, slot.class.clone()))
        });
        if let Some((ending, class)) = ended {
            let ordinal = state.front;
            retire_front(&mut state);
            registry.changed.notify_all();
            return Front::Ended(Box::new(EndedClass {
                ordinal,
                ending,
                class,
            }));
        }
        if budget.cancellation_token().is_cancelled() {
            return Front::Closed;
        }
        if state.traversal_done && state.slots.is_empty() {
            return Front::Empty;
        }
        state = registry.wait_signal(state, WindowSite::TakeFront, WAIT_SLICE);
    }
}

/// The stop one operation reports: the first stop the ledger observed, or the operation's own
/// infrastructure ending when the failure never reached a charge.
///
/// A worker that could not be created or did not return stops the operation through its own close
/// signal rather than through the ledger's token — the charges of the classes still winding down stay
/// admitted, so the records the library owes for them are still published — and this is where that
/// ending becomes the report's `stop` record, exactly as a ledger stop would be.
pub(super) fn stop_record(operation: &Operation<'_>, ending: Option<&Ending>) -> Option<BulkStop> {
    operation.ledger.stop_reason().or(match ending {
        Some(Ending::Infrastructure { .. }) => Some(BulkStop {
            owner: None,
            kind: BulkStopKind::Infrastructure,
            dimension: None,
        }),
        _ => None,
    })
}

/// The code a class's `Stopped` completion states: what the class task's own site saw, or what the
/// operation's own ending and the ledger recorded for it.
pub(super) fn stop_code(operation: &Operation<'_>, closing: Option<&Closing>) -> String {
    if let Some(closing) = closing {
        return closing.code();
    }
    // The operation's own ending is what a class that never reached a closing of its own states.
    if let Some(Ending::Infrastructure { code, .. }) = operation.registry.ending().as_ref() {
        return code.clone();
    }
    match operation.ledger.stop_reason().map(|stop| stop.kind) {
        Some(BulkStopKind::Budget) => "bulk_budget_exhausted".to_owned(),
        Some(BulkStopKind::Cancelled) => "bulk_operation_cancelled".to_owned(),
        Some(BulkStopKind::Sink) => "bulk_sink_stopped".to_owned(),
        Some(BulkStopKind::Infrastructure) => "bulk_infrastructure_failed".to_owned(),
        None => "bulk_operation_stopping".to_owned(),
    }
}

/// The physical position of one class candidate, for a diagnostic that has no definition to point
/// at: the read that would have established one is exactly what failed.
pub(super) fn class_provenance(class: &ScopeClass) -> Option<Provenance> {
    let entry = class.entry.as_ref()?;
    Some(crate::facade::entry_provenance(entry, 0))
}

/// Publishes the end of one class: the located diagnostic of a refusal, and the class's `ClassEnd`.
///
/// The class's own execution plane is the strongest state its delivered method records reached —
/// `Complete` for a class whose methods all completed, whatever another class of the same operation
/// did — restated under the operation's usage.
pub(super) fn publish_class_end(
    operation: &Operation<'_>,
    delivery: &mut Delivery<'_>,
    class_ordinal: u64,
    class: &ScopeClass,
    ending: ClassEnding,
) -> bool {
    if delivery.closed {
        return false;
    }
    let location = class.location.clone();
    let phase = delivery.phase_for(class_ordinal);
    let mut executions: Vec<ExecutionReport> = Vec::new();
    let completion = match ending {
        ClassEnding::Prepared { methods, execution } => {
            executions.extend(execution);
            match phase {
                ClassDeliveryPhase::PreparedDelivered {
                    expected_methods,
                    delivered_methods,
                } if delivered_methods == methods && delivered_methods <= expected_methods => {
                    ClassCompletion::Completed {
                        methods: delivered_methods,
                    }
                }
                ClassDeliveryPhase::PreparedDelivered {
                    delivered_methods, ..
                } => ClassCompletion::Stopped {
                    methods: delivered_methods,
                    code: stop_code(operation, None),
                },
                ClassDeliveryPhase::NotPrepared | ClassDeliveryPhase::RefusedAtPrepare => {
                    delivery.mark_refused_at_prepare(class_ordinal);
                    operation.registry.note_refused();
                    ClassCompletion::Refused {
                        code: stop_code(operation, None),
                    }
                }
            }
        }
        ClassEnding::Refused(refusal) => {
            delivery.mark_refused_at_prepare(class_ordinal);
            operation.registry.note_refused();
            let diagnostic = Diagnostic {
                code: refusal.code.clone(),
                severity: DiagnosticSeverity::Error,
                message: refusal.message,
                provenance: class_provenance(class),
            };
            let event = BulkDiagnosticEvent {
                class_ordinal: Some(class_ordinal),
                diagnostic,
            };
            if !publish(operation, delivery, Record::Diagnostic(&event), None) {
                return false;
            }
            executions.push(refusal.execution);
            ClassCompletion::Refused { code: refusal.code }
        }
        ClassEnding::Closed { closing, execution } => {
            executions.extend(execution);
            let code = stop_code(operation, closing.as_ref());
            match phase {
                ClassDeliveryPhase::PreparedDelivered {
                    delivered_methods, ..
                } => ClassCompletion::Stopped {
                    methods: delivered_methods,
                    code,
                },
                ClassDeliveryPhase::NotPrepared | ClassDeliveryPhase::RefusedAtPrepare => {
                    delivery.mark_refused_at_prepare(class_ordinal);
                    operation.registry.note_refused();
                    let message = closing
                        .as_ref()
                        .map(|item| item.error().to_string())
                        .unwrap_or_else(|| {
                            format!(
                                "class ordinal {class_ordinal} stopped before its Prepared record \
                                 was delivered"
                            )
                        });
                    let event = BulkDiagnosticEvent {
                        class_ordinal: Some(class_ordinal),
                        diagnostic: Diagnostic {
                            code: code.clone(),
                            severity: DiagnosticSeverity::Error,
                            message,
                            provenance: class_provenance(class),
                        },
                    };
                    if !publish(operation, delivery, Record::Diagnostic(&event), None) {
                        return false;
                    }
                    ClassCompletion::Refused { code }
                }
            }
        }
    };
    let mut class_execution: Option<ExecutionReport> = None;
    for incoming in executions {
        match &mut class_execution {
            Some(current) => crate::facade::merge_execution(current, incoming),
            None => class_execution = Some(incoming),
        }
    }
    let execution = class_execution.unwrap_or(ExecutionReport::Complete {
        usage: delivery.budget.usage(),
    });
    let event = ClassEndEvent {
        class_ordinal,
        location,
        completion,
        execution: jarde_reader::accounting::with_usage(execution, delivery.budget.usage()),
    };
    publish(operation, delivery, Record::ClassEnd(&event), None)
}

/// Publishes any diagnostic the traversal recorded since it was last read.
pub(super) fn publish_traversal_diagnostics(
    operation: &Operation<'_>,
    delivery: &mut Delivery<'_>,
    cursor: &jarde_reader::scope_cursor::ScopeCursor,
    published: &mut usize,
) -> bool {
    let diagnostics = cursor.diagnostics();
    while *published < diagnostics.len() {
        let event = BulkDiagnosticEvent {
            class_ordinal: None,
            diagnostic: diagnostics[*published].clone(),
        };
        *published = published.saturating_add(1);
        if !publish(operation, delivery, Record::Diagnostic(&event), None) {
            return false;
        }
    }
    true
}

/// Runs the traversal and the stream: the one loop both configurations share.
///
/// The classes are pulled from the scope's own incremental cursor, one at a time, and delivered in
/// the order the cursor yields them. In the serial configuration the coordinator runs each class
/// task where it stands; in the worker configuration it dispatches the task into the window and
/// delivers from the earliest active class until that class ends, then extends the window again. No
/// step of either configuration collects a package-wide class list, a class header batch or a method
/// batch: the only state that grows is the window itself, which is bounded by
/// [`BulkLimits::workers_effective`].
pub(super) fn coordinate(
    operation: &Operation<'_>,
    cursor: &mut jarde_reader::scope_cursor::ScopeCursor,
    delivery: &mut Delivery<'_>,
    dispatch: Dispatch,
) -> Stream {
    let window = operation.limits.workers_effective as u64;
    let mut diagnostics_published = 0_usize;
    let mut traversal_done = false;

    loop {
        // The checkpoint before anything is dispatched: a cancellation, a stop the ledger recorded
        // or a consumer that refused ends the operation here, and closing the registry is what wakes
        // every worker waiting for work or for a slot.
        if let Some(ending) = stop_ending(operation, delivery) {
            operation.registry.close(ending);
            break;
        }
        match dispatch {
            Dispatch::Serial => {
                // The coordinator is the class task: it pulls one class, runs it where it stands —
                // every record reaching the sink as it is produced — and goes on to the next.
                let mut discovery =
                    operation.budget_for(operation.discovery_limits.clone(), UsageOwner::Discovery);
                let class = match next_class(
                    operation,
                    cursor,
                    &mut discovery,
                    delivery,
                    &mut diagnostics_published,
                ) {
                    Next::Class(class) => *class,
                    Next::Done => {
                        traversal_done = true;
                        operation.registry.note_traversal_done();
                        break;
                    }
                    Next::Stopped => break,
                };
                let ordinal = operation.registry.next_ordinal();
                let mut consumer = DirectConsumer {
                    operation,
                    delivery,
                };
                let started = operation.observation.class_task_started();
                let ending =
                    run_class_task(operation, &class, ordinal, &mut discovery, &mut consumer);
                operation.observation.class_task_ended(started);
                if !publish_class_end(operation, delivery, ordinal, &class, ending) {
                    break;
                }
            }
            Dispatch::Workers => {
                // Extend the window while it has room, then deliver from the earliest active class.
                // Filling never blocks on a worker: a full window is consumed before more is
                // discovered, which is what keeps the traversal's memory bounded.
                let mut stop = false;
                while !stop {
                    let open = operation.registry.lock().slots.len() as u64;
                    if open >= window {
                        break;
                    }
                    let mut discovery = operation
                        .budget_for(operation.discovery_limits.clone(), UsageOwner::Discovery);
                    match next_class(
                        operation,
                        cursor,
                        &mut discovery,
                        delivery,
                        &mut diagnostics_published,
                    ) {
                        Next::Class(class) => {
                            // The walk's own container travels with the candidate it just yielded.
                            // The walk is inside this container now and will have left it by the
                            // time the task reads the class; the handle is what keeps the product
                            // that read needs alive until then.
                            let container = cursor.container_facts();
                            operation.registry.dispatch_class(*class, container);
                        }
                        Next::Done => {
                            traversal_done = true;
                            operation.registry.note_traversal_done();
                            stop = true;
                        }
                        Next::Stopped => stop = true,
                    }
                }
                if let Some(ending) = stop_ending(operation, delivery) {
                    operation.registry.close(ending);
                    break;
                }
                match take_front(operation.registry, delivery.budget) {
                    Front::Closed => break,
                    // A window with no active class and an unfinished traversal cannot happen: the
                    // fill above either dispatched a class or found the end of the scope. It is
                    // re-checked rather than assumed.
                    Front::Empty => {
                        if traversal_done {
                            break;
                        }
                        continue;
                    }
                    Front::Control(control) => {
                        if !publish(operation, delivery, Record::Prepared(&control), None) {
                            break;
                        }
                    }
                    Front::Method(method) => {
                        if !publish(operation, delivery, Record::Method(&method), Some(&method)) {
                            break;
                        }
                    }
                    Front::Ended(ended) => {
                        let EndedClass {
                            ordinal,
                            ending,
                            class,
                        } = *ended;
                        if !publish_class_end(operation, delivery, ordinal, &class, ending) {
                            break;
                        }
                    }
                }
            }
        }
    }

    let traversal_complete =
        traversal_done && cursor.coverage_state() == CoverageState::CompleteWithinSchema;
    // A class whose task already ended states where it stopped, even though the stream is closing:
    // that record is what makes "this class did not finish" readable rather than silent. A consumer
    // that stopped or failed is not asked again.
    let _ = drain_ended_classes(operation, delivery, true);
    // The traversal's own diagnostics are published as long as the consumer still takes records:
    // they are what makes a short denominator readable. A consumer that refused is not asked again.
    if !delivery.closed {
        let _ =
            publish_traversal_diagnostics(operation, delivery, cursor, &mut diagnostics_published);
    }
    Stream { traversal_complete }
}

/// Drains ended classes in delivery order, preserving seated methods on infrastructure failure.
///
/// A worker failure stops production, but does not itself revoke the consumer's delivery budget.
/// Already seated methods therefore follow their Prepared record before ClassEnd, using the same
/// quota and sink confirmation as ordinary delivery. Cancellation, exhausted quota and consumer
/// refusal still stop publication; produced work is never counted as delivered without confirmation.
/// Other operation endings retain the executed-but-undelivered treatment of pending methods.
///
/// The wait for a class that is still winding down is bounded per class: a task whose next checkpoint
/// is one slot check returns at once, and one that is in the middle of a method states nothing here
/// rather than holding the call open.
pub(super) fn drain_ended_classes(
    operation: &Operation<'_>,
    delivery: &mut Delivery<'_>,
    wait_for_task: bool,
) -> bool {
    loop {
        if delivery.closed {
            return false;
        }
        let deadline = std::time::Instant::now() + DRAIN_PER_CLASS;
        let taken = loop {
            let mut state = operation.registry.lock();
            let ordinal = state.front;
            let drain_methods = matches!(state.ending, Some(Ending::Infrastructure { .. }));
            match state.slots.front_mut() {
                None => break Front::Empty,
                Some(slot) => {
                    if slot.ending.is_some() {
                        if let Some(control) = slot.preparation.hand_off() {
                            break Front::Control(Box::new(control));
                        }
                        if drain_methods && let Some(method) = take_pending_method(&mut state) {
                            operation.registry.changed.notify_all();
                            break Front::Method(method);
                        }
                        if let Some(slot) = state.slots.front_mut()
                            && let Some(ending) = slot.ending.take()
                        {
                            let ending = match ending {
                                ClassEnding::Prepared { execution, .. }
                                    if !slot.methods.is_empty() =>
                                {
                                    ClassEnding::Closed {
                                        closing: None,
                                        execution,
                                    }
                                }
                                ending => ending,
                            };
                            let class = slot.class.clone();
                            retire_front(&mut state);
                            operation.registry.changed.notify_all();
                            break Front::Ended(Box::new(EndedClass {
                                ordinal,
                                class,
                                ending,
                            }));
                        }
                    }
                }
            }
            if !wait_for_task {
                break Front::Empty;
            }
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                break Front::Empty;
            };
            let guard = operation.registry.wait_signal(
                state,
                WindowSite::TakeFront,
                remaining.min(WAIT_SLICE),
            );
            drop(guard);
        };
        match taken {
            Front::Control(control) => {
                if !publish(operation, delivery, Record::Prepared(&control), None) {
                    return false;
                }
            }
            Front::Method(method) => {
                if !publish(operation, delivery, Record::Method(&method), Some(&method)) {
                    return false;
                }
            }
            Front::Ended(ended) => {
                if !publish_class_end(
                    operation,
                    delivery,
                    ended.ordinal,
                    &ended.class,
                    ended.ending,
                ) {
                    return false;
                }
            }
            Front::Empty | Front::Closed => return true,
        }
    }
}

/// Why the operation cannot go on, when it cannot: a stop the ledger recorded, or a stop the caller
/// asked for.
///
/// The caller's cancellation is read directly from the entry budget's own token as well as through
/// the ledger, so a caller that cancels between two charges is obeyed at the next checkpoint rather
/// than at the next charge.
pub(super) fn stop_ending(operation: &Operation<'_>, delivery: &Delivery<'_>) -> Option<Ending> {
    if delivery.closed {
        return Some(Ending::Stopped);
    }
    // A worker that did not return, or a sink callback that failed, closes the registry before the
    // coordinator reaches its next checkpoint; that ending is the operation's own.
    if let Some(ending) = operation.registry.ending() {
        return Some(ending);
    }
    if operation.stopped() {
        return Some(Ending::Stopped);
    }
    if delivery.budget.cancellation_token().is_cancelled() {
        operation.ledger.cancel(BulkStopKind::Cancelled);
        return Some(Ending::Stopped);
    }
    None
}

/// What one step of the traversal yielded.
pub(super) enum Next {
    /// One class candidate, which the traversal has seen and counted.
    Class(Box<ScopeClass>),
    /// The traversal reached the end of the scope.
    Done,
    /// The traversal could not go on: the operation is ending.
    Stopped,
}

/// Pulls the next class candidate from the traversal, publishing whatever the cursor recorded while
/// it looked.
pub(super) fn next_class(
    operation: &Operation<'_>,
    cursor: &mut jarde_reader::scope_cursor::ScopeCursor,
    discovery: &mut Budget,
    delivery: &mut Delivery<'_>,
    published: &mut usize,
) -> Next {
    let step = cursor.next_class(discovery);
    let _ = publish_traversal_diagnostics(operation, delivery, cursor, published);
    if delivery.closed {
        return Next::Stopped;
    }
    match step {
        Ok(Some(class)) => {
            operation.registry.note_seen();
            Next::Class(Box::new(class))
        }
        Ok(None) => Next::Done,
        Err(error) => {
            // A stop, a cancellation or a root this scope cannot read: the traversal ends here, and
            // the operation's own stop record says why. A root that failed is infrastructure — the
            // scope has no readable prefix at all — while a budget or a cancellation is the stop the
            // ledger already holds.
            if !operation.stopped() {
                operation.registry.close(match &error {
                    Error::Cancelled { .. } | Error::BudgetExceeded { .. } => Ending::Stopped,
                    _ => {
                        operation.ledger.cancel(BulkStopKind::Infrastructure);
                        Ending::Infrastructure {
                            code: crate::facade::error_code(&error),
                            message: error.to_string(),
                        }
                    }
                });
            }
            Next::Stopped
        }
    }
}
