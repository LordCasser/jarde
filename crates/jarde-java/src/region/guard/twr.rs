//! Try-with-resources guard proof rules (`D.1` split of `region::guard`).

use super::*;

/// Proves the only post-close tail this TWR shape can move into its body: a local read followed by
/// the method's terminal return, where the local's reaching value is a body store of a value the
/// body already evaluated. The exact instruction slice and terminal CFG block keep any intervening
/// statement or continuation outside this narrow rule.
pub(super) fn twr_return_tail(
    facts: &mut Facts<'_>,
    body: (u32, u32),
    start: u32,
) -> Result<Option<(u32, u32, u32)>, StopReason> {
    let load_bci = start;
    let Some(return_bci) = facts.next_bci(load_bci) else {
        return Ok(None);
    };
    let Some(block) = facts.block_of(start).cloned() else {
        return Ok(None);
    };
    let tail = facts.bcis((start, facts.end_of(&block)));
    if tail != [load_bci, return_bci]
        || facts.block_of(load_bci) != Some(&block)
        || facts.block_of(return_bci) != Some(&block)
    {
        return Ok(None);
    }
    for bci in [load_bci, return_bci] {
        facts.charge(bci)?;
    }
    if !facts.view.successor_ids(&block).is_empty() {
        return Ok(None);
    }
    let Some(load) = facts.step(load_bci).map(|step| step.instruction) else {
        return Ok(None);
    };
    let Some(return_instruction) = facts.step(return_bci).map(|step| step.instruction) else {
        return Ok(None);
    };
    let Some(Operation::Load { slot: loaded_slot }) = facts.op(load_bci) else {
        return Ok(None);
    };
    if facts.op(return_bci) != Some(&Operation::Return) {
        return Ok(None);
    }
    let mut local_reads = load
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(_)));
    let Some((Slot::Local(slot), local_value)) = local_reads.next() else {
        return Ok(None);
    };
    if slot != loaded_slot || local_reads.next().is_some() {
        return Ok(None);
    }
    let mut load_writes = load
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)));
    let Some((_, loaded_value)) = load_writes.next() else {
        return Ok(None);
    };
    if load_writes.next().is_some() {
        return Ok(None);
    }
    let return_reads: Vec<ValueId> = return_instruction
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    if return_reads.len() != 1 || !facts.same(return_reads[0], *loaded_value) {
        return Ok(None);
    }

    let mut stores = Vec::new();
    for store_bci in facts.bcis(body) {
        facts.charge(store_bci)?;
        if !matches!(facts.op(store_bci), Some(Operation::Store { slot: stored }) if stored == slot)
        {
            continue;
        }
        let Some(store) = facts.step(store_bci).map(|step| step.instruction) else {
            continue;
        };
        if !store.writes().iter().any(|(target, written)| {
            matches!(target, Slot::Local(target) if target == slot)
                && facts.same(*written, *local_value)
        }) {
            continue;
        }
        let stack_inputs: Vec<ValueId> = store
            .reads()
            .iter()
            .filter(|(source, _)| matches!(source, Slot::Stack(_)))
            .map(|(_, value)| *value)
            .collect();
        if stack_inputs.len() != 1 {
            continue;
        }
        match facts.ssa.value(stack_inputs[0]).def() {
            Definition::Instruction { bci: producer, .. }
                if body.0 <= *producer && *producer < store_bci =>
            {
                stores.push((store_bci, stack_inputs[0]));
            }
            Definition::Entry { .. } => {
                stores.push((store_bci, stack_inputs[0]));
            }
            _ => {}
        }
    }
    let [(store_bci, _)] = stores.as_slice() else {
        return Ok(None);
    };
    Ok(Some((load_bci, return_bci, *store_bci)))
}

/// Whether an instruction's receiver is the value a preceding load produced.
///
/// A call's receiver is its **first** stack operand (`crate::build::stack_operands`' order), and the
/// load that produced it is what ties the call to the slot the rule named: without that tie, "the
/// handler closes the resource" would be a guess from a value that happens to be on the stack.
pub(super) fn receiver_is(facts: &Facts<'_>, call: &SsaInstruction, load: &SsaInstruction) -> bool {
    let Some(receiver) = call
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .min_by_key(|(slot, _)| match slot {
            Slot::Stack(depth) => *depth,
            Slot::Local(slot) => u32::from(*slot),
        })
        .map(|(_, value)| *value)
    else {
        return false;
    };
    load.writes()
        .iter()
        .any(|(_, written)| facts.same(*written, receiver))
}

/// The instruction range one resource's initialisation occupies, and the slot it fills.
///
/// The span is grown **backwards** from the store at `end` while it stays one statement: every
/// instruction but the store has to write a value that is read inside the span, and the store has to
/// write a slot with a value the span produced. A statement that ended before this one fails that
/// criterion (its own store's value is read by nothing inside), which is what stops the growth — and
/// it never crosses `floor`, the instruction the walk had already reached.
pub(super) fn initialisation(
    facts: &Facts<'_>,
    end: u32,
    floor: u32,
) -> Result<ResourceInitialisation, Cause> {
    let store = facts
        .previous_bci(end)
        .filter(|store| *store >= floor)
        .ok_or((Unproven::ResourceInit, end))?;
    let Some(Operation::Store { slot }) = facts.op(store) else {
        return Err((Unproven::ResourceInit, store));
    };
    match constructed_initialisation(facts, store, floor, end) {
        Ok(Some(init)) => return Ok(init),
        Err(at) => return Err((Unproven::ResourceInit, at)),
        Ok(None) => {}
    }
    let mut start = store;
    while let Some(previous) = facts.previous_bci(start) {
        if previous < floor || !single_statement(facts, (previous, end), store) {
            break;
        }
        start = previous;
    }
    if single_statement(facts, (start, end), store) {
        return Ok(((start, end), *slot));
    }
    Err((Unproven::ResourceInit, store))
}

/// Whether this store consumes one verified construction site as its complete initializer.
///
/// Reuse the initializer's verified construction site rather than growing backward across the
/// constructor's stack effects.
pub(super) fn constructed_initialisation(
    facts: &Facts<'_>,
    store: u32,
    floor: u32,
    end: u32,
) -> Result<Option<ResourceInitialisation>, u32> {
    let Some(Operation::Store { slot }) = facts.op(store) else {
        return Ok(None);
    };
    let Some(step) = facts.step(store) else {
        return Ok(None);
    };
    let reads = step.instruction.reads();
    let Some((_, value)) = (reads.len() == 1).then(|| reads[0]) else {
        return Ok(None);
    };
    let Some(site) = facts.sites.site_producing(facts.ssa, value) else {
        if construction_result(facts, value) {
            return Err(store);
        }
        return Ok(None);
    };
    let site_start = site.head;
    if site_start < floor || site.constructor >= store || facts.span_end(store) != end {
        return Err(store);
    }
    let actual: BTreeSet<u32> = facts.bcis((site_start, end)).into_iter().collect();
    let mut expected = site.expression.clone();
    expected.insert(store);
    if site.expression.is_empty()
        || actual != expected
        || !site.expression.contains(&site.constructor)
    {
        return Err(store);
    }
    Ok(Some(((site_start, end), *slot)))
}

/// Whether this value is the instance a direct `new; dup; <init>` expression produces.
///
/// Follow only duplicate stack values: a local load is an ordinary resource copy, while a
/// constructor result or allocation that reaches the Store without a verified Site is not a
/// resource initializer we can safely move into a header.
fn construction_result(facts: &Facts<'_>, value: ValueId) -> bool {
    let mut current = value;
    for _ in 0..=facts.order.len() {
        let Definition::Instruction { bci, .. } = facts.ssa.value(current).def() else {
            return false;
        };
        match facts.op(*bci) {
            Some(Operation::Allocate { .. }) => return true,
            Some(Operation::Invoke(target))
                if target.kind() == crate::facts::InvokeKind::Special
                    && target.name() == "<init>" =>
            {
                return true;
            }
            Some(Operation::Duplicate) => {
                let Some(step) = facts.step(*bci) else {
                    return true;
                };
                let reads = step.instruction.reads();
                let Some((_, source)) = (reads.len() == 1).then(|| reads[0]) else {
                    return true;
                };
                current = source;
            }
            _ => return false,
        }
    }
    // A valid SSA duplicate chain is shorter than the body's instruction list. If malformed input
    // violates that bound, refuse the initializer rather than letting it reach the generic proof.
    true
}

/// Whether the store before a row's protected range is a resource's own initialisation.
///
/// The distinction is the **value**: `Res r = open(…)` and `Res r = new Res()` fill a local from an
/// invocation or a `new`, and a header is what the range that follows can be; `int x = 1`, `x = n`
/// and `x = obj.field` fill it from a value no resource's construction produced, and the row is a
/// `catch` rather than a resource of the shape. What is read is the statement that **ends** at the
/// store — the run [`single_statement`] grows backwards from it, the same reading
/// [`initialisation`] takes of a header's own initialisation — and the `new`/invocation has to be
/// part of that run: a value that was already on the stack when the statement began belongs to
/// another statement, and `int y = 2; int x = 1;` answers about `int x = 1;` alone.
///
/// The growth stops at the instruction that is not part of the statement, which is the end of the
/// statement *before* this one: that boundary is not evidence about this statement's value, so what
/// is inspected below is the run the store ends. A store whose own statement cannot be read at all —
/// its first step grows into an instruction that does not feed the value, or its whole run lies
/// outside the block the row was examined in — keeps today's refusal (`true`): "not a resource" is a
/// conclusion about a value, and a statement the proof could not read is not evidence for it.
pub(super) fn initialises_resource(facts: &Facts<'_>, store: u32, floor: u32) -> bool {
    let end = facts.span_end(store);
    let mut start = store;
    let mut read = false;
    while let Some(previous) = facts
        .previous_bci(start)
        .filter(|previous| *previous >= floor)
    {
        if !single_statement(facts, (previous, end), store) {
            if !read {
                return true;
            }
            break;
        }
        read = true;
        start = previous;
    }
    if !read {
        return true;
    }
    facts.bcis((start, end)).into_iter().any(|bci| {
        matches!(
            facts.op(bci),
            Some(Operation::Allocate { .. })
                | Some(Operation::Invoke(_))
                | Some(Operation::InvokeDynamic(_))
        )
    })
}

/// Whether one proved initialisation is exactly `aconst_null; astore resource`.
pub(super) fn exact_null_initializer(facts: &Facts<'_>, init: (u32, u32), slot: u16) -> bool {
    let instructions = facts.bcis(init);
    let [push, store] = instructions.as_slice() else {
        return false;
    };
    facts.op(*push) == Some(&Operation::Push(crate::facts::ConstantValue::Null))
        && facts.op(*store) == Some(&Operation::Store { slot })
}

/// Whether a direct null initializer has both nullable close contours needed to enter the full
/// try-with-resources proof.
pub(super) fn null_resource_close_outline(
    facts: &Facts<'_>,
    row: &ExceptionHandlerFact,
    slot: u16,
) -> bool {
    normal_close(facts, row.end_bci, slot).is_some()
        && facts
            .row_handler(row)
            .is_some_and(|entry| close_of_level(facts, &entry, slot).is_ok())
}

/// Whether the store before a row's protected range is a `catch` clause's own **binding**.
///
/// A handler is entered with the exception reference on the operand stack, and the first instruction
/// of the clause's body stores it into the clause's parameter: `astore_1` for `catch (E e)`. The
/// value such a store writes is therefore the reference the handler was entered with, and that is a
/// value **no instruction of this body produced** — the SSA defines it at the edge that carried the
/// exception, once per throw site ([`Definition::Caught`]), or, where several throw sites enter one
/// handler, as the value the handler block's own entry phi names for the operand stack's slot 0.
///
/// Neither is a resource's initialisation, whatever the store's own statement looks like: a header
/// fills its slot from a `new` or an invocation ([`initialises_resource`]), and the run backwards
/// from this store ends at the handler's entry, which is not an instruction. So this is the one
/// place the conservative reading of a statement that cannot be read is *not* what the bytes say,
/// which is what a row whose range begins inside a handler body needs — the nested `try` of
/// `nested(I)I`, whose range `[8, 10)` follows the outer clause's binding store at BCI 7.
///
/// The question is asked of the **store**, not of the slot it fills and not of the local it might
/// have loaded: a `try (AutoCloseable c = e)` inside a `catch` copies the reference through a load,
/// and that store's own value is the load's, which this answers `false` for.
pub(super) fn handler_binding(facts: &Facts<'_>, store: u32) -> bool {
    let Some(block) = facts.block_of(store) else {
        return false;
    };
    let Some(step) = facts.step(store) else {
        return false;
    };
    step.instruction.reads().iter().any(|(_, read)| {
        let value = facts.resolve(*read);
        match facts.ssa.value(value).def() {
            // The reference one exception edge hands one handler: the edge is its definition, and
            // its own block is the **source** the throw site sits in, not the handler.
            Definition::Caught { .. } => true,
            // Several edges enter this handler, so the reference is the handler block's own entry
            // value for the stack slot the JVM hands it in.
            Definition::Phi { block: phi, slot } => {
                *slot == Slot::Stack(0)
                    && phi == block
                    && facts
                        .handlers
                        .iter()
                        .any(|row| facts.row_handler(row).as_ref() == Some(phi))
            }
            Definition::Instruction { .. } | Definition::Entry { .. } => false,
        }
    })
}

/// The slot the store before a row's protected range copied, when its own statement is one `Load`
/// of another local — the copy `javac` makes of the variable a `try (r)` header names.
///
/// `try (r)` is Java 9 syntax: the header declares no variable of its own, and the compiler keeps
/// the value in a local of its own before the protected range (`aload r; astore copy`). The store is
/// the statement that **ends** there — the same run [`single_statement`] reads for
/// `initialises_resource` — and what it holds is the value of the slot the load read, which is the
/// expression [`initialisation`] grows the header's range to cover: the header writes
/// `try (T copy = r)`, and the close the compiler performs is on the copy of that same value.
///
/// A store of the slot it read (`r = r`) answers `None`: the header would declare the local the
/// source already names, and the copy is not what the compiler wrote.
fn copied_local(facts: &Facts<'_>, store: u32, floor: u32) -> Option<u16> {
    let Some(Operation::Store { slot: stored }) = facts.op(store) else {
        return None;
    };
    let previous = facts
        .previous_bci(store)
        .filter(|previous| *previous >= floor)?;
    let Some(Operation::Load { slot: loaded }) = facts.op(previous) else {
        return None;
    };
    if loaded == stored || !single_statement(facts, (previous, facts.span_end(store)), store) {
        return None;
    }
    Some(*loaded)
}

/// Whether one range is exactly one initialisation: a value expression that ends in the store.
pub(super) fn single_statement(facts: &Facts<'_>, span: (u32, u32), store: u32) -> bool {
    single_statement_with_constructor(facts, span, store, false)
}

fn single_statement_with_constructor(
    facts: &Facts<'_>,
    span: (u32, u32),
    store: u32,
    allow_constructor: bool,
) -> bool {
    let Some(step) = facts.step(store) else {
        return false;
    };
    if facts.bcis(span).last() != Some(&store) {
        return false;
    }
    for bci in facts.bcis(span) {
        let Some(instruction) = facts.step(bci) else {
            return false;
        };
        if bci == store {
            continue;
        }
        if instruction.instruction.writes().is_empty()
            && !(allow_constructor
                && matches!(facts.op(bci), Some(Operation::Invoke(call)) if call.name() == "<init>"))
        {
            return false;
        }
        for (_, written) in instruction.instruction.writes() {
            let consumed = facts.bcis(span).into_iter().any(|reader| {
                facts.step(reader).is_some_and(|reader| {
                    reader
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*read, *written))
                })
            });
            if !consumed {
                // `new; dup; invokespecial <init>` replaces one duplicate alias with the
                // initialized value in SSA. The other alias is the constructor receiver, so its
                // old SSA id has no literal reader even though the value remains on the stack.
                if allow_constructor
                    && matches!(facts.op(bci), Some(Operation::Duplicate))
                    && facts.op(facts.span_end(bci)).is_some_and(
                        |op| matches!(op, Operation::Invoke(call) if call.name() == "<init>"),
                    )
                    && facts.step(facts.span_end(bci)).is_some_and(|next| {
                        next.instruction.reads().iter().any(|(_, read)| {
                            instruction
                                .instruction
                                .writes()
                                .iter()
                                .any(|(_, alias)| facts.same(*alias, *read))
                        }) && next.instruction.writes().iter().any(|(_, initialized)| {
                            facts.step(store).is_some_and(|store| {
                                store
                                    .instruction
                                    .reads()
                                    .iter()
                                    .any(|(_, read)| facts.same(*initialized, *read))
                            })
                        })
                    })
                {
                    continue;
                }
                return false;
            }
        }
    }
    step.instruction.reads().iter().any(|(_, read)| {
        facts.bcis(span).into_iter().any(|producer| {
            facts.step(producer).is_some_and(|producer| {
                producer
                    .instruction
                    .writes()
                    .iter()
                    .any(|(_, written)| facts.same(*written, *read))
            })
        })
    })
}

/// Whether one range begins at a **statement boundary**: the instruction before it is the last
/// instruction of a statement that completed there, so the range splits no statement and swallows
/// no initialisation. This is the completion proof [`completed_field_assignment`] makes about its
/// own assignment, read for any statement: a block whose entry carries a stack value is one this
/// block-local reading cannot bound, and a range the block's own run reaches with a value still
/// waiting on the operand stack begins inside the statement that produced it — the old-value
/// update whose `dup2` the range follows, or the initialisation whose store it covers.
pub(super) fn statement_boundary(facts: &Facts<'_>, before: u32, range: u32) -> bool {
    let Some(block) = facts.block_of(before) else {
        return false;
    };
    let Some(entry) = facts.ssa.block(block) else {
        return false;
    };
    if entry
        .entry()
        .iter()
        .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
    {
        return false;
    }
    let mut depth = 0i64;
    for effect in facts
        .ssa
        .effects()
        .instructions()
        .iter()
        .filter(|effect| effect.block() == block && effect.bci() < range)
    {
        depth += i64::from(effect.stack_delta());
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// Whether one instruction is one a source statement can **end** with: a `void` invocation, a
/// field write, a return. These are the terminals the statement boundaries a following range can
/// begin at carry — a branch, a monitor enter, a stack shuffle or a value producer belongs to the
/// construct or expression it transfers within, and no statement of its own ends there.
pub(super) fn statement_ends(facts: &Facts<'_>, at: u32) -> bool {
    match facts.op(at) {
        // A `void` invocation: the call hands back no value, so what it read is the whole
        // statement — `helper();`, `System.out.println(…);` — and the range after it begins a new
        // one. An invocation that returns is a value producer, and the statement that consumes it
        // ends at *that* consumer, not at the call.
        Some(Operation::Invoke(called)) => {
            matches!(
                parse_method_bytes(&called.raw_descriptor().0),
                Some((_, None))
            )
        }
        Some(Operation::Field {
            access: crate::facts::FieldAccess::Write,
            ..
        })
        | Some(Operation::Return) => true,
        _ => false,
    }
}

/// A completed field assignment before a protected range is an ordinary statement, not a
/// resource header. Keep the proof within the current straight-line block: every value made by the
/// assignment must be consumed there, and none of its stack values may survive into the range.
pub(super) fn completed_field_assignment(
    facts: &Facts<'_>,
    before: u32,
    floor: u32,
    range: u32,
) -> bool {
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Write,
        is_static,
        ..
    }) = facts.op(before)
    else {
        return false;
    };
    if facts.span_end(before) != range {
        return false;
    }
    let statement_of =
        |start| single_statement_with_constructor(facts, (start, range), before, !is_static);
    let mut start = before;
    while let Some(previous) = facts.previous_bci(start).filter(|bci| *bci >= floor) {
        if !statement_of(previous) {
            break;
        }
        start = previous;
    }
    if start == before || !statement_of(start) {
        return false;
    }
    let statement = facts.bcis((start, range));
    if !statement.iter().all(|bci| {
        facts.step(*bci).is_some_and(|reader| {
            reader
                .instruction
                .reads()
                .iter()
                .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
                .all(|(_, read)| {
                    statement
                        .iter()
                        .take_while(|producer| **producer < *bci)
                        .any(|producer| {
                            facts.step(*producer).is_some_and(|writer| {
                                writer
                                    .instruction
                                    .writes()
                                    .iter()
                                    .any(|(_, written)| facts.same(*written, *read))
                            })
                        })
                })
        })
    }) {
        return false;
    }
    let Some(block) = facts.block_of(before) else {
        return false;
    };
    let Some(entry) = facts.ssa.block(block) else {
        return false;
    };
    if entry
        .entry()
        .iter()
        .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
    {
        return false;
    }
    let mut depth = 0i64;
    for effect in facts
        .ssa
        .effects()
        .instructions()
        .iter()
        .filter(|effect| effect.block() == block && effect.bci() < range)
    {
        depth += i64::from(effect.stack_delta());
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// The two-instruction `aconst_null; astore s` a null-initialised local writes before a
/// protected range, completed at the statement boundary the range begins at. This is the third
/// answer the finally-copy claim gate reads for the statement's own lead: like the field
/// assignment, the statement ends exactly where the range begins and leaves no value of its own
/// on the stack — but what it stores is the `null` the source writes, so the local it declares
/// is the one the body assigns and both cleanup copies call through. Anything else before the
/// range — a wider initialisation, a non-null constant, a call — is not this lead, and the
/// caller keeps the answer it held before the question was asked.
pub(super) fn completed_null_local_lead(
    facts: &Facts<'_>,
    before: u32,
    floor: u32,
    range: u32,
) -> Option<u16> {
    let Some(Operation::Store { slot }) = facts.op(before) else {
        return None;
    };
    let push = facts
        .previous_bci(before)
        .filter(|previous| *previous >= floor)?;
    if facts.op(push) != Some(&Operation::Push(crate::facts::ConstantValue::Null)) {
        return None;
    }
    // The two instructions are the whole lead: nothing of this block's own run precedes the
    // `null`, so the statement the range follows is exactly this initialisation.
    if facts
        .previous_bci(push)
        .is_some_and(|previous| previous >= floor)
    {
        return None;
    }
    // The store reads the `null` the push wrote — one statement, not two — and the statement is
    // one initialisation whose completion is the range's own start, with nothing of it left on
    // the stack ([`single_statement`], [`statement_boundary`]).
    let reads_the_null = facts.step(push).is_some_and(|step| {
        step.instruction.writes().iter().any(|(written, value)| {
            matches!(written, Slot::Stack(_))
                && facts.step(before).is_some_and(|store| {
                    store
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
                })
        })
    });
    if !reads_the_null
        || !single_statement(facts, (push, range), before)
        || !statement_boundary(facts, before, range)
    {
        return None;
    }
    Some(*slot)
}

/// One level's handler, as the close proof reads it.
struct CloseHandler {
    /// The handler's own instruction range.
    span: (u32, u32),
    /// The row that protects the exceptional path's close.
    guard: ExceptionHandlerFact,
    /// The BCI of the store that keeps the primary.
    primary_bci: u32,
    /// The BCI of the `close` call on the exceptional path.
    close_bci: u32,
    /// The BCI of the load that hands `addSuppressed` the primary, and the BCI of the call itself.
    suppression_bci: u32,
    /// The BCI of the `addSuppressed` call that folds the close's own exception into the primary.
    suppression_call_bci: u32,
    /// The BCI of the `athrow` that rethrows the primary.
    rethrow_bci: u32,
}

/// Proves one level: the handler closes `slot`, suppresses the close's own exception **into the
/// primary** and rethrows the primary.
fn close_handler(
    facts: &Facts<'_>,
    row: &ExceptionHandlerFact,
    slot: u16,
) -> Result<CloseHandler, Cause> {
    let entry = facts
        .row_handler(row)
        .ok_or((Unproven::Handler, row.handler_bci))?;
    let (primary, close_bci, exit) = close_of_level(facts, &entry, slot)?;
    // The close's own row: the innermost one that covers it, and its handler suppresses into the
    // primary. A close the table does not protect at all has no place to record its own failure, and
    // the region is refused.
    let Some(guard) = facts.innermost(close_bci).cloned() else {
        return Err((Unproven::CloseGuard, close_bci));
    };
    let guard_entry = facts
        .row_handler(&guard)
        .ok_or((Unproven::CloseGuard, guard.handler_bci))?;
    let suppression = facts.sequence(&guard_entry);
    let [
        (_, Some(Operation::Store { slot: raised })),
        (_, Some(Operation::Load { slot: suppressed })),
        (_, Some(Operation::Load { slot: argument })),
        (_, Some(Operation::Invoke(suppress))),
    ] = suppression.as_slice()
    else {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    };
    if *suppressed != primary || *argument != *raised {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    }
    if suppress.name() != "addSuppressed" || suppress.descriptor() != "(Ljava/lang/Throwable;)V" {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    }
    if facts.view.successor_ids(&guard_entry) != vec![exit.clone()] {
        return Err((Unproven::Suppressed, guard_entry.bci()));
    }
    let tail = facts.sequence(&exit);
    let [
        (_, Some(Operation::Load { slot: rethrown })),
        (_, Some(Operation::Throw)),
    ] = tail.as_slice()
    else {
        return Err((Unproven::Primary, exit.bci()));
    };
    if *rethrown != primary || !facts.view.successor_ids(&exit).is_empty() {
        return Err((Unproven::Primary, exit.bci()));
    }
    let last = facts
        .in_block(&exit)
        .last()
        .ok_or((Unproven::Primary, exit.bci()))?;
    Ok(CloseHandler {
        span: (entry.bci(), facts.span_end(last.bci())),
        guard,
        primary_bci: entry.bci(),
        close_bci,
        suppression_bci: suppression[1].0,
        suppression_call_bci: suppression[3].0,
        rethrow_bci: facts
            .in_block(&exit)
            .last()
            .map(|last| last.bci())
            .unwrap_or(exit.bci()),
    })
}

/// Where one level's handler closes its resource: the primary it kept, the `close` call, and the
/// block the run leaves through.
///
/// `javac` writes two shapes for the close, and both say the same thing. When the resource's own
/// initialisation **could** be null the close is guarded by a test and the handler reads
/// `astore p; aload r; ifnull L` with the close (and its own guard) in the other successor; when the
/// initialisation **proves** the resource non-null (`new Res(…)`) the compiler writes no test at
/// all and the handler reads `astore p; aload r; invokevirtual close; goto L`. The second shape is
/// the same level read one instruction shorter, and the rest of the proof — the row that protects
/// the close, the suppression, the rethrow — is read identically from both.
pub(super) fn close_of_level(
    facts: &Facts<'_>,
    entry: &CanonicalBlockId,
    slot: u16,
) -> Result<(u16, u32, CanonicalBlockId), Cause> {
    let head = facts.sequence(entry);
    match head.as_slice() {
        [
            (_, Some(Operation::Store { slot: primary })),
            (head_exception, Some(Operation::Load { slot: loaded })),
            (
                _,
                Some(Operation::Comparison {
                    op: CompareOp::JumpIfNull,
                    target,
                }),
            ),
        ] => {
            if *loaded != slot {
                return Err((Unproven::CloseTarget, *head_exception));
            }
            let successors = facts.view.successor_ids(entry);
            let exit = facts
                .block_at(*target)
                .ok_or((Unproven::Handler, entry.bci()))?;
            let Some(close_block) = successors.iter().find(|block| **block != exit).cloned() else {
                return Err((Unproven::Handler, entry.bci()));
            };
            if successors.len() != 2 {
                return Err((Unproven::Handler, entry.bci()));
            }
            let close = facts.sequence(&close_block);
            let [
                (load_bci, Some(Operation::Load { slot: close_slot })),
                (call_bci, Some(Operation::Invoke(called))),
                (_, Some(Operation::Transfer)),
            ] = close.as_slice()
            else {
                return Err((Unproven::Handler, close_block.bci()));
            };
            if *close_slot != slot || called.name() != "close" || called.descriptor() != "()V" {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            let (Some(load), Some(call)) = (facts.step(*load_bci), facts.step(*call_bci)) else {
                return Err((Unproven::Handler, close_block.bci()));
            };
            if !receiver_is(facts, call.instruction, load.instruction) {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            if facts.view.successor_ids(&close_block) != vec![exit.clone()] {
                return Err((Unproven::Handler, close_block.bci()));
            }
            Ok((*primary, *call_bci, exit))
        }
        [
            (_, Some(Operation::Store { slot: primary })),
            (head_exception, Some(Operation::Load { slot: loaded })),
            (call_bci, Some(Operation::Invoke(called))),
            (_, Some(Operation::Transfer)),
        ] => {
            if *loaded != slot {
                return Err((Unproven::CloseTarget, *head_exception));
            }
            if called.name() != "close" || called.descriptor() != "()V" {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            let (Some(load), Some(call)) = (facts.step(*head_exception), facts.step(*call_bci))
            else {
                return Err((Unproven::Handler, entry.bci()));
            };
            if !receiver_is(facts, call.instruction, load.instruction) {
                return Err((Unproven::CloseTarget, *call_bci));
            }
            // The transfer the handler ends in is where the run leaves; the close is the last thing
            // that runs before it.
            let successors = facts.view.successor_ids(entry);
            let [exit] = successors.as_slice() else {
                return Err((Unproven::Handler, entry.bci()));
            };
            Ok((*primary, *call_bci, exit.clone()))
        }
        _ => Err((Unproven::Handler, entry.bci())),
    }
}

/// The `try`-with-resources shape.
pub(super) fn resources(
    facts: &mut Facts<'_>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
) -> Result<Verdict, StopReason> {
    let start = current.bci();
    let end = facts.end_of(current);
    let mut candidates: Vec<&ExceptionHandlerFact> = Vec::new();
    for bci in facts.bcis((start, end)) {
        for row in facts.covering(bci) {
            if !candidates.iter().any(|entry| entry.ordinal == row.ordinal) {
                candidates.push(row);
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Verdict::NotGuarded);
    }
    // The two-level return shape has one canonical entry block that holds both the outer body and
    // the inner try/finally. Prove it before the single-row copy loop can report only its first
    // catch-all refusal; a near miss continues through the existing candidate logic unchanged.
    if FINALLY.admits(profile)
        && facts.handlers.len() == 4
        && facts
            .handlers
            .iter()
            .all(|row| row.catch_type_index.is_none())
        && let Some(plan) = prove_nested_return_finally(facts, current)?
    {
        return Ok(Verdict::Claimed(Box::new(plan)));
    }
    if FINALLY.admits(profile)
        && let Some(plan) = prove_exception_only_finally(facts, current)?
    {
        return Ok(Verdict::Claimed(Box::new(plan)));
    }
    // A catch-all copy is only a candidate. Claim it after the complete certificate and the
    // straight-body presentation gate both pass; otherwise preserve the original refusal — unless
    // the row is the inner explicit `finally` of a `try (…)` body, which the header's own levels
    // below prove in their body context. The deferral keeps the first failing copy's refusal for
    // the shapes no level claims, so every presentation this rule does not make keeps the code it
    // had.
    let mut deferred_finally: Option<Cause> = None;
    for row in &candidates {
        if let Some(at) = finally_copy(facts, row) {
            // The lead the protected range follows admits the shape's own readings, one of
            // three: no statement at all, a completed field assignment, or — this slice — the
            // two-instruction `aconst_null; astore s` a null-initialised local writes. The
            // answer is read before the proof because the null local is the one lead whose
            // cleanup copies may read a local at all — the slot it initialises — so it shapes
            // the copy grammar the proof admits ([`completed_null_local_lead`]).
            let null_lead = facts
                .previous_bci(row.start_bci)
                .filter(|before| *before >= start)
                .and_then(|before| completed_null_local_lead(facts, before, start, row.start_bci));
            let proof = if FINALLY.admits(profile) {
                match prove_conditional_return_finally(facts, row)? {
                    Some(proof) => Some(proof),
                    None => prove_finally_copy(facts, row, null_lead.is_some())?,
                }
            } else {
                None
            };
            let Some(proof) = proof else {
                if deferred_finally.is_none() {
                    deferred_finally = Some((Unproven::FinallyCopy, at));
                }
                break;
            };
            if proof.row_ordinal != row.ordinal
                || start > proof.protected.0
                || proof.protected.0 >= end
                || (start != proof.protected.0
                    && null_lead.is_none()
                    && !facts.previous_bci(proof.protected.0).is_some_and(|before| {
                        completed_field_assignment(facts, before, start, proof.protected.0)
                            && single_statement(facts, (start, proof.protected.0), before)
                    }))
                || !facts.statement_free((start, proof.protected.0))
                || !facts.bcis((start, proof.protected.0)).iter().all(|bci| {
                    facts.block_of(*bci) == Some(current) && facts.covering(*bci).is_empty()
                })
            {
                return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
            }
            // The null lead's slot identity: both copies' call arguments are the lead slot's own
            // merged value flow, and the lead and the body's assignments are the slot's only
            // definitions. A shape that reads anything else keeps the refusal above.
            if let Some(slot) = null_lead
                && !null_lead_copies_read_the_lead(facts, &proof, start, slot)?
            {
                return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
            }
            let structured = !facts.statement_free(proof.protected);
            let return_end = facts.span_end(proof.saved_return.1);
            let handler_end = facts.span_end(proof.primary.2);
            let mut pieces = vec![
                (start, proof.protected.0),
                proof.protected,
                proof.normal_cleanup,
                (proof.normal_cleanup.1, return_end),
                (proof.primary.0, proof.handler_cleanup.0),
                proof.handler_cleanup,
                (proof.handler_cleanup.1, handler_end),
            ];
            let mut guard_end = handler_end;
            if let Some(fallthrough) = &proof.fallthrough {
                pieces.push(fallthrough.cleanup);
                pieces.push((fallthrough.cleanup.1, facts.span_end(fallthrough.transfer)));
                match &fallthrough.continuation {
                    Continuation::Tail { span } => {
                        pieces.push(*span);
                        guard_end = guard_end.max(span.1);
                    }
                    Continuation::Block(_) => {
                        return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
                    }
                }
            }
            if explained(facts, start, guard_end, &pieces).is_ok()
                && proof.owned.iter().all(|block| {
                    facts.in_block(block).iter().all(|instruction| {
                        let bci = instruction.bci();
                        start <= bci
                            && bci < guard_end
                            && pieces.iter().any(|piece| piece.0 <= bci && bci < piece.1)
                    })
                })
            {
                return Ok(Verdict::Claimed(Box::new(Plan {
                    shape: Shape::Finally {
                        cleanup: proof.normal_cleanup,
                        completion: FinallyCompletion::SavedReturn {
                            save: proof.saved_return.0,
                            returns: proof.saved_return.1,
                        },
                        row_ordinal: proof.row_ordinal,
                        structured,
                    },
                    lead: (start, proof.protected.0),
                    body: proof.protected,
                    owned: proof.owned,
                    join: proof.join,
                    enclosing: None,
                    finally_fallthrough: proof.fallthrough,
                    nested_finally: None,
                    facts: proof.origins,
                })));
            }
            return Ok(Verdict::refused(None, Unproven::FinallyCopy, at));
        }
    }
    // The candidates, narrowest range first: the narrowest is the shape's own innermost row, and a
    // wider one is what an enclosing construct would be. The first that proves wins; when none does,
    // the narrowest candidate's own failure is the one reported, because it is the one about *this*
    // shape.
    let mut ordered = candidates.clone();
    ordered.sort_by_key(|row| (row.end_bci.saturating_sub(row.start_bci), row.start_bci));
    let mut failure: Option<Cause> = None;
    let mut header = false;
    for row in ordered {
        // A row whose protected range no instruction precedes protects no initialisation: a header
        // declares a resource the statement *before* the range filled, and with no instruction there
        // at all there is nothing the range's own start could be the end of. Such a row is a
        // `catch` — or a `finally` — and not a resource of this shape, so it is not examined as one.
        //
        // [`initialisation`] refuses both this and a resource whose store is not one statement under
        // the same `ResourceInit`; the difference is that here there is no store *at all*, which is
        // the one case that is not a resource header a rule could have read. A row whose range a
        // *store* precedes keeps the refusal it has today, except where the skip below reads the
        // store as the completed statement the range's own start follows and hands the row to
        // [`catches`].
        //
        // The instruction before the range answers the same question from the other side: it is
        // where a header's own initialisation *ends*, and an ordinary assignment — a store of a
        // value no `new` and no invocation produced — means the `try` after `int x = 1;` is a
        // `try`/`catch` rather than a header `initialisation` could read
        // ([`initialises_resource`]). A store filled by `new Res()` or by a call keeps the row
        // examined wherever a proof of this shape could own it: a `try`-with-resources this build
        // cannot prove keeps degrading as one, and the one row the skip below spells as a user
        // `catch` is the one no proof of this shape could have claimed.
        //
        // The third value a header's own store can hold is a **local**: `try (r)` is Java 9 syntax,
        // and javac keeps the variable's value in a local of its own before the protected range
        // (`aload r; astore copy`), so the store the range follows reads another slot
        // ([`copied_local`]). That row is this rule's own shape too — the header writes
        // `try (T copy = r)`, the declaration [`initialisation`] already reads — but the reading is
        // claimed only when the **whole** proof succeeds: an ordinary `r = other; try { … }
        // catch (E e) { … }` compiles to the same store, and a copy this rule cannot prove must stay
        // the `catch` its own table names rather than becoming a `try`-with-resources refusal.
        //
        // So the questions are one — "is what precedes this range a resource's own initialisation?" —
        // and a row answers *no* where no instruction precedes it in this block, where the statement
        // before it is no store at all *and a statement boundary stands where the range begins*,
        // where an ordinary assignment precedes it, and where a completed local store precedes a row
        // whose handler closes no resource. None of these
        // rows is examined as a resource, and when every candidate answers no the shape is not this
        // rule's at all.
        let Some(before) = facts
            .previous_bci(row.start_bci)
            .filter(|before| *before >= start)
        else {
            continue;
        };
        // A store that binds a `catch` clause's parameter writes the reference its handler was
        // **entered** with ([`handler_binding`]), and no resource's initialisation does that. A row
        // whose range begins after such a store is the clause's own body — the nested `try` of
        // `nested(I)I`, whose range `[8, 10)` follows the outer clause's `astore_1` at BCI 7 — so it
        // is not examined as a header this rule could state: it is left to [`catches`].
        //
        // The row is skipped rather than refused, because what precedes the range is read here and
        // is no initialisation at all: the conservative refusal below is for a store whose statement
        // could not be read, and this is one whose statement is the handler's own entry.
        if matches!(facts.op(before), Some(Operation::Store { .. }))
            && handler_binding(facts, before)
        {
            continue;
        }
        if row.catch_type_index.is_some()
            && completed_field_assignment(facts, before, start, row.start_bci)
        {
            continue;
        }
        // A **completed local store** before a named row is the same question's next answer: the
        // store is a statement of its own — `r = open();`, `b = new StringBuilder();` — and a range
        // that begins at the boundary it ends at protects what the statements *after* it run, not
        // the store itself ([`statement_boundary`]). No header of this shape reads such a row: a
        // header's own store is the range's immediate neighbour, read only where the whole proof
        // succeeds, so the row a plain initialisation statement precedes is the `catch` its own
        // table names — left to [`catches`], exactly like the rows above.
        //
        // The reading is the run [`single_statement`] grows backwards from the store, the same
        // reading [`initialises_resource`] takes of a header's own initialisation — and a store
        // whose run cannot be read at all is no answer's evidence, by that rule's own conservatism:
        // a statement this walk cannot read keeps the examination whose proof refuses below.
        //
        // The row cannot be a `try`-with-resources lowering's own row either, which is what keeps
        // every proved resource on its current path. Where a user `catch` wraps the whole
        // statement, the compiler starts that row **before** the initialisation it covers —
        // `twrNamed`'s `IllegalStateException` row spans `[0, 36)` over the `new C4()` its body
        // allocates — so the instruction before it is never the completed store the range follows.
        // And the lowering's own rows carry the resource in both their neighbours: the code at a
        // row's own end is the slot's **normal close** ([`normal_close`]), and the handler its row
        // reaches runs the close/suppress/rethrow sequence ([`closes_something`]) — the same fact
        // the outward chain below reads. A named row whose end closes nothing and whose handler
        // closes nothing is therefore no level of the lowering, and a row one completed store
        // precedes cannot be its outer wrapper either: handing it to [`catches`] takes no row a
        // proof of this shape could own.
        //
        // The answer keeps its conditions. A catch-all row — no type at all — is not this answer's:
        // the degradation a store prefix meets today is exactly that row's refusal, and it stays.
        // A range whose start lands inside the store's own statement — the row splitting a `new`
        // expression in two — stands on no boundary, and keeps the examination whose proof refuses
        // below. And a row that carries either close of its own keeps the examination: whether the
        // shape is the lowering's own — its closes damaged or not — is the proof's question, not
        // this answer's.
        if let Some(Operation::Store { slot }) = facts.op(before)
            && row.catch_type_index.is_some()
            && facts
                .previous_bci(before)
                .filter(|previous| *previous >= start)
                .is_some_and(|previous| {
                    single_statement(facts, (previous, facts.span_end(before)), before)
                })
            && normal_close(facts, row.end_bci, *slot).is_none()
            && !facts.closes_something(row)
            && statement_boundary(facts, before, row.start_bci)
        {
            continue;
        }
        // A statement that is no store at all — a void call, a field write, anything that ends a
        // statement of its own — is no resource's initialisation either: nothing it leaves behind
        // is a value a header could declare, and [`initialisation`] reads a store. A row whose
        // range follows such a statement is the `catch` its own table names — the nested `try` of
        // `helper(); try { … } catch (E e) { … }` — so it is not examined as a header this rule
        // could state: it is left to [`catches`], exactly like the rows above.
        //
        // The row is skipped rather than refused, because what precedes the range is read here and
        // is no initialisation at all. A resource header a compiler writes keeps its own store
        // immediately before the range it declares — `try (R r = open())` and Java 9's `try (r)`
        // both store the variable the range reads — so no provable header of this shape answers no
        // here, and a `try` whose header this build cannot state keeps degrading as one.
        //
        // The skip is answered only where the row's range begins at a **statement boundary**:
        // the instruction before the range is one that *ends* a source statement — a `void`
        // invocation (`helper();`), a field write (`field = 7;`, the statement
        // [`completed_field_assignment`] reads), a return — and the statement it ends completed
        // exactly there, the way a compiler lays one statement out before the next
        // ([`statement_boundary`]). Those are the clause boundaries a source statement owns: the
        // `try` after `helper();`, the `catch` and `finally` clauses of the statement whose body
        // returned. A range that begins anywhere else — inside an expression (the old-value
        // update whose `dup2` the row covers), past a branch or a monitor enter (the ranges of a
        // `synchronized` statement's own body and cleanup), or over a store the row widened into
        // — is no clause a source statement could own, so the row keeps the examination whose
        // proof refuses below, the same answer it held before this question was asked.
        if !matches!(facts.op(before), Some(Operation::Store { .. }))
            && statement_ends(facts, before)
            && statement_boundary(facts, before, row.start_bci)
        {
            continue;
        }
        // A catch-all row over a range a blank primary copy leads is the level of the **older**
        // lowering of this same statement, which JDK 9 replaced ([`twr_lead`]). It is read before
        // the null-resource reading below, because the two disagree about what the store before the
        // range means: here the range follows the compiler's own `aconst_null; astore p` statement
        // rather than the resource's, and the resource's own store is read behind it. A shape the
        // older lowering does not have keeps the judgement it has today — this is a reading added
        // beside the others, never a widening of one — and a stop still stops the run.
        if row.catch_type_index.is_none() {
            match twr_lead(facts, profile, current, row)? {
                LeadReading::Claimed(plan) => return Ok(Verdict::Claimed(plan)),
                LeadReading::Refused(cause) => {
                    return Ok(Verdict::refused(Some(&TWR), cause.0, cause.1));
                }
                LeadReading::NotThisShape => {}
            }
        }
        // A direct null literal is not enough to call an ordinary `try` a resource header. Admit it
        // to the existing full proof only when both paths already have the close contour of a
        // nullable resource: the normal close group and the exceptional handler's guarded close.
        // The close handler's suppression and rethrow are deliberately left to `twr`, so a damaged
        // suppression remains a refusal with this rule's source instead of silently becoming a
        // user catch.
        let null_resource = initialisation(facts, row.start_bci, start)
            .ok()
            .filter(|(init, slot)| exact_null_initializer(facts, *init, *slot));
        if let Some((_, slot)) = null_resource {
            if !null_resource_close_outline(facts, row, slot) {
                continue;
            }
            header = true;
        }
        // The copy `javac` makes of the variable a header names, when the store before the range is
        // one: the slot its load read. `None` for every other store — including one this rule claims
        // under [`initialises_resource`], which keeps today's refusal when the rest of the shape
        // fails to prove.
        let mut copy: Option<u16> = None;
        if null_resource.is_none()
            && matches!(facts.op(before), Some(Operation::Store { .. }))
            && !initialises_resource(facts, before, start)
        {
            let Some(loaded) = copied_local(facts, before, start) else {
                continue;
            };
            // The body must not store the original slot again: the header declares the copy, and a
            // body that wrote the name the header reads would present a resource the bytecode's own
            // value flow does not have.
            if facts.bcis((row.start_bci, row.end_bci)).into_iter().any(
                |bci| matches!(facts.op(bci), Some(Operation::Store { slot }) if *slot == loaded),
            ) {
                continue;
            }
            copy = Some(loaded);
        }
        if copy.is_none() {
            header = true;
        }
        facts.charge(row.start_bci)?;
        match twr(facts, profile, current, row) {
            Ok(plan) => return Ok(Verdict::Claimed(Box::new(plan))),
            // A copy the rest of the shape does not prove is no header of this rule: the row is read
            // as the `catch` its own table names, exactly as one after an ordinary assignment is.
            Err(TwrFailure::Stop(reason)) => return Err(reason),
            Err(TwrFailure::Proof(_)) if copy.is_some() => continue,
            Err(TwrFailure::Proof(cause)) => {
                if failure.is_none() {
                    failure = Some(cause);
                }
            }
        }
    }
    // Every candidate was a row no instruction precedes, or one an ordinary assignment precedes: no
    // initialisation of this block's own run is what a header would be read from, so nothing of the
    // shape's own is here. The walk states its own reason for the edge it cannot leave and no `try`
    // header is claimed — which is what lets the rows that name `catch` types be read as clauses.
    // A deferred finally-copy candidate keeps its own refusal: the row was examined as this rule's
    // shape even where no level of a header claimed it, and the rule that states it stays the one
    // that stated it before.
    if !header && deferred_finally.is_none() {
        return Ok(Verdict::NotGuarded);
    }
    let deferred = deferred_finally.is_some();
    let (unproven, at) = deferred_finally
        .or(failure)
        .unwrap_or((Unproven::Handler, start));
    Ok(Verdict::refused((!deferred).then_some(&TWR), unproven, at))
}

/// Validates a TWR body range `[body.0, body.1)`, returning:
/// * `Ok(Some(false))` when the body fits the straight-line statement subset;
/// * `Ok(Some(true))` when the body contains bounded single-entry internal control flow whose
///   normal exits all land at `body.1` (the start of normal close) without returning early,
///   re-entering pre-body resource initialisation, or bypassing close;
/// * `Ok(None)` when the body violates these structural invariants.
fn twr_body_admissible(
    facts: &mut Facts<'_>,
    body: (u32, u32),
) -> Result<Option<bool>, StopReason> {
    if body.0 >= body.1 {
        return Ok(None);
    }
    if facts.statement_free_with_discarded_calls(body) {
        return Ok(Some(false));
    }
    let Some(entry_block) = facts.block_of(body.0).cloned() else {
        return Ok(None);
    };
    let body_blocks = facts.blocks_in(body);
    if body_blocks.is_empty() || !body_blocks.contains(&entry_block) {
        return Ok(None);
    }
    let mut body_nodes = BTreeSet::new();
    for block in &body_blocks {
        let Some(node) = facts.view.index_of(block) else {
            return Ok(None);
        };
        body_nodes.insert(node);
    }
    for block in &body_blocks {
        facts.charge(block.bci())?;
        if block != &entry_block {
            if block.bci() < body.0 {
                return Ok(None);
            }
            let Some(node) = facts.view.index_of(block) else {
                return Ok(None);
            };
            if facts
                .view
                .predecessors(node)
                .iter()
                .any(|pred| !body_nodes.contains(pred))
            {
                return Ok(None);
            }
            if facts
                .handlers
                .iter()
                .any(|handler| handler.handler_bci == block.bci())
            {
                return Ok(None);
            }
        }
        let bcis: Vec<u32> = facts
            .in_block(block)
            .iter()
            .map(|instruction| instruction.bci())
            .filter(|bci| body.0 <= *bci && *bci < body.1)
            .collect();
        for bci in bcis {
            facts.charge(bci)?;
            match facts.op(bci) {
                Some(Operation::Return | Operation::Monitor { .. }) | None => return Ok(None),
                Some(Operation::Other) if !facts.discarded_call_pop(bci) => return Ok(None),
                _ => {}
            }
        }
        if facts.end_of(block) <= body.1 {
            for succ in facts.view.successor_ids(block) {
                if entry_block.bci() < body.0 && succ == entry_block {
                    return Ok(None);
                }
                if !body_blocks.contains(&succ) && succ.bci() != body.1 {
                    return Ok(None);
                }
            }
        }
    }
    for edge in facts.canonical.edges() {
        if body_blocks.contains(edge.from()) {
            facts.charge(edge.from().bci())?;
            if matches!(edge.kind(), CanonicalEdgeKind::Call { .. }) {
                return Ok(None);
            }
        }
    }
    Ok(Some(true))
}

/// Whether the pre-TWR lead `[lead.0, lead.1)` in `current` consists solely of unprotected
/// straight-line statements that may legally render ahead of `try (...)`.
fn valid_twr_lead(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
    lead: (u32, u32),
) -> Result<bool, StopReason> {
    if lead.0 >= lead.1 {
        return Ok(lead.0 == lead.1);
    }
    if !facts.statement_free_with_discarded_calls(lead) {
        return Ok(false);
    }
    for bci in facts.bcis(lead) {
        facts.charge(bci)?;
        if facts.block_of(bci) != Some(current) || !facts.covering(bci).is_empty() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One proved `try`-with-resources, from the shape's innermost row outwards.
pub(super) fn twr<'a>(
    facts: &mut Facts<'a>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    innermost: &'a ExceptionHandlerFact,
) -> Result<Plan, TwrFailure> {
    let start = current.bci();
    if !TWR.admits(profile) {
        return Err((Unproven::Profile, start).into());
    }
    // The levels, outward from the innermost row: each one is a row whose declared range strictly
    // contains the level inside it and whose handler closes a resource.
    let mut chain: Vec<&ExceptionHandlerFact> = vec![innermost];
    loop {
        let inner = *chain.last().expect("the chain holds the innermost row");
        let outer = facts
            .handlers
            .iter()
            .filter(|row| {
                !chain.iter().any(|entry| entry.ordinal == row.ordinal)
                    && row.start_bci <= inner.start_bci
                    && row.end_bci >= inner.end_bci
                    && (row.start_bci < inner.start_bci || row.end_bci > inner.end_bci)
                    // Only a row whose handler closes something can be a level of this header. A
                    // `catch` a compiler wraps the whole statement in contains the level's range
                    // too, and it is exactly the row this rule must *not* absorb: it is the one the
                    // unexplained-row check refuses the shape over.
                    && facts.closes_something(row)
            })
            .min_by_key(|row| (row.end_bci.saturating_sub(row.start_bci), row.start_bci));
        match outer {
            Some(row) => chain.push(row),
            None => break,
        }
    }
    chain.reverse();
    let mut resources: Vec<Resource> = Vec::with_capacity(chain.len());
    let mut handlers: Vec<CloseHandler> = Vec::with_capacity(chain.len());
    let mut floor = start;
    for (index, row) in chain.iter().enumerate() {
        if index > 0 {
            floor = chain[index - 1].start_bci;
        }
        let (init, slot) = initialisation(facts, row.start_bci, floor)?;
        if resources.iter().any(|resource| resource.slot == slot) {
            return Err((Unproven::ResourceSlot, init.0).into());
        }
        let handler = close_handler(facts, row, slot)?;
        resources.push(Resource {
            slot,
            init,
            close_bci: 0,
            exceptional_close_bci: handler.close_bci,
        });
        handlers.push(handler);
    }
    let innermost_level = *chain.last().expect("the chain holds the innermost row");
    let innermost_handler = handlers.last().expect("one handler per level");
    // The explicit inner `finally` the body holds, when it holds one: read before the body, so
    // the plain inner `try`'s own protected range **is** the body this statement presents.
    let inner = inner_finally_parts(facts, &chain, &resources)?;
    let body = match &inner {
        Some(parts) if parts.split == chain.len() => (parts.row.start_bci, parts.row.end_bci),
        _ => (innermost_level.start_bci, innermost_level.end_bci),
    };
    let Some(structured_body) = twr_body_admissible(facts, body)? else {
        return Err((Unproven::Body, body.0).into());
    };
    if structured_body && inner.is_some() {
        return Err((Unproven::Body, body.0).into());
    }
    // The normal path closes the resources in the reverse order of the header: the chain is matched
    // against the declarations from the last one back, and a chain that closes them in any other
    // order (or misses one) is refused. This is what makes the order the header writes the order the
    // bytecode ran. An inner explicit `finally` interposes exactly once — after the inner
    // statement's own closes complete, before the enclosing statement's next one — and its copy
    // has to rejoin that chain where the copy's exit lands.
    let mut at = body.1;
    let mut closes = vec![0u32; resources.len()];
    let mut close_starts = vec![0u32; resources.len()];
    let mut pieces: Vec<(u32, u32)> = Vec::new();
    let mut placed: Option<(PlacedFinally, usize)> = None;
    if let Some(parts) = &inner
        && parts.split == resources.len()
    {
        let copy = place_inner_finally(facts, parts, at)?;
        at = copy.continuation;
        placed = Some((copy, parts.split));
    }
    for (position, resource) in resources.iter().enumerate().rev() {
        close_starts[position] = at;
        let Some((close_at, next)) = normal_close(facts, at, resource.slot) else {
            return Err((Unproven::CloseOrder, at).into());
        };
        closes[position] = close_at;
        pieces.push((at, next));
        at = next;
        if let Some(parts) = &inner
            && position == parts.split
        {
            let copy = place_inner_finally(facts, parts, at)?;
            at = copy.continuation;
            placed = Some((copy, parts.split));
        }
    }
    // A level's main row ends at the first instruction of that resource's normal close group. Prove
    // the close chain first: the endpoint is meaningful only after that group has been tied to this
    // resource.
    for (index, row) in chain.iter().enumerate() {
        if row.end_bci != close_starts[index] {
            return Err((Unproven::RangeEnd, row.end_bci).into());
        }
    }
    for (index, resource) in resources.iter_mut().enumerate() {
        resource.close_bci = closes[index];
    }
    let normal_cleanup = pieces.clone();
    // The `finally` clause the statement itself carries, when it carries one: the whole
    // construct's catch-all row, anchored where the close chain landed — the row's own range
    // spans the statement from its first resource's initialisation to exactly there, and the
    // copy pair follows the chain. Placed before the return tail, so the saved value's own
    // load/return pair — which the lowering writes after the copy — proves where the run
    // actually continues.
    let trailing = trailing_finally_parts(facts, &chain, &resources, at)?;
    let mut placed_trailing: Option<(PlacedFinally, TrailingFinallyParts<'_>)> = None;
    if let Some(parts) = trailing {
        let placed_finally = place_finally_copy(facts, parts.row.end_bci, &parts.shape)?;
        at = placed_finally.continuation;
        placed_trailing = Some((placed_finally, parts));
    }
    let return_tail = twr_return_tail(facts, body, at)?;
    let claimed_end = return_tail
        .as_ref()
        .map(|(_, return_bci, _)| facts.span_end(*return_bci))
        .unwrap_or(at);
    let mut rows: Vec<u32> = chain.iter().map(|row| row.ordinal).collect();
    for handler in &handlers {
        rows.push(handler.guard.ordinal);
    }
    // Each enclosing resource must protect the complete exceptional cleanup of the level inside
    // it. Some javac layouts do that with the parent's main row. Others end the main row at its
    // own normal close, and add one exact companion row for the child's handler. Read that row
    // only when its protected range, catch type, and target all match the parent row; unexplained
    // overlaps and extra rows remain for the rejection below.
    let mut companions: Vec<ExceptionHandlerFact> = Vec::new();
    for index in 0..chain.len().saturating_sub(1) {
        let parent = chain[index];
        let child_handler = handlers[index + 1].span;
        if parent.start_bci <= child_handler.0 && parent.end_bci >= child_handler.1 {
            continue;
        }
        let parent_catch = parent.catch_type_index;
        let parent_handler = parent.handler_bci;
        let mut exact = Vec::new();
        for candidate_index in 0..facts.handlers.len() {
            let candidate = facts.handlers[candidate_index].clone();
            facts.charge(candidate.start_bci)?;
            if candidate.start_bci == child_handler.0
                && candidate.end_bci == child_handler.1
                && candidate.catch_type_index == parent_catch
                && candidate.handler_bci == parent_handler
                && !rows.contains(&candidate.ordinal)
            {
                exact.push(candidate);
            }
        }
        let [companion] = exact.as_slice() else {
            return Err((Unproven::RangeEnd, child_handler.0).into());
        };
        companions.push(companion.clone());
        rows.push(companion.ordinal);
    }
    // The placed inner finally's own rows and exceptional copy: the copy's handler runs after its
    // normal twin starts and never overlaps the enclosing statement's own close chain or tail,
    // every instruction it holds is protected by a row this proof owns — its own two, the
    // enclosing level's, or the exact companion that routes the copy's own exception into that
    // level's handler — and its span is a piece of the statement like any close group's is.
    let mut inner_finally: Option<Box<InnerTwrFinally>> = None;
    if let Some((placed, split)) = &placed
        && let Some(parts) = &inner
    {
        let handler_span = (parts.shape.entry.bci(), facts.span_end(parts.shape.rethrow));
        let entry = handler_span.0;
        let rethrow_end = handler_span.1;
        for bci in facts.bcis(handler_span) {
            facts.charge(bci)?;
        }
        if entry < placed.copy.0
            || rethrow_end <= entry
            || (entry < at && rethrow_end > placed.continuation)
        {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        rows.push(parts.row.ordinal);
        if let Some(self_row) = parts.self_row {
            rows.push(self_row.ordinal);
        }
        // An instruction of the copy no owned row protects is the companion's to explain: the
        // layout whose normal completion returns leaves the enclosing level's own row short of
        // the copy, and javac adds one exact row for it.
        let enclosing = chain[split.saturating_sub(1)];
        let mut companion_ordinal = None;
        let uncovered = facts.bcis(handler_span).into_iter().any(|bci| {
            facts
                .covering(bci)
                .iter()
                .any(|other| !rows.contains(&other.ordinal))
        });
        if uncovered {
            let mut exact = Vec::new();
            for candidate in facts.handlers {
                facts.charge(candidate.start_bci)?;
                if candidate.start_bci == entry
                    && candidate.end_bci == rethrow_end
                    && candidate.catch_type_index == enclosing.catch_type_index
                    && candidate.handler_bci == enclosing.handler_bci
                    && !rows.contains(&candidate.ordinal)
                {
                    exact.push(candidate.ordinal);
                }
            }
            let [companion] = exact.as_slice() else {
                return Err((Unproven::FinallyCopy, entry).into());
            };
            rows.push(*companion);
            if facts.bcis(handler_span).into_iter().any(|bci| {
                facts
                    .covering(bci)
                    .iter()
                    .any(|other| !rows.contains(&other.ordinal))
            }) {
                return Err((Unproven::FinallyCopy, entry).into());
            }
            companion_ordinal = Some(*companion);
        }
        pieces.push(placed.copy);
        pieces.push(handler_span);
        inner_finally = Some(Box::new(InnerTwrFinally {
            split: *split,
            row_ordinal: parts.row.ordinal,
            self_row_ordinal: parts.self_row.map(|row| row.ordinal),
            companion_ordinal,
            normal_cleanup: placed.copy,
            handler_cleanup: handler_span,
        }));
    }
    // The trailing finally's own rows and copies. The whole construct's catch-all row owns the
    // clause; every other row that reaches the same handler is one of the splits javac writes
    // around it — the handler's self-protection over its binding store, the protection of a close
    // handler the main row's range does not reach — and each is claimed only where its whole range
    // lies inside the statement's own machinery: the close handlers, their guard rows, the close
    // chain, the header's initialisations and the guarded body. A row that reaches past that —
    // into the copies' own code, or the continuation the statement hands the run to — is a table
    // this certificate does not read as the clause, and the shape keeps its refusal. The
    // exceptional copy itself runs after its normal twin starts and never spans the run's own
    // continuation, and no row of the statement's own lowering may overlap the code either copy
    // repeats: the resources are closed before the clause runs, and the compiler's own rows
    // protect none of the copies' mid statements.
    let mut trailing_finally: Option<Box<TrailingTwrFinally>> = None;
    if let Some((placed_finally, parts)) = &placed_trailing {
        let handler_span = (parts.shape.entry.bci(), facts.span_end(parts.shape.rethrow));
        let entry = handler_span.0;
        let rethrow_end = handler_span.1;
        for bci in facts.bcis(handler_span) {
            facts.charge(bci)?;
        }
        if entry < placed_finally.copy.0 || rethrow_end <= entry {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        if entry < at && rethrow_end > placed_finally.continuation {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        let binding_end = facts.span_end(parts.shape.primary_store);
        let mut machinery_spans = pieces.clone();
        machinery_spans.push(body);
        machinery_spans.extend(resources.iter().map(|resource| resource.init()));
        for handler in handlers.iter() {
            machinery_spans.push(handler.span);
            machinery_spans.push((handler.guard.start_bci, handler.guard.end_bci));
        }
        let mut machinery = BTreeSet::new();
        for span in machinery_spans {
            machinery.extend(facts.bcis(span));
        }
        machinery.insert(parts.shape.primary_store);
        for other in facts.handlers {
            if other.ordinal == parts.row.ordinal || other.handler_bci != parts.row.handler_bci {
                continue;
            }
            facts.charge(other.start_bci)?;
            if other.catch_type_index.is_some()
                || !facts
                    .bcis((other.start_bci, other.end_bci))
                    .into_iter()
                    .all(|bci| machinery.contains(&bci))
            {
                return Err((Unproven::FinallyCopy, entry).into());
            }
            rows.push(other.ordinal);
        }
        let overlapped = chain
            .iter()
            .copied()
            .chain(companions.iter())
            .chain(handlers.iter().map(|handler| &handler.guard))
            .any(|row| {
                (row.start_bci < placed_finally.copy.1 && placed_finally.copy.0 < row.end_bci)
                    || (row.start_bci < rethrow_end && binding_end < row.end_bci)
            });
        if overlapped {
            return Err((Unproven::FinallyCopy, entry).into());
        }
        rows.push(parts.row.ordinal);
        pieces.push(placed_finally.copy);
        pieces.push(handler_span);
        trailing_finally = Some(Box::new(TrailingTwrFinally {
            row_ordinal: parts.row.ordinal,
            normal_cleanup: placed_finally.copy,
            handler_cleanup: handler_span,
        }));
    }
    // The join is where the run continues after the statement. `javac` writes a `goto` there
    // whenever the statement is followed by code of its own method — the target is then a block —
    // and a statement whose normal path ends the method (`try (…) { return …; }`) has no code to
    // continue at all: the row itself ends where the close chain does.
    //
    // A third layout exists: the continuation stays **inside** a block the statement already
    // claimed, because the canonical graph fused the last close group with its single-predecessor
    // continuation (no other run enters it, and the group's own block carries no exception edge).
    // The walk cannot continue at an instruction, so the statement renders the continuation's own
    // statements after itself — admitted only where that fused block ends the method and every
    // instruction from the continuation on is one the builder writes: ordinary statements closed
    // by the method's own `return`. Anything else — a continuation that branches onward, or one
    // inside the statement's *own* first block, whose tail the walk has never been able to place —
    // keeps the refusal below.
    let mut trail: Option<(u32, u32)> = None;
    let join = if return_tail.is_some() {
        None
    } else if let Some(block) = facts.block_at(at) {
        Some(block)
    } else if let Some(block) = facts
        .block_of(at)
        .filter(|block| at > block.bci() && **block != *current)
    {
        let end = facts.end_of(block);
        let presentable = facts.bcis((at, end)).into_iter().all(|bci| {
            facts.statement_carried(bci) || matches!(facts.op(bci), Some(Operation::Return))
        });
        for bci in facts.bcis((at, end)) {
            facts.charge(bci)?;
        }
        if presentable && facts.view.successor_ids(block).is_empty() && at < end {
            trail = Some((at, end));
            None
        } else {
            return Err((Unproven::Continuation, at).into());
        }
    } else {
        None
    };
    // The clause a whole-construct row presents ends where **both** paths converge: a join that is
    // one pure `goto` is the compiler's own bridge to that block, and the handler's one normal
    // successor is what the bridge reaches, not the bridge itself.
    let claimed_end = trail.map(|(_, end)| end).unwrap_or(claimed_end);
    let continuation = join.as_ref().map(|join| continuation_of(facts, join));
    let enclosure = enclosing_clauses(
        facts,
        current,
        resources
            .first()
            .map(|resource| resource.init.0)
            .unwrap_or(start),
        &rows,
        handlers[0].span.1,
        continuation.as_ref(),
    );
    // A clause beside a trailing `finally` is the three-clause form — `try (…) { … } catch (…)
    // { … } finally { … }` — whose presentation this build does not state: presenting the clause
    // would drop the clause the trailing certificate owns. The whole method keeps its refusal.
    if enclosure.is_some() && trailing_finally.is_some() {
        return Err((Unproven::FinallyCopy, at).into());
    }
    // The JVM dispatches in table order, so every clause row comes **after** the statement's own:
    // a clause row ahead of them would hand the body's exception straight to the user's `catch`,
    // past the close and the suppression. javac writes its synthetic rows first; a table that
    // does not is not this lowering.
    if let Some(enclosure) = &enclosure {
        let last_own = rows.iter().copied().max();
        for clause in &enclosure.clauses {
            facts.charge(clause.start_bci)?;
            if last_own.is_some_and(|last_own| clause.ordinal < last_own) {
                return Err((Unproven::Unexplained, clause.start_bci).into());
            }
        }
        // The clause's rows are the statement's own from here on: the cleanup's exception edges
        // into the user's handler are ones this proof explains.
        rows.extend(enclosure.clauses.iter().map(|clause| clause.ordinal));
    }
    for row in facts.handlers {
        if rows.contains(&row.ordinal) {
            continue;
        }
        let covers = facts
            .bcis((start, claimed_end))
            .into_iter()
            .any(|bci| row.start_bci <= bci && bci < row.end_bci);
        if !covers {
            continue;
        }
        let enclosed = enclosure.as_ref().is_some_and(|enclosure| {
            enclosure
                .clauses
                .iter()
                .any(|clause| clause.handler_bci == row.handler_bci)
        });
        if !enclosed {
            return Err((Unproven::Unexplained, row.start_bci).into());
        }
    }
    if return_tail.is_none() && join.is_none() && trail.is_none() && at < facts.end_of(current) {
        // The close chain runs into the rest of the statement's own block, and no block begins
        // where it continues: the instructions after the statement are those of a block this shape
        // has already claimed, and the walk can present neither them nor a place to continue at.
        // A terminal `try (…) { return …; }` is admitted only after `twr_return_tail` proves the
        // saved body value and its effect-free load/return pair. Reaching this branch means that
        // proof did not apply; treating the tail as an ordinary continuation would drop it.
        return Err((Unproven::Continuation, at).into());
    }
    // Every row that protects part of the statement's span has to be one of its own rows — or one
    // of the clauses of the `try` this statement sits inside, which the statement presents beside
    // its header. The two cases are told apart by the table's own geometry, and the geometry is
    // javac's: a `try (…) { … } catch (…) { … }` whose body falls through to the code after it emits
    // **two** user rows, because the clause has to cover the cleanup's rethrow as well as the
    // statement's own code, and neither of them spans the statement from its first instruction to
    // the end of its handler. A **single** row that does span it is also a `catch` of the source's
    // own — the one the compiler winds around the whole lowering — and the statement presents it as
    // its clause when [`enclosing_clauses`] proves the handler; what the proof cannot carry keeps
    // the refusal the unexplained-row check states.
    // Every instruction between the statement's own start and its join belongs to the shape.
    let lead = (start, resources.first().map(|r| r.init.0).unwrap_or(start));
    if lead.0 < lead.1 && valid_twr_lead(facts, current, lead)? {
        pieces.push(lead);
    }
    for resource in &resources {
        pieces.push(resource.init);
    }
    pieces.push(body);
    for handler in &handlers {
        pieces.push(handler.span);
        pieces.push((handler.guard.start_bci, handler.guard.end_bci));
    }
    if let Some((load_bci, _, _)) = return_tail.as_ref() {
        pieces.push((*load_bci, claimed_end));
    }
    if let Some(span) = trail {
        pieces.push(span);
    }
    explained(facts, start, claimed_end, &pieces)?;
    // The normal closes live in the statement's main span. Exceptional cleanup can live after the
    // return and is owned only when every instruction in each added canonical block is one of the
    // exact handler/guard instructions proved above, and every incoming/outgoing edge is explained
    // by those same exception-table rows or by another such cleanup block.
    let mut cleanup_bcis = BTreeSet::new();
    let mut cleanup_spans = normal_cleanup;
    for handler in &handlers {
        cleanup_spans.push(handler.span);
        cleanup_spans.push((handler.guard.start_bci, handler.guard.end_bci));
    }
    if let Some(finally) = inner_finally.as_ref() {
        cleanup_spans.push(finally.normal_cleanup);
        cleanup_spans.push(finally.handler_cleanup);
    }
    if let Some(finally) = trailing_finally.as_ref() {
        cleanup_spans.push(finally.normal_cleanup);
        cleanup_spans.push(finally.handler_cleanup);
    }
    for span in cleanup_spans {
        for bci in facts.bcis(span) {
            facts.charge(bci)?;
            cleanup_bcis.insert(bci);
        }
    }
    for companion in &companions {
        for bci in facts.bcis((companion.start_bci, companion.end_bci)) {
            facts.charge(bci)?;
            cleanup_bcis.insert(bci);
        }
    }
    let mut owned =
        facts.cleanup_blocks(&facts.blocks_in((start, claimed_end)), &cleanup_bcis, &rows)?;
    let mut facts_read: Vec<u32> = Vec::new();
    if let Some((load_bci, return_bci, store_bci)) = return_tail.as_ref() {
        facts_read.extend([*load_bci, *return_bci, *store_bci]);
    }
    for resource in &resources {
        facts_read.push(resource.close_bci);
        facts_read.extend(facts.bcis(resource.init));
    }
    for handler in &handlers {
        facts_read.push(handler.primary_bci);
        facts_read.push(handler.close_bci);
        facts_read.push(handler.suppression_bci);
        facts_read.push(handler.suppression_call_bci);
        facts_read.push(handler.rethrow_bci);
    }
    for companion in &companions {
        facts_read.push(companion.start_bci);
        if let Some(last) = facts.previous_bci(companion.end_bci) {
            facts_read.push(last);
        }
    }
    facts_read.extend(cleanup_bcis.iter().copied());
    let _ = innermost_handler;
    let enclosing = enclosure.and_then(|enclosure| {
        let (row, proved) = enclosure.enclosing?;
        let handler = facts.row_handler(row)?;
        let body = (row.handler_bci, facts.end_of(&handler));
        // The clause's binding store is the proof's own reading: with it in the facts, the
        // ordinary catch reader sees the row's handler as one the rule took for itself and leaves
        // the whole statement to this shape.
        facts_read.push(row.handler_bci);
        Some(Box::new(EnclosingCatch {
            row_ordinal: row.ordinal,
            catch_type: row.catch_type_index?,
            parameter: proved.parameter,
            handler,
            body,
            blocks: proved.blocks,
            continuation: continuation.clone(),
            structured: proved.structured,
        }))
    });
    facts_read.sort_unstable();
    facts_read.dedup();
    // Every block of the clause's handler is owned by the statement. A structured handler must be
    // disjoint from the TWR body/cleanup blocks so the walker never visits one block twice.
    if let Some(clause) = &enclosing {
        if clause.is_structured() && clause.blocks().iter().any(|block| owned.contains(block)) {
            return Err((Unproven::Handler, clause.handler().bci()).into());
        }
        for block in clause.blocks() {
            if !owned.contains(block) {
                owned.push(block.clone());
            }
        }
        owned.sort_by_key(CanonicalBlockId::bci);
    }
    let body_rows: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| rows.contains(&row.ordinal) && row.start_bci < body.1 && row.end_bci > start)
        .map(|row| row.ordinal)
        .collect();
    Ok(Plan {
        shape: Shape::Resources {
            resources,
            returns: return_tail.as_ref().map(|(_, return_bci, _)| *return_bci),
            cleanup: cleanup_bcis.into_iter().collect(),
            inner_finally,
            trailing_finally,
            trail,
            structured_body,
            body_rows,
        },
        lead,
        body,
        owned,
        join,
        enclosing,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    })
}

/// The blank copy of the primary exception a JDK 8 closing sequence writes for itself.
///
/// JDK 8's lowering of `try (R r = init) { body }` keeps the exception the statement is propagating
/// in a compiler local of its own, and fills that local with `null` **between** the resource's own
/// initialisation and the protected range. That pair is what makes the shape this module's other
/// readings cannot see: the instruction before a row's range is then no resource's store at all
/// ([`lead_initialisation`] reads the resource's statement *before* the pair), every close is
/// guarded twice (the resource, and this slot through [`lead_close_of_level`]), and the exception
/// the statement propagates is the value the body's own relay stored here ([`lead_relay`]) — never
/// a value a handler produced. The whole of it for `one()`:
///
/// ```text
///   0: new R; 3: dup; 4: aload_0; 5: invokespecial <init>   ┐ the resource's own initialisation
///   8: astore_1                                             ┘ (ends where the lead begins)
///   9: aconst_null                                          ┐ the lead: a five-instruction
///  10: astore_2                                             │ statement of its own
///  11: aload_1; 12: use; 15: astore_3                       ┘ the protected body [11, 16)
///  16: aload_1; 17: ifnull 46                               ┐ the normal path's close group: the
///  20: aload_2; 21: ifnull 42                               │ resource's guard, the lead's own
///  24: aload_1; 25: close; 28: goto 46                      │ guard, the suppressed close (row 0
///  31: astore 4; 33: aload_2; 34: aload 4; 36: addSuppressed │ protects 24..28) and the plain one
///  42: aload_1; 43: close; 46: aload_3; 47: areturn         ┘
///  48: astore_3; 49: aload_3; 50: astore_2; 51: aload_3; 52: athrow   the rethrow relay (row 1)
///  53: astore 5; 55: aload_1; 56: ifnull 85                 ┐ the close handler of the catch-all
///  59: aload_2; 60: ifnull 81                               │ rows (2 and 4): the same double
///  63: aload_1; 64: close; 67: goto 85                      │ guard, the suppression into the
///  70: astore 6; 72: aload_2; 73: aload 6; 75: addSuppressed │ lead, the rethrow of what it caught
///  81: aload_1; 82: close; 85: aload 5; 87: athrow          ┘
/// ```
///
/// The slot is a compiler local: no source declaration names it, no text this build presents
/// mentions it, and it is *not* one of the statement's resources. What the proof reads from it is
/// the identity of the primary: the relay stores what it caught here before rethrowing, and the
/// suppression the close handler performs folds the close's own exception into **this** local —
/// which is what makes the exceptional path the source statement's own.
struct PrimaryLead {
    /// The local the `aconst_null; astore` pair fills.
    slot: u16,
    /// The pair's own instructions, `[aconst_null, store)`.
    span: (u32, u32),
    /// The BCI of the `astore` the pair ends in.
    store: u32,
}

/// The blank primary copy JDK 8 writes immediately before a level's protected range, when it is
/// there at all.
///
/// This is the one fact that tells the older lowering's level from every other catch-all row, and
/// it is read **without** the `new@1` plan: a block that holds one is read as this lowering's own
/// (`LeadReading::Refused` when the rest of the proof falls short), never as the user `catch` its
/// table would otherwise spell ([`catches`]).
fn lead_pair(facts: &Facts<'_>, end: u32, floor: u32) -> Option<PrimaryLead> {
    let store = facts.previous_bci(end).filter(|store| *store >= floor)?;
    let Some(Operation::Store { slot: lead }) = facts.op(store) else {
        return None;
    };
    let push = facts.previous_bci(store).filter(|push| *push >= floor)?;
    exact_null_initializer(facts, (push, end), *lead).then_some(PrimaryLead {
        slot: *lead,
        span: (push, end),
        store,
    })
}

/// One resource's own initialisation, when a blank primary copy leads its protected range.
///
/// [`initialisation`] reads the instruction **immediately** before a row's range as the resource's
/// own store, which is what every javac 9+ lowering writes. JDK 8's puts exactly one statement
/// between the two — the lead [`lead_pair`] proves — so the resource's own statement is the one
/// that ends where that pair begins. The initialisation itself is read by [`initialisation`]'s own
/// reading, unchanged: nothing here weakens what that reading accepts.
fn lead_initialisation(
    facts: &Facts<'_>,
    floor: u32,
    lead: &PrimaryLead,
) -> Result<ResourceInitialisation, Cause> {
    let (init, slot) = initialisation(facts, lead.span.0, floor)?;
    if slot == lead.slot {
        return Err((Unproven::ResourceInit, lead.store));
    }
    Ok((init, slot))
}

/// One proved rethrow relay: the rows that carry the body's own exception into the close handler,
/// and the instructions between them.
struct LeadRelay<'a> {
    /// The typed row whose handler is the relay and whose range is the level's own.
    row: &'a ExceptionHandlerFact,
    /// The catch-all row that catches the relay's own `athrow` and so enters the close handler.
    catcher: &'a ExceptionHandlerFact,
    /// The relay's own instructions, from its binding store through its `athrow`.
    span: (u32, u32),
    /// The BCI of the relay's store into the lead — the primary the statement propagates.
    primary_store: u32,
    /// The BCI of the `athrow` the row above catches.
    rethrow: u32,
}

/// Proves the relay JDK 8 puts between the body's protection and the close handler.
///
/// The body's protection is split in two: a row that names a class catches the body's throw into a
/// handler that stores what it caught into the lead and **rethrows that very value** (`48: astore_3;
/// 49: aload_3; 50: astore_2; 51: aload_3; 52: athrow` above), and a catch-all row over the relay's
/// own rethrow enters the handler that closes the resource. Both are read here, and each is load
/// bearing:
///
/// * the relay's binding store must be a **handler binding** ([`handler_binding`]): the value it
///   keeps is the reference one exception edge handed the handler, not a value some instruction of
///   the body produced. Together with the two loads and the `athrow` reading that same value, this
///   is what makes the primary a caught exception.
/// * the relay's row must be the row **immediately before** the level's in the table, covering
///   exactly the level's range. The two rows are one protection split by catch type, and the table's
///   own order — the first matching row wins — is what makes a body throw reach the relay rather
///   than the close handler directly. The row is read by its **position**, not by the class it
///   names: this layer does not read catch types (`catch_type_index` is an opaque pool index here,
///   exactly as the resource's own `AutoCloseable` is a resolution fact it does not read), so what
///   is stated is the geometric fact that makes the older lowering's own table correct — the body's
///   throw meets the relay first, which is the pair javac writes — rather than a second reading of
///   the names in the table.
/// * the catch-all row over the rethrow must reach the level's own handler block, which is what
///   ties the close to that same exception rather than to a second one.
///
/// The rows naming the relay's block and the close handler are also read here, so that a second row
/// entering either block — a `catch` the compiler wrapped around the statement, or a handler shared
/// with another shape — is a refusal rather than a claim.
fn lead_relay<'a>(
    facts: &Facts<'a>,
    level: &'a ExceptionHandlerFact,
    close_handler: &CanonicalBlockId,
    lead: &PrimaryLead,
) -> Result<LeadRelay<'a>, Cause> {
    let mut relay_rows: Vec<&ExceptionHandlerFact> = facts
        .handlers
        .iter()
        .filter(|row| {
            row.ordinal + 1 == level.ordinal
                && row.start_bci == level.start_bci
                && row.end_bci == level.end_bci
                && row.catch_type_index.is_some()
        })
        .collect();
    let Some(relay_row) = (relay_rows.len() == 1).then(|| relay_rows.remove(0)) else {
        return Err((Unproven::Handler, level.start_bci));
    };
    let entry = facts
        .row_handler(relay_row)
        .ok_or((Unproven::Handler, relay_row.handler_bci))?;
    let entering: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| facts.row_handler(row).as_ref() == Some(&entry))
        .map(|row| row.ordinal)
        .collect();
    if entering != [relay_row.ordinal] {
        return Err((Unproven::Handler, entry.bci()));
    }
    let instructions = facts.in_block(&entry);
    let [binding, kept, primary, rethrown, thrown] = instructions else {
        return Err((Unproven::Handler, entry.bci()));
    };
    if !handler_binding(facts, binding.bci()) {
        return Err((Unproven::Handler, binding.bci()));
    }
    let Some(Operation::Store { slot: caught }) = facts.op(binding.bci()) else {
        return Err((Unproven::Handler, binding.bci()));
    };
    if *caught == lead.slot
        || facts.op(kept.bci()) != Some(&Operation::Load { slot: *caught })
        || facts.op(primary.bci()) != Some(&Operation::Store { slot: lead.slot })
        || facts.op(rethrown.bci()) != Some(&Operation::Load { slot: *caught })
        || facts.op(thrown.bci()) != Some(&Operation::Throw)
    {
        return Err((Unproven::Handler, binding.bci()));
    }
    // Every value the relay reads and writes here is one and the same reference: what its binding
    // store kept, what the two loads read back out of that local, what the store copied into the
    // lead, and what the `athrow` threw.
    let Some(kept_value) = written_local(binding, *caught) else {
        return Err((Unproven::Handler, binding.bci()));
    };
    let Some(loaded) = read_local(kept, *caught) else {
        return Err((Unproven::Handler, kept.bci()));
    };
    let (Some(on_stack), Some(copied)) = (written_stack(kept), read_stack(primary)) else {
        return Err((Unproven::Handler, primary.bci()));
    };
    if !facts.same(kept_value, loaded) || !facts.same(on_stack, copied) {
        return Err((Unproven::Handler, primary.bci()));
    }
    let (Some(again), Some(thrown_from_stack), Some(thrown_value)) = (
        read_local(rethrown, *caught),
        written_stack(rethrown),
        read_stack(thrown),
    ) else {
        return Err((Unproven::Handler, rethrown.bci()));
    };
    if !facts.same(again, kept_value) || !facts.same(thrown_from_stack, thrown_value) {
        return Err((Unproven::Handler, rethrown.bci()));
    }
    if !facts.view.successor_ids(&entry).is_empty() {
        return Err((Unproven::Handler, entry.bci()));
    }
    let rethrow = thrown.bci();
    let mut catchers: Vec<&ExceptionHandlerFact> = facts
        .handlers
        .iter()
        .filter(|row| {
            row.catch_type_index.is_none()
                && row.start_bci <= rethrow
                && rethrow < row.end_bci
                && facts.row_handler(row).as_ref() == Some(close_handler)
        })
        .collect();
    let Some(catcher) = (catchers.len() == 1).then(|| catchers.remove(0)) else {
        return Err((Unproven::Handler, rethrow));
    };
    let closing: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| facts.row_handler(row).as_ref() == Some(close_handler))
        .map(|row| row.ordinal)
        .collect();
    if closing != [level.ordinal, catcher.ordinal] {
        return Err((Unproven::Handler, close_handler.bci()));
    }
    Ok(LeadRelay {
        row: relay_row,
        catcher,
        span: (entry.bci(), facts.span_end(thrown.bci())),
        primary_store: primary.bci(),
        rethrow,
    })
}

/// The one value an instruction reads from one local slot, when it reads exactly one.
pub(super) fn read_local(instruction: &SsaInstruction, slot: u16) -> Option<ValueId> {
    let mut reads = instruction
        .reads()
        .iter()
        .filter(|(read, _)| *read == Slot::Local(slot));
    let (_, value) = reads.next()?;
    reads.next().is_none().then_some(*value)
}

/// The one value an instruction writes into one local slot, when it writes exactly one.
pub(super) fn written_local(instruction: &SsaInstruction, slot: u16) -> Option<ValueId> {
    let mut writes = instruction
        .writes()
        .iter()
        .filter(|(written, _)| *written == Slot::Local(slot));
    let (_, value) = writes.next()?;
    writes.next().is_none().then_some(*value)
}

/// The one value an instruction takes from the operand stack.
pub(super) fn read_stack(instruction: &SsaInstruction) -> Option<ValueId> {
    let mut reads = instruction
        .reads()
        .iter()
        .filter(|(read, _)| matches!(read, Slot::Stack(_)));
    let (_, value) = reads.next()?;
    reads.next().is_none().then_some(*value)
}

/// The one value an instruction leaves on the operand stack.
pub(super) fn written_stack(instruction: &SsaInstruction) -> Option<ValueId> {
    let mut writes = instruction
        .writes()
        .iter()
        .filter(|(written, _)| matches!(written, Slot::Stack(_)));
    let (_, value) = writes.next()?;
    writes.next().is_none().then_some(*value)
}

/// Where one level's handler closes its resource, in the **double-guarded** close group JDK 8
/// writes: the primary it kept, the suppressed close's call, and the block the run leaves through.
///
/// [`close_of_level`] reads the close group of a javac 9+ lowering, where the resource's own guard
/// is followed directly by the close. JDK 8's group puts the lead's guard between the two — the
/// close of a run whose run is *itself* exceptional must suppress its own failure, and the close of
/// one that is not must not — so the group is:
///
/// ```text
///   astore primary                              ┐ the handler's binding store
///   aload r; ifnull EXIT                        ┘ the resource's own guard
///   aload p; ifnull PLAIN       ┐ the lead's guard: no primary, nothing to suppress into
///   aload r; close; goto EXIT   │ the close a suppressed failure is recorded beside
///   PLAIN: aload r; close       ┘ the close of a run with no primary at all
///   EXIT: …
/// ```
///
/// Both arms must close the same slot and rejoin `EXIT`, and the lead's guard must test exactly the
/// lead [`PrimaryLead`] proved. Nothing else is admitted: a group whose arms do not both rejoin the
/// exit, or whose guard tests another local, keeps the refusal [`Unproven::CloseTarget`] states.
fn lead_close_of_level(
    facts: &Facts<'_>,
    entry: &CanonicalBlockId,
    slot: u16,
    lead: &PrimaryLead,
) -> Result<(u16, u32, CanonicalBlockId), Cause> {
    let head = facts.sequence(entry);
    let [
        (_, Some(Operation::Store { slot: primary })),
        (exception_bci, Some(Operation::Load { slot: loaded })),
        (
            _,
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target,
            }),
        ),
    ] = head.as_slice()
    else {
        return Err((Unproven::Handler, entry.bci()));
    };
    if *loaded != slot {
        return Err((Unproven::CloseTarget, *exception_bci));
    }
    let successors = facts.view.successor_ids(entry);
    if successors.len() != 2 {
        return Err((Unproven::Handler, entry.bci()));
    }
    let exit = facts
        .block_at(*target)
        .ok_or((Unproven::Handler, entry.bci()))?;
    let Some(guard_block) = successors.iter().find(|block| **block != exit).cloned() else {
        return Err((Unproven::Handler, entry.bci()));
    };
    let guard = facts.sequence(&guard_block);
    let [
        (guard_bci, Some(Operation::Load { slot: tested })),
        (
            _,
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: plain,
            }),
        ),
    ] = guard.as_slice()
    else {
        return Err((Unproven::Handler, guard_block.bci()));
    };
    if *tested != lead.slot {
        return Err((Unproven::CloseTarget, *guard_bci));
    }
    let plain = facts
        .block_at(*plain)
        .ok_or((Unproven::Handler, guard_block.bci()))?;
    let arms = facts.view.successor_ids(&guard_block);
    if arms.len() != 2 {
        return Err((Unproven::Handler, guard_block.bci()));
    }
    let Some(close_block) = arms.iter().find(|block| **block != plain).cloned() else {
        return Err((Unproven::Handler, guard_block.bci()));
    };
    let close_bci = lead_close_arm(facts, &close_block, slot, &exit)?;
    lead_close_arm(facts, &plain, slot, &exit)?;
    Ok((*primary, close_bci, exit))
}

/// One arm of a double-guarded close group: the close call it makes, and the exit it rejoins.
fn lead_close_arm(
    facts: &Facts<'_>,
    block: &CanonicalBlockId,
    slot: u16,
    exit: &CanonicalBlockId,
) -> Result<u32, Cause> {
    let sequence = facts.sequence(block);
    let [
        (load_bci, Some(Operation::Load { slot: close_slot })),
        (call_bci, Some(Operation::Invoke(called))),
        rest @ ..,
    ] = sequence.as_slice()
    else {
        return Err((Unproven::Handler, block.bci()));
    };
    if rest.len() > 1
        || rest
            .iter()
            .any(|(_, operation)| !matches!(operation, Some(Operation::Transfer)))
    {
        return Err((Unproven::Handler, block.bci()));
    }
    if *close_slot != slot || called.name() != "close" || called.descriptor() != "()V" {
        return Err((Unproven::CloseTarget, *call_bci));
    }
    let (Some(load), Some(call)) = (facts.step(*load_bci), facts.step(*call_bci)) else {
        return Err((Unproven::Handler, block.bci()));
    };
    if !receiver_is(facts, call.instruction, load.instruction) {
        return Err((Unproven::CloseTarget, *call_bci));
    }
    if facts.view.successor_ids(block) != vec![exit.clone()] {
        return Err((Unproven::Handler, block.bci()));
    }
    Ok(*call_bci)
}

fn catches_throwable(facts: &Facts<'_>, row: &ExceptionHandlerFact) -> bool {
    row.catch_type_index.is_none_or(|index| {
        cp_class_name(facts.pool, index).is_ok_and(|name| name.0 == b"java/lang/Throwable")
    })
}

/// One level's handler in the JDK 8 shape: [`close_of_level`]'s proof for the double-guarded group,
/// with the suppression the group's protected close performs read into the **lead**.
///
/// The handler's own binding store keeps the exception it was entered with — [`handler_binding`] —
/// and the handler rethrows exactly that value. The close it performs is protected by a row of its
/// own, whose handler folds the close's failure into the lead: the primary the statement propagates
/// is the same local this level's close suppresses into, which is why the suppression is read as an
/// equality with the lead rather than with the handler's own binding slot. On the path where the
/// lead is still `null` — the body threw straight into this handler, so there is no primary yet —
/// no suppression happens at all, and the plain arm of the group closes the resource.
fn lead_close_handler(
    facts: &Facts<'_>,
    level: &ExceptionHandlerFact,
    slot: u16,
    lead: &PrimaryLead,
) -> Result<CloseHandler, Cause> {
    let entry = facts
        .row_handler(level)
        .ok_or((Unproven::Handler, level.handler_bci))?;
    if !handler_binding(facts, entry.bci()) {
        return Err((Unproven::Handler, entry.bci()));
    }
    let (primary, close_bci, exit) = lead_close_of_level(facts, &entry, slot, lead)?;
    let Some(guard) = facts.innermost(close_bci).cloned() else {
        return Err((Unproven::CloseGuard, close_bci));
    };
    if !catches_throwable(facts, &guard) {
        return Err((Unproven::CloseGuard, close_bci));
    }
    let guard_entry = facts
        .row_handler(&guard)
        .ok_or((Unproven::CloseGuard, guard.handler_bci))?;
    let (suppression_bci, suppression_call_bci) =
        lead_suppression(facts, &guard_entry, lead, &exit)?;
    let tail = facts.sequence(&exit);
    let [
        (_, Some(Operation::Load { slot: rethrown })),
        (_, Some(Operation::Throw)),
    ] = tail.as_slice()
    else {
        return Err((Unproven::Primary, exit.bci()));
    };
    if *rethrown != primary || !facts.view.successor_ids(&exit).is_empty() {
        return Err((Unproven::Primary, exit.bci()));
    }
    let last = facts
        .in_block(&exit)
        .last()
        .ok_or((Unproven::Primary, exit.bci()))?;
    Ok(CloseHandler {
        span: (entry.bci(), facts.span_end(last.bci())),
        guard,
        primary_bci: entry.bci(),
        close_bci,
        suppression_bci,
        suppression_call_bci,
        rethrow_bci: last.bci(),
    })
}

/// The suppression one close's own handler performs: `astore raised; aload lead; aload raised;
/// addSuppressed`, and then exactly the exit it rejoins.
///
/// The receiver is the **lead** — the local that holds the exception the statement is propagating —
/// and the argument is the close's own failure. A handler that suppresses into anything else, or
/// one whose run continues anywhere but the exit, is a refusal.
fn lead_suppression(
    facts: &Facts<'_>,
    entry: &CanonicalBlockId,
    lead: &PrimaryLead,
    exit: &CanonicalBlockId,
) -> Result<(u32, u32), Cause> {
    let sequence = facts.sequence(entry);
    let [
        (_, Some(Operation::Store { slot: raised })),
        (primary_bci, Some(Operation::Load { slot: suppressed })),
        (_, Some(Operation::Load { slot: argument })),
        (call_bci, Some(Operation::Invoke(suppress))),
        rest @ ..,
    ] = sequence.as_slice()
    else {
        return Err((Unproven::Suppressed, entry.bci()));
    };
    if rest.len() > 1
        || rest
            .iter()
            .any(|(_, operation)| !matches!(operation, Some(Operation::Transfer)))
    {
        return Err((Unproven::Suppressed, entry.bci()));
    }
    if *suppressed != lead.slot || *argument != *raised {
        return Err((Unproven::Suppressed, *primary_bci));
    }
    if suppress.name() != "addSuppressed" || suppress.descriptor() != "(Ljava/lang/Throwable;)V" {
        return Err((Unproven::Suppressed, *call_bci));
    }
    if facts.view.successor_ids(entry) != vec![exit.clone()] {
        return Err((Unproven::Suppressed, entry.bci()));
    }
    Ok((*primary_bci, *call_bci))
}

/// The normal path's close group in the JDK 8 shape: `aload r; ifnull L; aload p; ifnull L2; aload r;
/// close; goto L; L2: aload r; close`, with `L` the block the run continues at.
///
/// [`normal_close`] reads the same group one guard shorter, and refuses as soon as the instruction
/// after the resource's own `ifnull` is a load of anything but the resource. JDK 8 always writes
/// that second load — the lead's own guard — so the group's close is one branch deeper. Both arms
/// close the resource and rejoin `L`, exactly as the single-guarded shape's two arms do, and the
/// continuation is `L` just the same.
fn lead_normal_close(
    facts: &Facts<'_>,
    at: u32,
    slot: u16,
    lead: &PrimaryLead,
) -> Option<(u32, u32)> {
    let first = facts.step(at)?;
    if facts.op(first.instruction.bci()) != Some(&Operation::Load { slot }) {
        return None;
    }
    let second = facts.step(facts.next_bci(at)?)?;
    let Some(Operation::Comparison {
        op: CompareOp::JumpIfNull,
        target,
    }) = facts.op(second.instruction.bci())
    else {
        return None;
    };
    let continuation = *target;
    let successors = facts.view.successor_ids(first.block);
    if successors.len() != 2 || !successors.iter().any(|block| block.bci() == continuation) {
        return None;
    }
    let third = facts.step(facts.next_bci(second.instruction.bci())?)?;
    if facts.op(third.instruction.bci()) != Some(&Operation::Load { slot: lead.slot }) {
        return None;
    }
    let fourth = facts.step(facts.next_bci(third.instruction.bci())?)?;
    let Some(Operation::Comparison {
        op: CompareOp::JumpIfNull,
        target: plain,
    }) = facts.op(fourth.instruction.bci())
    else {
        return None;
    };
    let guard_block = third.block;
    let arms = facts.view.successor_ids(guard_block);
    if arms.len() != 2 {
        return None;
    }
    let plain_block = facts.block_at(*plain)?;
    let close_block = arms.iter().find(|block| **block != plain_block).cloned()?;
    let exit = facts.block_at(continuation)?;
    let close_bci = lead_close_arm(facts, &close_block, slot, &exit).ok()?;
    lead_close_arm(facts, &plain_block, slot, &exit).ok()?;
    Some((close_bci, continuation))
}

/// Proves one JDK 8 `try`-with-resources level and builds the same [`Shape::Resources`] plan the
/// javac 9+ reading builds for the same statement.
///
/// JDK 9 rewrote the resource-close idiom: it dropped the blank primary copy, the guarded close and
/// the catch-all rows, and the module's other readings are the shape that rewrite left. This
/// function reads the older lowering instead — and only it: every fact it adds is **identically
/// false** on a javac 9+ lowering (no `aconst_null` lead, no double guard, no relay row), so a shape
/// it does not claim keeps exactly the judgement it had before. That is why it is a reading of its
/// own rather than a widening of [`twr`]: nothing it proves is read by the predicate that proves the
/// newer lowering, and vice versa.
///
/// What it requires of the level row is what the older lowering really writes, in the order the
/// proof reads it:
///
/// 1. the resource's own initialisation is the statement before the lead ([`lead_initialisation`]);
/// 2. the body's protection is a typed row whose handler is the rethrow relay, immediately before
///    the level's own catch-all row in the table ([`lead_relay`]);
/// 3. the level's handler closes the resource through the double-guarded group, suppress into the
///    lead and rethrows what it caught ([`lead_close_handler`]);
/// 4. the normal path closes the same resource through the same group ([`lead_normal_close`]), and
///    that close is protected by a row whose handler suppresses into the lead as well;
/// 5. the lead is written **exactly twice** — by the pair, and by the relay — and by nothing else in
///    any block this statement owns. Without this the normal path's second guard could be entered
///    with a live lead, and its suppression arm would swallow the close's own exception: the older
///    lowering is correct only because the lead is `null` on the normal path, and this makes that a
///    proved fact of *this* statement rather than an assumption about the compiler;
/// 6. every row over the statement's span is one of the five this shape read, and every block outside
///    its span is owned by [`Facts::cleanup_blocks`] through those rows.
fn twr_lead(
    facts: &mut Facts<'_>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    level: &ExceptionHandlerFact,
) -> Result<LeadReading, StopReason> {
    let start = current.bci();
    if !TWR.admits(profile) {
        // A profile that does not admit the statement's own output is not this lowering's reading
        // either: the rows keep every answer the other readings give them.
        return Ok(LeadReading::NotThisShape);
    }
    // The two Sites-free facts first: a blank primary copy, and the relay the body's own protection
    // runs through. Together they say the row is this lowering's level — and from there on the row
    // is read as one, whatever falls short below (`LeadReading::Refused`), never as the user `catch`
    // its table would otherwise spell. This is the same answer [`catches`] already states for the
    // newer lowering: a `try`-with-resources this build cannot prove is not spelled as a `catch`.
    let Some(lead) = lead_pair(facts, level.start_bci, start) else {
        return Ok(LeadReading::NotThisShape);
    };
    let Some(close_entry) = facts.row_handler(level) else {
        return Ok(LeadReading::NotThisShape);
    };
    let relay = match lead_relay(facts, level, &close_entry, &lead) {
        Ok(relay) => relay,
        // A blank copy and no relay: the row is no level of this lowering after all, and the other
        // readings of this rule keep the block exactly as they had it.
        Err(_) => return Ok(LeadReading::NotThisShape),
    };
    facts.charge(lead.store)?;
    facts.charge(relay.rethrow)?;
    if !catches_throwable(facts, relay.row) {
        return Ok(LeadReading::Refused((
            Unproven::Handler,
            relay.row.handler_bci,
        )));
    }
    let (init, slot) = match lead_initialisation(facts, start, &lead) {
        Ok(initialisation) => initialisation,
        Err(cause) => return Ok(LeadReading::Refused(cause)),
    };
    for bci in facts.bcis(init) {
        facts.charge(bci)?;
    }
    let handler = match lead_close_handler(facts, level, slot, &lead) {
        Ok(handler) => handler,
        Err(cause) => return Ok(LeadReading::Refused(cause)),
    };
    for bci in facts.bcis(handler.span) {
        facts.charge(bci)?;
    }
    let body = (level.start_bci, level.end_bci);
    for bci in facts.bcis(body) {
        facts.charge(bci)?;
    }
    let Some(structured_body) = twr_body_admissible(facts, body)? else {
        return Ok(LeadReading::Refused((Unproven::Body, body.0)));
    };
    let Some((close_at, at)) = lead_normal_close(facts, body.1, slot, &lead) else {
        return Ok(LeadReading::Refused((Unproven::CloseOrder, body.1)));
    };
    let mut pieces: Vec<(u32, u32)> = vec![(body.1, at)];
    // The close the normal path makes is protected by a row of its own too — the same suppression,
    // read on the normal path: a close that fails there folds its failure into the lead and the run
    // continues, exactly as the exceptional path's does.
    let Some(normal_guard) = facts.innermost(close_at).cloned() else {
        return Ok(LeadReading::Refused((Unproven::CloseGuard, close_at)));
    };
    let Some(normal_entry) = facts.row_handler(&normal_guard) else {
        return Ok(LeadReading::Refused((
            Unproven::CloseGuard,
            normal_guard.handler_bci,
        )));
    };
    let Some(continuation) = facts.block_at(at) else {
        return Ok(LeadReading::Refused((Unproven::Continuation, at)));
    };
    if let Err(cause) = lead_suppression(facts, &normal_entry, &lead, &continuation) {
        return Ok(LeadReading::Refused(cause));
    }
    // The run ends the method in a value the body kept, or continues at a block of its own. A close
    // chain that runs on into the statement's own block with no block to continue at is refused by
    // [`Unproven::Continuation`], like every other reading of this rule.
    let return_tail = twr_return_tail(facts, body, at)?;
    let join = if return_tail.is_some() {
        None
    } else {
        Some(continuation)
    };
    let claimed_end = return_tail
        .as_ref()
        .map(|(_, return_bci, _)| facts.span_end(*return_bci))
        .unwrap_or(at);
    let mut rows: Vec<u32> = vec![
        level.ordinal,
        relay.row.ordinal,
        relay.catcher.ordinal,
        handler.guard.ordinal,
        normal_guard.ordinal,
    ];
    let continuation_target = join.as_ref().map(|join| continuation_of(facts, join));
    let enclosure = enclosing_clauses(
        facts,
        current,
        init.0,
        &rows,
        handler.span.1,
        continuation_target.as_ref(),
    );
    if let Some(enclosure) = &enclosure {
        let last_own = rows.iter().copied().max();
        for clause in &enclosure.clauses {
            facts.charge(clause.start_bci)?;
            if last_own.is_some_and(|last_own| clause.ordinal < last_own) {
                return Ok(LeadReading::Refused((
                    Unproven::Unexplained,
                    clause.start_bci,
                )));
            }
        }
        rows.extend(enclosure.clauses.iter().map(|clause| clause.ordinal));
    }
    for row in facts.handlers {
        if rows.contains(&row.ordinal) {
            continue;
        }
        let covers = facts
            .bcis((start, claimed_end))
            .into_iter()
            .any(|bci| row.start_bci <= bci && bci < row.end_bci);
        if !covers {
            continue;
        }
        let enclosed = enclosure.as_ref().is_some_and(|enclosure| {
            enclosure
                .clauses
                .iter()
                .any(|clause| clause.handler_bci == row.handler_bci)
        });
        if !enclosed {
            return Ok(LeadReading::Refused((Unproven::Unexplained, row.start_bci)));
        }
    }
    let lead_prefix = (start, init.0);
    if lead_prefix.0 < lead_prefix.1 && valid_twr_lead(facts, current, lead_prefix)? {
        pieces.push(lead_prefix);
    }
    pieces.extend([
        init,
        lead.span,
        body,
        handler.span,
        (handler.guard.start_bci, handler.guard.end_bci),
        relay.span,
    ]);
    if let Some((load_bci, _, _)) = return_tail.as_ref() {
        pieces.push((*load_bci, claimed_end));
    }
    if let Err(cause) = explained(facts, start, claimed_end, &pieces) {
        return Ok(LeadReading::Refused(cause));
    }
    let mut cleanup_spans: Vec<(u32, u32)> = vec![
        (body.1, at),
        handler.span,
        (handler.guard.start_bci, handler.guard.end_bci),
        relay.span,
    ];
    cleanup_spans.dedup();
    let mut cleanup_bcis: BTreeSet<u32> = BTreeSet::new();
    for span in cleanup_spans {
        for bci in facts.bcis(span) {
            facts.charge(bci)?;
            cleanup_bcis.insert(bci);
        }
    }
    let mut owned =
        match facts.cleanup_blocks(&facts.blocks_in((start, claimed_end)), &cleanup_bcis, &rows) {
            Ok(owned) => owned,
            Err(TwrFailure::Proof(cause)) => return Ok(LeadReading::Refused(cause)),
            Err(TwrFailure::Stop(reason)) => return Err(reason),
        };
    // The lead is written exactly twice, and by the two instructions the proof read: the pair that
    // blanks it and the relay's store of the primary. Check this over the TWR's own blocks before
    // merging any enclosing catch handler blocks (which may lawfully reuse the compiler slot).
    let mut written: Vec<u32> = Vec::new();
    for block in &owned {
        for instruction in facts.in_block(block) {
            facts.charge(instruction.bci())?;
            if matches!(
                facts.op(instruction.bci()),
                Some(Operation::Store { slot: written }) if *written == lead.slot
            ) {
                written.push(instruction.bci());
            }
        }
    }
    written.sort_unstable();
    if written != [lead.store, relay.primary_store] {
        return Ok(LeadReading::Refused((Unproven::ResourceSlot, lead.store)));
    }
    let mut facts_read: Vec<u32> = Vec::new();
    if let Some((load_bci, return_bci, store_bci)) = return_tail.as_ref() {
        facts_read.extend([*load_bci, *return_bci, *store_bci]);
    }
    facts_read.push(close_at);
    facts_read.extend(facts.bcis(init));
    facts_read.extend(facts.bcis(lead.span));
    facts_read.push(handler.primary_bci);
    facts_read.push(handler.close_bci);
    facts_read.push(handler.suppression_bci);
    facts_read.push(handler.suppression_call_bci);
    facts_read.push(handler.rethrow_bci);
    if let Some(last) = facts.in_block(&normal_entry).last() {
        facts_read.extend(facts.bcis((normal_entry.bci(), facts.span_end(last.bci()))));
    }
    facts_read.extend(cleanup_bcis.iter().copied());
    let enclosing = enclosure.and_then(|enclosure| {
        let (row, proved) = enclosure.enclosing?;
        let handler = facts.row_handler(row)?;
        let body = (row.handler_bci, facts.end_of(&handler));
        facts_read.push(row.handler_bci);
        Some(Box::new(EnclosingCatch {
            row_ordinal: row.ordinal,
            catch_type: row.catch_type_index?,
            parameter: proved.parameter,
            handler,
            body,
            blocks: proved.blocks,
            continuation: continuation_target.clone(),
            structured: proved.structured,
        }))
    });
    facts_read.sort_unstable();
    facts_read.dedup();
    if let Some(clause) = &enclosing {
        if clause.is_structured() && clause.blocks().iter().any(|block| owned.contains(block)) {
            return Ok(LeadReading::Refused((
                Unproven::Handler,
                clause.handler().bci(),
            )));
        }
        for block in clause.blocks() {
            if !owned.contains(block) {
                owned.push(block.clone());
            }
        }
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let body_rows: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|row| rows.contains(&row.ordinal) && row.start_bci < body.1 && row.end_bci > start)
        .map(|row| row.ordinal)
        .collect();
    Ok(LeadReading::Claimed(Box::new(Plan {
        shape: Shape::Resources {
            resources: vec![Resource {
                slot,
                init,
                close_bci: close_at,
                exceptional_close_bci: handler.close_bci,
            }],
            returns: return_tail.as_ref().map(|(_, return_bci, _)| *return_bci),
            cleanup: cleanup_bcis.into_iter().collect(),
            inner_finally: None,
            trailing_finally: None,
            trail: None,
            structured_body,
            body_rows,
        },
        lead: lead_prefix,
        body,
        owned,
        join,
        enclosing,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    })))
}

/// What reading one catch-all row as the older lowering's level concludes.
///
/// The three answers are the three states the row can be in, and the difference between the last
/// two is what keeps the older lowering out of the `catch` reading [`catches`] would otherwise
/// spell: a row that carries a blank primary copy and a rethrow relay **is** this lowering's level,
/// so a link that falls short is a refusal of *this* rule rather than an invitation to read the
/// block's rows as clauses.
enum LeadReading {
    /// No blank copy, or none of the relay: the row is the `catch` its own table names, and the
    /// other readings of this rule keep the block.
    NotThisShape,
    /// The row leads a resource lowering and one of the proof's links fell short. `Cause` states
    /// the link, so the refusal names what is missing rather than "not a `try`".
    Refused(Cause),
    /// The shape is proved.
    Claimed(Box<Plan>),
}
