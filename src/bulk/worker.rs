//! Bulk class-task worker execution, method recovery, weight accounting, and panic guards.

use super::*;

// ---------------------------------------------------------------------------------------------
// One class task: prepare once, execute every method, hand each record over as it exists
// ---------------------------------------------------------------------------------------------

/// Runs one class candidate.
///
/// Both configurations run exactly this function: the serial path calls it on the calling thread
/// with a consumer that delivers straight to the sink, and a worker calls it with a consumer that
/// hands each record to the class's own slot and waits for the coordinator to take it. Everything
/// the class task decides — one verified read, one preparation, one analysis and presentation per
/// method, the per-method weight and every count — is therefore the same in both.
pub(super) fn run_class_task(
    operation: &Operation<'_>,
    class: &ScopeClass,
    class_ordinal: u64,
    budget: &mut Budget,
    out: &mut dyn ResultConsumer,
) -> ClassEnding {
    // Count the whole class task, including preparation wait and every early return or unwind.
    let _entered = operation.registry.enter();
    if operation.faults.panics_at(class_ordinal) {
        // A test-only fault: the class task panics where a real one would if something inside it
        // did, so the lifecycle around a panicking worker is exercised rather than described.
        panic!("bulk test fault: the class task for ordinal {class_ordinal} panics");
    }
    operation.faults.arrive_at_gate();
    operation.faults.delay_before_prepare();
    let mut methods = 0_u64;
    let mut class_execution: Option<ExecutionReport> = None;
    let read = match read_class(operation, class, budget) {
        Ok(read) => read,
        Err(error) => return class_failure(error, budget),
    };
    let prepared = match PreparedClass::prepare(&read, budget) {
        Ok(prepared) => prepared,
        Err(error) => return class_failure(error, budget),
    };
    let declared = prepared.method_count();
    let definition = definition_of(&read);
    // The class is prepared: it is counted here, before its control record is handed over, because
    // the count states the work that ran rather than the records that reached the sink.
    operation.registry.note_prepared(declared);
    let control = ClassPreparedEvent {
        class_ordinal,
        location: prepared.location().clone(),
        class_bytes: prepared.class_bytes().clone(),
        container: read.container.clone(),
        depth: read.depth,
        declared_methods: declared,
        member_table_stop: prepared.member_table_stop().cloned(),
    };
    match out.prepared(control) {
        Ok(true) => {}
        Ok(false) => return stopped_class(None, class_execution),
        Err(closing) => return stopped_class(Some(closing), class_execution),
    }
    // One port for this class task. Each method borrows it for its own presentation and keeps
    // its own budget; another class task opens its own port and this one is never locked.
    let mut fact_port = match crate::fact_port::FactPortImpl::open(
        operation.content,
        operation.environment,
        None,
        Some(crate::fact_port::FactPortClass::Prepared {
            class: &prepared,
            definition: &definition,
        }),
    ) {
        Ok(port) => port,
        Err(error) => {
            return stopped_class(Some(Closing::Stopped(error)), class_execution);
        }
    };
    for slot in prepared.method_slots() {
        let ordinal = slot.ordinal;
        let mut method_budget =
            operation.budget_for(operation.limits.method.clone(), UsageOwner::Methods);
        let run = match execute_method(
            operation,
            &prepared,
            &definition,
            ordinal,
            &mut method_budget,
            &mut fact_port,
        ) {
            Ok(run) => run,
            Err(closing) => return stopped_class(Some(closing), class_execution),
        };
        let event = MethodResultEvent {
            class_ordinal,
            member_ordinal: u64::from(ordinal.0),
            method: method_identity(&definition, slot),
            delivery: run.delivery,
            weight: run.weight,
        };
        merge_class_execution(&mut class_execution, &event);
        operation.registry.note_method(&event);
        methods = methods.saturating_add(1);
        match out.method(event) {
            Ok(true) => {
                if operation
                    .faults
                    .panics_after_method(class_ordinal, u64::from(ordinal.0))
                {
                    panic!(
                        "bulk test fault: class ordinal {class_ordinal} panics after producing member ordinal {}",
                        ordinal.0
                    );
                }
            }
            Ok(false) => return stopped_class(None, class_execution),
            Err(closing) => return stopped_class(Some(closing), class_execution),
        }
    }
    ClassEnding::Prepared {
        methods,
        execution: class_execution,
    }
}

/// One class task that stopped before it finished: the records it already handed over stand, and
/// the members after them are unknown.
pub(super) fn stopped_class(
    closing: Option<Closing>,
    execution: Option<ExecutionReport>,
) -> ClassEnding {
    ClassEnding::Closed { closing, execution }
}

/// A failure before a prepared handoff is installed: the class is Refused because there is no
/// Prepared event the stream can deliver. Its execution report retains any operation stop that
/// caused the read or preparation to fail; Refused does not reclassify that stop as input damage.
pub(super) fn class_failure(error: Error, budget: &Budget) -> ClassEnding {
    ClassEnding::Refused(ClassRefusal {
        code: crate::facade::error_code(&error),
        message: error.to_string(),
        execution: crate::facade::stop_execution(&error, budget),
    })
}

/// The one trusted read of one class candidate: the entry's verified bytes, or the snapshot's own
/// root when the candidate is a standalone CLASS.
///
/// # The preparation ceiling is enforced *while* the bytes are read
///
/// The read runs under a budget of its own whose `entry_bytes` and `class_bytes` limits are this
/// operation's [`BulkRecoveryRequest::max_class_bytes`] (when that is the tighter of the two), and it
/// bills to the same ledger as every other read of the operation. That is what makes the ceiling a
/// ceiling on **materialization** rather than on preparation alone: the entry's own trusted length —
/// the uncompressed size of the container's directory record, verified against the entry's local
/// header — is checked before the bytes are copied out, and a deflated entry is charged chunk by chunk
/// as it inflates. A class over the ceiling is therefore refused **before** it is read into memory,
/// and an entry that inflates past the length its record states cannot grow past the ceiling either.
///
/// The refusal is a *class-level* one: it is answered as [`BulkRecoveryRequest::max_class_bytes`]'
/// own refusal, the operation continues with the classes beside it, and the ceiling's dimension
/// (`entry_bytes`/`class_bytes`) is the one the caller declared in the entry budget.
pub(super) fn read_class(
    operation: &Operation<'_>,
    class: &ScopeClass,
    budget: &mut Budget,
) -> Result<PreparedClassRead> {
    budget.set_owner(UsageOwner::Discovery);
    let mut limits = budget.limits().clone();
    limits.entry_bytes = limits.entry_bytes.min(operation.limits.max_class_bytes);
    limits.class_bytes = limits.class_bytes.min(operation.limits.max_class_bytes);
    let mut read = operation.budget_for(limits, UsageOwner::Discovery);
    let read = match &class.entry {
        Some(entry) => operation.snapshot.prepared_class(entry, &mut read),
        None => operation.snapshot.prepared_root_class(&mut read),
    };
    match read {
        Ok(read) => Ok(read),
        Err(error) => Err(ceiling_refusal(operation, &error).unwrap_or(error)),
    }
}

/// The operation's own preparation-ceiling refusal, when a read failed because of it.
///
/// A read that needs more than the ceiling is answered with
/// [`BulkRecoveryRequest::max_class_bytes`]' own error rather than the budget error of the local
/// limit that carried it: the caller declared a ceiling on one class, and "this class is larger than
/// the ceiling" is the fact a consumer of that record can act on. `None` leaves the read's own error
/// as it is — a damaged entry, a missing directory and an exhausted *quota* all keep their own codes.
pub(super) fn ceiling_refusal(operation: &Operation<'_>, error: &Error) -> Option<Error> {
    let ceiling = operation.limits.max_class_bytes;
    match error {
        Error::BudgetExceeded {
            dimension: BudgetDimension::EntryBytes | BudgetDimension::ClassBytes,
            limit,
            requested,
            ..
        } if *limit == ceiling && *requested > ceiling => Some(Error::invalid_input(
            "bulk_class_too_large",
            format!(
                "the class entry needs {requested} byte(s) and this operation prepares at most \
                 {ceiling}: the class is refused before it is read into memory, and the methods it \
                 declares stay unknown rather than being counted or silently truncated"
            ),
        )),
        _ => None,
    }
}

/// The physical definition one prepared read is: its location, the trusted identity of its bytes and
/// the syntactic variant its own raw path derives — the same derivation every other read of the same
/// entry states, so the identity a method request names is the one a lookup would decide.
pub(super) fn definition_of(read: &PreparedClassRead) -> PhysicalDefinitionId {
    let variant = match read.location.entry() {
        Some(entry) => physical_variant_for_path(&entry.raw_name.0),
        None => PhysicalVariant::Base,
    };
    PhysicalDefinitionId {
        location: read.location.clone(),
        class_bytes: read.class_bytes.clone(),
        variant,
    }
}

/// One member record's physical identity: its owner definition plus the raw name and descriptor the
/// preparation read.
pub(super) fn method_identity(
    definition: &PhysicalDefinitionId,
    slot: &jarde_reader::prepared::MethodSlot,
) -> PhysicalMethodId {
    PhysicalMethodId {
        owner: definition.clone(),
        name: JvmBytes(slot.name.raw().0.clone()),
        descriptor: JvmBytes(slot.descriptor.raw().0.clone()),
    }
}

/// One method's record and the weight it asks the window for.
pub(super) struct MethodRun {
    pub(super) delivery: MethodDelivery,
    /// The retained weight of the record: zero for every record that retains no artifact, because a
    /// record the window could not hold may not be replaced by a smaller one that lies.
    pub(super) weight: u64,
}

/// Executes one method of a prepared class and turns its run into a record.
///
/// The analysis is [`jarde_jvm::analyze_prepared_method_ir`] — the prepared half of the same
/// pipeline the single-method entry runs — and the presentation is
/// [`crate::facade::recovery_presented`], the same one [`crate::Engine::recover_method`] uses, so a
/// method recovered here and the same method recovered there cannot drift.
pub(super) fn execute_method(
    operation: &Operation<'_>,
    prepared: &PreparedClass<'_>,
    definition: &PhysicalDefinitionId,
    ordinal: MethodOrdinal,
    budget: &mut Budget,
    port: &mut crate::fact_port::FactPortImpl<'_>,
) -> std::result::Result<MethodRun, Closing> {
    budget.set_owner(UsageOwner::Methods);
    let Some(slot) = prepared.slot(ordinal) else {
        let error = Error::invalid_input(
            "classfile_method_not_found",
            format!(
                "this class declares no method record at ordinal {}",
                ordinal.0
            ),
        );
        return local_or_closing(operation, error, budget, definition);
    };
    let request = MethodAnalysisRequest {
        environment: operation.environment.clone(),
        method: method_identity(definition, slot),
        stages: operation.stages.to_vec(),
    };
    let analyzed = match jarde_jvm::analyze_prepared_method_ir(
        operation.content,
        prepared,
        &request,
        budget,
    ) {
        Ok(analyzed) => analyzed,
        Err(error) => return local_or_closing(operation, error, budget, definition),
    };
    if let MethodBodyState::DeclaredWithoutBody { .. } = analyzed.report().body {
        // A declaration that states it has no body is an answer, not a failure: no phase ran, so
        // there is no artifact to weigh and none to deliver.
        return Ok(MethodRun {
            delivery: MethodDelivery::NoBody {
                analysis: Box::new(analyzed.report().clone()),
            },
            weight: 0,
        });
    }
    match crate::facade::recovery_presented(
        crate::facade::MethodRecoveryInput {
            content: operation.content,
            source_target: operation.source_target,
            request: &request,
            evidence: operation.evidence,
        },
        analyzed,
        Some(prepared),
        budget,
        Some(port),
    ) {
        Ok(recovered) => {
            let weight = result_weight(&recovered);
            if weight > operation.limits.max_result_weight {
                // The result does not fit the fixed per-result ceiling. It is discarded rather than
                // truncated: the record states the weight, the ceiling and the codes, and never a
                // text that claims to be the artifact.
                let execution = ExecutionReport::Failed {
                    reason: TerminationReason::Error {
                        code: "bulk_result_weight_exceeds_limit".to_owned(),
                    },
                    usage: budget.usage(),
                };
                let diagnostic_codes = recovered
                    .recovery()
                    .diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.code.clone())
                    .collect();
                return Ok(MethodRun {
                    delivery: MethodDelivery::Oversized {
                        weight,
                        limit: operation.limits.max_result_weight,
                        execution,
                        diagnostic_codes,
                    },
                    weight: 0,
                });
            }
            Ok(MethodRun {
                delivery: MethodDelivery::Recovered(Box::new(recovered)),
                weight,
            })
        }
        Err(error) => local_or_closing(operation, error, budget, definition),
    }
}

/// A method-level failure: that method's own refusal when the operation is fine, and the operation's
/// end when it is not.
///
/// The distinction is the ledger's own: a *local* limit refusal records nothing (it stops the work
/// it refused), while a refusal of the operation's total, a cancellation or an expired deadline is
/// recorded and cancels the operation's token.
pub(super) fn local_or_closing(
    operation: &Operation<'_>,
    error: Error,
    budget: &Budget,
    definition: &PhysicalDefinitionId,
) -> std::result::Result<MethodRun, Closing> {
    if operation.stopped() {
        return Err(Closing::Stopped(error));
    }
    let execution = crate::facade::stop_execution(&error, budget);
    let diagnostic = crate::facade::stop_diagnostic(
        &error,
        Some(crate::facade::definition_provenance(definition)),
    );
    Ok(MethodRun {
        delivery: MethodDelivery::Refused {
            execution,
            diagnostics: vec![diagnostic],
        },
        weight: 0,
    })
}

/// The retained weight of one method result, in bytes: what the result **owns**.
///
/// # The model (design decision 5)
///
/// ```text
/// weight(result) =
///     size_of::<RecoveredMethod>()                             the held value's own frame
///   + text.capacity()                                          the artifact's text buffer
///   + source_map.segments().len() * size_of::<Segment>()        the segment table
///   + the recovery report:
///       method.capacity() + Σ aliased_names[i].allocation_capacity()       the strings it owns
///     + Σ diagnostics[i].{code,message}.capacity()              the diagnostics it owns
///     + capacities of rules/regions/lambdas/concats/accessors/bridges/news/fields/enum_switches/
///       fallbacks, each * size_of::<Element>()                  one allocation per table
///     + the strings of every LambdaRecord (and of its captures)
///   + the analysis report: the same two rules over
///       environment_problems (with their messages), requested_stages, stages, reads, diagnostics,
///       the member identity (its owner digest, its raw name and descriptor) and its origin set
///   + the callee read: its class name, its members' identities, its refusal table and — when the
///       request selected `ReadDetails` — the decoded body of every member it kept, the header-read
///       proofs it recorded and every refusal's own message
///   + the facts: the declaration's own name and descriptor (by length: the surface hands them over
///       as `&str`), and the debug-local table's own buffer
/// ```
///
/// Every owned buffer is counted by its **capacity**, not by the length it currently uses: a `Vec` or
/// `String` this operation holds owns its whole allocation, and an allocator that grew it to twice
/// the length it needed is holding twice the memory the length suggests. Tables the surface hands over
/// as **slices** (`SourceMap::segments`, the callee read's members and refusals, the facts' debug
/// locals) are counted by length, because a slice carries no capacity — the number is then a lower
/// bound of that table's own allocation, and the tables this module owns itself are the ones counted
/// exactly.
///
/// # What this model is not
///
/// * **It is not RSS and not an allocator's view.** It counts the bytes this operation's own
///   structures own, with no allocator header, no fragmentation, no rounding and no copy an upper
///   layer made of a fact it read here. A process's real footprint is a different measurement.
/// * **No backing is shared inside a result.** Nothing a result holds is an `Arc`: the values above
///   are plain owned data, so there is no backing to deduplicate *within* one result's weight. What
///   *is* shared across the operation — the class's bytes and the container facts — belongs to the
///   preparation that read it and is charged there; counting it again per result would be exactly the
///   duplication the design's deduplication rule forbids.
/// * **Record elements are walked for the types this facade exposes** (`LambdaRecord` with its
///   captures, both reports' `Diagnostic`s, the analysis report's `EnvironmentProblem`s, the member
///   identities) and **not beyond that**: the strings *inside* a `RegionRecord`, a `ConcatRecord`, an
///   `AccessorRecord`, a `BridgeRecord`, a `NewRecord`, a `FieldRecord`, an `EnumSwitchRecord`, an
///   `InitRecord` or a `DeclarationRecord` are outside this model, because those element types are not
///   part of this facade's surface (only their tables' own allocations are counted). The same holds
///   for the facts' `DebugLocal` fields and for anything an `EnvironmentIdentity` or an `OriginSet`
///   holds beyond the parts listed above. A caller that needs a hard bound must therefore read this
///   figure as "at least what is counted here", which is why the per-item ceiling that refuses a
///   result is stated separately as [`BulkRecoveryRequest::max_result_weight`].
pub(super) fn result_weight(recovered: &RecoveredMethod) -> u64 {
    let recovery = recovered.recovery();
    let analysis = recovered.analysis();
    let facts = recovered.facts();
    let mut weight = Weight::default();

    // The value itself, and the artifact it carries.
    weight.frame::<RecoveredMethod>();
    weight.text(&recovery.text);
    weight.slice(recovery.source_map.segments());

    // The recovery report's own strings and tables.
    weight.text(&recovery.method);
    weight.buffer(&recovery.aliased_names);
    for name in &recovery.aliased_names {
        weight.value(u64::try_from(name.allocation_capacity()).unwrap_or(u64::MAX));
    }
    weight.diagnostics(&recovery.diagnostics);
    weight.buffer(&recovery.rules);
    weight.buffer(&recovery.regions);
    weight.buffer(&recovery.lambdas);
    weight.buffer(&recovery.concats);
    weight.buffer(&recovery.accessors);
    weight.buffer(&recovery.bridges);
    weight.buffer(&recovery.news);
    weight.buffer(&recovery.fields);
    weight.buffer(&recovery.enum_switches);
    weight.buffer(&recovery.fallbacks);
    for lambda in &recovery.lambdas {
        weight.optional_text(lambda.bootstrap.as_ref());
        weight.text(&lambda.sam_name);
        weight.text(&lambda.sam_descriptor);
        weight.optional_text(lambda.sam_method_type.as_ref());
        weight.optional_text(lambda.instantiated_method_type.as_ref());
        weight.optional_text(lambda.implementation.as_ref());
        weight.buffer(&lambda.captures);
    }

    // The analysis report: its own tables, the member it is about, and the origins it names.
    weight.identity(&analysis.method);
    weight.origin_set(&analysis.origin);
    weight.buffer(&analysis.environment_problems);
    for problem in &analysis.environment_problems {
        weight.text(&problem.message);
    }
    weight.buffer(&analysis.requested_stages);
    weight.buffer(&analysis.stages);
    weight.buffer(&analysis.reads);
    weight.diagnostics(&analysis.diagnostics);

    // The callee read, when this request made one. What the request selected decides which half of
    // it is retained (change `add-demand-driven-core-results`, D3): the binding results — the
    // members' identities and the refusals — are published either way, and `ReadDetails` adds the
    // decoded body of every member and the header-read proofs. Every held part is counted, so a
    // result that selected nothing optional is charged for nothing optional.
    if let Some(read) = recovered.callees() {
        weight.borrowed(read.class());
        weight.slice(read.members());
        weight.slice(read.refusals());
        weight.slice(read.reads());
        for member in read.members() {
            weight.identity(member.identity());
            if let Some(body) = member.body() {
                weight.code_facts(body.facts());
            }
        }
        for refusal in read.refusals() {
            weight.borrowed(refusal.message());
        }
    }

    // The facts the run was presented from: the declaration's own strings, and its debug-local table.
    weight.borrowed(facts.method().name());
    weight.borrowed(facts.method().descriptor());
    weight.slice(facts.debug_locals());

    weight.0
}

/// The accumulator one result's retained weight is summed in.
///
/// Every term is a **capacity** wherever the surface hands over a buffer this operation owns, and a
/// length wherever it hands over a slice (which owns nothing). All arithmetic saturates: a weight is a
/// bound used to refuse work, so it must never wrap into a small number and admit a result that does
/// not fit.
#[derive(Clone, Copy, Default)]
pub(super) struct Weight(u64);

impl Weight {
    /// One value's own frame, without whatever it owns behind a pointer.
    pub(super) fn frame<T>(&mut self) {
        self.value(u64::try_from(std::mem::size_of::<T>()).unwrap_or(u64::MAX));
    }

    /// One owned table's own allocation: `capacity` elements of `T`.
    pub(super) fn buffer<T>(&mut self, values: &Vec<T>) {
        let elements = u64::try_from(values.capacity()).unwrap_or(u64::MAX);
        let each = u64::try_from(std::mem::size_of::<T>()).unwrap_or(u64::MAX);
        self.value(elements.saturating_mul(each));
    }

    /// One table the surface hands over as a slice: it owns nothing itself, so its length is the
    /// closest reading of the allocation behind it.
    pub(super) fn slice<T>(&mut self, values: &[T]) {
        let elements = u64::try_from(values.len()).unwrap_or(u64::MAX);
        let each = u64::try_from(std::mem::size_of::<T>()).unwrap_or(u64::MAX);
        self.value(elements.saturating_mul(each));
    }

    /// One owned string's own allocation.
    pub(super) fn text(&mut self, value: &String) {
        self.value(u64::try_from(value.capacity()).unwrap_or(u64::MAX));
    }

    /// One decoded body the result holds: the facts' own frame and the four tables behind it.
    ///
    /// The body's tables are the largest thing a selected `ReadDetails` retains, and they are held
    /// exactly as the reader decoded them — one `Vec` per table, plus the facts value itself. The
    /// tables the reader hands over as slices (`operands`) are counted by length, like every other
    /// slice in this model, and the debug table it exposes as a borrowed value is not counted at all:
    /// the figure stays a lower bound of what the result owns.
    pub(super) fn code_facts(&mut self, facts: &jarde_reader::classfile::MethodCodeFacts) {
        self.frame::<jarde_reader::classfile::MethodCodeFacts>();
        self.buffer(&facts.instructions);
        self.slice(facts.operands());
        self.buffer(&facts.exception_handlers);
    }

    /// One owned string that is not held, when it is held at all.
    pub(super) fn optional_text(&mut self, value: Option<&String>) {
        if let Some(value) = value {
            self.text(value);
        }
    }

    /// One string the surface hands over as a borrowed `str`: a `&str` carries no capacity, so its
    /// length is all it states.
    pub(super) fn borrowed(&mut self, value: &str) {
        self.value(u64::try_from(value.len()).unwrap_or(u64::MAX));
    }

    /// One owned list of diagnostics: its own allocation, and the two strings each one owns.
    pub(super) fn diagnostics(&mut self, values: &Vec<Diagnostic>) {
        self.buffer(values);
        for diagnostic in values {
            self.text(&diagnostic.code);
            self.text(&diagnostic.message);
        }
    }

    /// One member identity: the strings its definition carries and the raw name and descriptor bytes.
    pub(super) fn identity(&mut self, identity: &PhysicalMethodId) {
        self.text(&identity.owner.class_bytes.digest.0);
        if let Some(entry) = identity.owner.location.entry() {
            self.buffer(&entry.raw_name.0);
        }
        self.buffer(&identity.name.0);
        self.buffer(&identity.descriptor.0);
    }

    /// One origin set: its own frame and the members it holds.
    pub(super) fn origin_set(&mut self, origins: &jarde_reader::model::OriginSet) {
        self.frame::<jarde_reader::model::OriginSet>();
        self.buffer(&origins.members);
    }

    /// Adds one already counted number of bytes.
    pub(super) fn value(&mut self, bytes: u64) {
        self.0 = self.0.saturating_add(bytes);
    }
}

/// Folds one delivered method's execution planes into its class's own.
pub(super) fn merge_class_execution(
    class_execution: &mut Option<ExecutionReport>,
    event: &MethodResultEvent,
) {
    let mut incoming: Vec<ExecutionReport> = Vec::new();
    match &event.delivery {
        MethodDelivery::Recovered(recovered) => {
            incoming.push(recovered.analysis().execution.clone());
            incoming.push(recovered.recovery().execution.clone());
        }
        MethodDelivery::NoBody { analysis } => incoming.push(analysis.execution.clone()),
        MethodDelivery::Refused { execution, .. } | MethodDelivery::Oversized { execution, .. } => {
            incoming.push(execution.clone());
        }
    }
    for execution in incoming {
        match class_execution {
            Some(current) => crate::facade::merge_execution(current, execution),
            None => *class_execution = Some(execution),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The workers: bounded, scoped to this call, joined before it returns
// ---------------------------------------------------------------------------------------------

/// One worker's loop: take the next dispatched class until the operation has none left.
///
/// The loop owns no class list and no result: it takes one class at a time from the shared registry,
/// runs the same class task the serial configuration runs, and hands each record to that class's own
/// slot. It returns when the operation closes or when the traversal ended with every dispatched
/// class taken, which is what makes the coordinator's join prompt.
pub(super) fn worker_loop(operation: &Operation<'_>) {
    let _alive = operation.faults.register_worker();
    let lived = operation.observation.worker_started();
    let mut busy = Duration::ZERO;
    while let Some((index, class, container)) = operation.registry.take_task() {
        // The container the walk handed over with this class, held for exactly as long as this class
        // task runs: the read below and every member's binding query are answered from that verified
        // product instead of parsing the directory again, however far the walk has moved on in the
        // meantime and whatever the caller's facts store decided to keep. Dropping it when the task
        // returns is the release, so the decision about a container no class task is reading any
        // more belongs to the store alone.
        let _container = container;
        let guard = TaskGuard { operation, index };
        let mut budget =
            operation.budget_for(operation.discovery_limits.clone(), UsageOwner::Discovery);
        let mut consumer = SlotConsumer {
            registry: operation.registry,
            index,
        };
        let started = operation.observation.class_task_started();
        let ending = run_class_task(operation, &class, index, &mut budget, &mut consumer);
        operation.observation.class_task_ended(started);
        if let Some(started) = started {
            busy = busy.saturating_add(started.elapsed());
        }
        drop(guard);
        operation.registry.finish_task(index, ending);
    }
    operation.observation.worker_ended(lived, busy);
}

/// A class task's presence in the window while it runs, as the panic path needs it.
///
/// A worker that panics never reaches its own `finish_task`, and a coordinator waiting for that
/// class's slot would wait forever. The guard records Refused if no prepared handoff was installed,
/// or Stopped with the method-production count owned by that handoff, then closes the operation with
/// the original infrastructure cause.
pub(super) struct TaskGuard<'a, 'o> {
    pub(super) operation: &'a Operation<'o>,
    pub(super) index: u64,
}

impl Drop for TaskGuard<'_, '_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let message = format!(
            "the class task of class ordinal {} did not return",
            self.index
        );
        let error = Error::invalid_input("bulk_worker_panicked", message.clone());
        let code = crate::facade::error_code(&error);
        let refusal = ClassRefusal {
            code: code.clone(),
            message,
            execution: ExecutionReport::Failed {
                reason: TerminationReason::Error { code },
                usage: self.operation.ledger.usage(),
            },
        };
        self.operation
            .registry
            .finish_panicked_task(self.index, refusal);
    }
}

/// What running the workers left behind.
pub(super) struct WorkerOutcome {
    pub(super) stream: Stream,
    /// The infrastructure failure the worker lifecycle itself produced: a thread that could not be
    /// created, or one that did not return.
    pub(super) failure: Option<String>,
}

/// Runs one operation's classes on workers scoped to this call.
///
/// The threads are created by [`std::thread::Builder::spawn_scoped`], so a creation failure is
/// observable rather than fatal, and every one of them is joined before this function returns: no
/// thread of this operation outlives it, and no second run ever starts. A creation failure closes
/// the operation before anything is dispatched — the operation does not fall back to the calling
/// thread — and a worker that did not return is reported as the infrastructure failure it is.
pub(super) fn run_workers(
    operation: &Operation<'_>,
    cursor: &mut jarde_reader::scope_cursor::ScopeCursor,
    delivery: &mut Delivery<'_>,
) -> WorkerOutcome {
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        let mut failure = None;
        for index in 0..operation.limits.workers_effective {
            if operation.faults.creation_refused(index) {
                failure = Some("bulk_worker_spawn_failed".to_owned());
                break;
            }
            let created = std::thread::Builder::new()
                .name(format!("jarde-bulk-{index}"))
                .spawn_scoped(scope, || worker_loop(operation));
            match created {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    failure = Some("bulk_worker_spawn_failed".to_owned());
                    let _ = error;
                    break;
                }
            }
        }
        let stream = if failure.is_some() {
            // A worker the operating system refused is the operation's end: nothing is dispatched,
            // nothing is recovered on the calling thread, and the report states the failure.
            operation.registry.close(Ending::Infrastructure {
                code: "bulk_worker_spawn_failed".to_owned(),
                message: format!(
                    "this operation asked for {} worker(s) and could not create all of them, so it \
                     stops before dispatching any class rather than running some of them or falling \
                     back to the calling thread",
                    operation.limits.workers_effective
                ),
            });
            Stream {
                traversal_complete: false,
            }
        } else {
            coordinate(operation, cursor, delivery, Dispatch::Workers)
        };
        // Every worker is joined before this call returns, whatever the coordinator reached. The
        // operation is closed first so a worker waiting for work or for a slot can return instead of
        // waiting for a dispatch that will not come.
        operation.registry.close(Ending::Reached);
        let mut panicked = false;
        for handle in handles {
            if handle.join().is_err() {
                panicked = true;
            }
        }
        if panicked {
            operation.registry.close(Ending::Infrastructure {
                code: "bulk_worker_panicked".to_owned(),
                message: "a worker did not return: the operation ends rather than retrying it"
                    .to_owned(),
            });
            failure = Some("bulk_worker_panicked".to_owned());
        }
        // The coordinator's bounded drain may have stopped waiting for a class that was still in a
        // method when the operation closed. All workers are joined now, so publish any class endings
        // already available without adding another per-class wait.
        if !delivery.closed {
            let _ = drain_ended_classes(operation, delivery, false);
        }
        WorkerOutcome { stream, failure }
    })
}

/// Runs a bounded wave of independent work items on at most `workers` scoped threads sharing an
/// atomic work-stealing index inside the engine's single scheduling module, returning each outcome
/// in deterministic input order.
pub(crate) fn run_scoped_wave_bounded<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<std::result::Result<R, ()>> {
    if items.is_empty() {
        return Vec::new();
    }
    let worker_count = workers.min(items.len()).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut outcomes: Vec<Option<std::result::Result<R, ()>>> =
        (0..items.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..worker_count)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(idx) else {
                            break;
                        };
                        let res =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(item)))
                                .map_err(|_| ());
                        local.push((idx, res));
                    }
                    local
                })
            })
            .collect();
        for handle in handles {
            if let Ok(local) = handle.join() {
                for (idx, res) in local {
                    outcomes[idx] = Some(res);
                }
            }
        }
    });
    outcomes
        .into_iter()
        .map(|slot| slot.unwrap_or(Err(())))
        .collect()
}
