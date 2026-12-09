//! Copied and shared `finally` guard proof rules (`D.1` split of `region::guard`).

use super::*;

/// The physical pieces of one `finally` copy handler: the entry block, the store that binds the
/// primary, the cleanup code both copies run, and the rethrow that ends the exceptional one.
pub(super) struct FinallyCopyShape {
    pub(super) entry: CanonicalBlockId,
    pub(super) primary_store: u32,
    pub(super) cleanup: Vec<u32>,
    pub(super) rethrow: u32,
}

/// Whether the row's handler is the `finally` copy: store the exception, run code, rethrow it — and
/// nothing anywhere in the handler that closes, suppresses or leaves a monitor.
pub(super) fn finally_copy_shape(
    facts: &Facts<'_>,
    row: &ExceptionHandlerFact,
) -> Option<FinallyCopyShape> {
    // javac emits the exceptional copy of a `finally` only for an any row. A named handler can
    // have the same store/body/load/throw shape while being an ordinary catch (including precise
    // rethrow), so its type must be checked before classifying the handler's bytecode shape.
    if row.catch_type_index.is_some() {
        return None;
    }
    let entry = facts.row_handler(row)?;
    // The copy runs straight: one block, or a chain of blocks, ending in the `athrow`.
    let mut blocks = vec![entry.clone()];
    let mut current = entry.clone();
    loop {
        let successors = facts.view.successor_ids(&current);
        match successors.as_slice() {
            [] => break,
            [next] => {
                if blocks.contains(next) {
                    return None;
                }
                blocks.push(next.clone());
                current = next.clone();
            }
            _ => return None,
        }
    }
    let mut instructions: Vec<&SsaInstruction> = Vec::new();
    for block in &blocks {
        instructions.extend(facts.in_block(block).iter());
    }
    let (first, rest) = instructions.split_first()?;
    let Some(Operation::Store { slot: primary }) = facts.op(first.bci()) else {
        return None;
    };
    let primary = *primary;
    let (last, middle) = rest.split_last()?;
    if facts.op(last.bci()) != Some(&Operation::Throw) {
        return None;
    }
    let (load, body) = middle.split_last()?;
    if facts.op(load.bci()) != Some(&Operation::Load { slot: primary }) || body.is_empty() {
        return None;
    }
    let runs_code = body.iter().any(|instruction| {
        matches!(
            facts.op(instruction.bci()),
            Some(Operation::Invoke(_))
                | Some(Operation::Field { .. })
                | Some(Operation::CheckCast { .. })
        )
    });
    if !runs_code {
        return None;
    }
    let closes = instructions
        .iter()
        .any(|instruction| match facts.op(instruction.bci()) {
            Some(Operation::Invoke(called)) => {
                called.name() == "close" || called.name() == "addSuppressed"
            }
            Some(Operation::Monitor { .. }) => true,
            _ => false,
        });
    if closes {
        return None;
    }
    Some(FinallyCopyShape {
        entry,
        primary_store: first.bci(),
        cleanup: body.iter().map(|instruction| instruction.bci()).collect(),
        rethrow: last.bci(),
    })
}

/// The entry BCI of the row's `finally`-copy handler, when the handler is one.
pub(super) fn finally_copy(facts: &Facts<'_>, row: &ExceptionHandlerFact) -> Option<u32> {
    finally_copy_shape(facts, row).map(|shape| shape.entry.bci())
}

/// The inner explicit `finally` a TWR body holds, before the close chain places it: the candidate
/// row, the split of the header's resources the inner statement owns, and the handler's own pieces.
pub(super) struct InnerFinallyParts<'a> {
    /// The catch-all row whose protected range is the inner statement's own span.
    pub(super) row: &'a ExceptionHandlerFact,
    /// How many of the TWR's resources stay with the **enclosing** statement (`chain.len()` for a
    /// plain inner `try { … } finally { … }`, which declares none of its own).
    pub(super) split: usize,
    /// The handler's copy shape: the primary's binding store, the cleanup both copies run, and
    /// the rethrow that ends the exceptional copy.
    pub(super) shape: FinallyCopyShape,
    /// The handler's self-protection row over its own binding store, when the table states one.
    pub(super) self_row: Option<&'a ExceptionHandlerFact>,
}

/// The placed inner finally: the normal copy's span and where the run continues past it.
pub(super) struct PlacedFinally {
    pub(super) copy: (u32, u32),
    pub(super) continuation: u32,
}

/// Finds the inner explicit `finally` of one TWR body: a catch-all row whose handler is a
/// `finally` copy and whose protected range begins exactly where the **inner** statement does —
/// at the first inner resource's own initialisation, or at the innermost level's protected body
/// when the inner statement declares no resource of its own — with the inner levels' whole
/// exceptional cleanup inside that range. `None` is every body without one, and the answer does
/// not by itself claim anything: [`place_inner_finally`] reads the normal copy in the close
/// chain's own context, and only a copy that proves there too reaches a plan.
pub(super) fn inner_finally_parts<'a>(
    facts: &mut Facts<'a>,
    chain: &[&'a ExceptionHandlerFact],
    resources: &[Resource],
) -> Result<Option<InnerFinallyParts<'a>>, StopReason> {
    let handlers: &'a [ExceptionHandlerFact] = facts.handlers;
    for row in handlers {
        if row.catch_type_index.is_some()
            || row.start_bci >= row.end_bci
            || chain.iter().any(|level| level.ordinal == row.ordinal)
        {
            continue;
        }
        facts.charge(row.start_bci)?;
        let Some(shape) = finally_copy_shape(facts, row) else {
            continue;
        };
        // The inner statement's own first instruction: the resource whose initialisation the
        // inner header writes, or the innermost level's protected body when the inner statement
        // is a plain `try`. A row that begins anywhere else protects something this rule does
        // not read as a statement of the body.
        let split = if let Some(position) = (1..chain.len()).find(|position| {
            resources
                .get(*position)
                .is_some_and(|resource| resource.init().0 == row.start_bci)
        }) {
            position
        } else if chain
            .last()
            .is_some_and(|level| level.start_bci == row.start_bci)
        {
            chain.len()
        } else {
            continue;
        };
        // The inner levels' own exceptional cleanup lives inside the finally's protected range:
        // an inner handler that ran past it would be a statement the `finally` did not wrap, and
        // one the enclosing proof cannot place either.
        let inner_cleanups = &chain[split..];
        let mut spans = Vec::with_capacity(inner_cleanups.len());
        for level in inner_cleanups {
            let Some(handler) = facts.row_handler(level) else {
                continue;
            };
            facts.charge(handler.bci())?;
            spans.push((handler.bci(), facts.end_of(&handler)));
        }
        if spans
            .iter()
            .any(|(entry, end)| *entry < row.start_bci || *end > row.end_bci)
        {
            continue;
        }
        // The self-protection row: at most one other row may share the copy's handler, and it
        // protects only the binding store (the TWR-inside-finally lowering emits it; a plain
        // inner `try` emits none). A wider one overlaps machinery this proof does not own — the
        // resource suppression rows among it — and the shape keeps its refusal.
        let self_rows = handlers
            .iter()
            .filter(|other| other.ordinal != row.ordinal && other.handler_bci == row.handler_bci)
            .collect::<Vec<_>>();
        let self_row = match self_rows.as_slice() {
            [] => None,
            [only] => {
                if only.catch_type_index.is_some()
                    || only.start_bci != shape.entry.bci()
                    || only.end_bci != facts.span_end(shape.primary_store)
                {
                    continue;
                }
                for bci in facts.bcis((only.start_bci, only.end_bci)) {
                    facts.charge(bci)?;
                }
                Some(*only)
            }
            _ => continue,
        };
        return Ok(Some(InnerFinallyParts {
            row,
            split,
            shape,
            self_row,
        }));
    }
    Ok(None)
}

/// Reads a `finally` copy's **normal** twin where the enclosing construct's own run reached it:
/// the code the handler's copy repeats, then the exit that rejoins that run — for the inner
/// statement the transfer that bridges to the next outer close group or falls through into it,
/// for a clause the whole statement carries the transfer that carries the run past the copy (or
/// the fall-through into what follows it). `row_end` is where the construct's own lowering ended,
/// and the copy proves only when the row's own range ends exactly there.
///
/// This is the one copy criterion both sub-certificates read: the two copies agree
/// instruction for instruction ([`cleanup_sequence`], the same equivalence the standalone
/// certificate reads) and every instruction is one the guarded body's own subset carries.
pub(super) fn place_finally_copy(
    facts: &mut Facts<'_>,
    row_end: u32,
    shape: &FinallyCopyShape,
) -> Result<PlacedFinally, TwrFailure> {
    let end = row_end;
    let mut copy: Vec<u32> = Vec::with_capacity(shape.cleanup.len());
    let mut cursor = end;
    for _ in shape.cleanup.iter() {
        facts.charge(cursor)?;
        if facts.step(cursor).is_none() {
            return Err(TwrFailure::Proof((Unproven::FinallyCopy, cursor)));
        }
        copy.push(cursor);
        cursor = facts
            .next_bci(cursor)
            .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, cursor)))?;
    }
    let expected = cleanup_sequence(facts, &shape.cleanup, false)
        .ok_or_else(|| TwrFailure::Proof((Unproven::FinallyCopy, shape.cleanup[0])))?;
    let actual = cleanup_sequence(facts, &copy, false)
        .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, copy[0])))?;
    if expected != actual
        || !copy
            .iter()
            .all(|bci| facts.statement_carried(*bci) || facts.discarded_call_pop(*bci))
    {
        return Err((Unproven::FinallyCopy, copy[0]).into());
    }
    facts.charge(cursor)?;
    // The exit: a `goto` whose own block carries the run onward — or stayed inside the block the
    // canonical graph fused with its single-predecessor continuation — or the fall-through into
    // the continuation itself.
    let transferred = matches!(facts.op(cursor), Some(Operation::Transfer));
    let continuation = if transferred {
        let transfer_end = facts.span_end(cursor);
        let block = facts
            .block_of(cursor)
            .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, cursor)))?;
        match facts.view.successor_ids(block).as_slice() {
            [only] => only.bci(),
            [] => facts
                .in_block(block)
                .iter()
                .map(|instruction| instruction.bci())
                .find(|bci| *bci >= transfer_end)
                .ok_or(TwrFailure::Proof((Unproven::FinallyCopy, cursor)))?,
            _ => return Err(TwrFailure::Proof((Unproven::FinallyCopy, cursor))),
        }
    } else {
        cursor
    };
    let copy_end = if transferred {
        facts.span_end(cursor)
    } else {
        cursor
    };
    Ok(PlacedFinally {
        copy: (end, copy_end),
        continuation,
    })
}

/// Reads the inner finally's **normal** copy where the close chain reached it: the code the
/// handler's copy repeats, then the exit that rejoins the enclosing statement's own run — the
/// transfer that bridges to the next outer close group, or the fall-through into it. `at` is
/// where the inner statement's own lowering ended, and the copy proves only when the row's own
/// range ends exactly there.
pub(super) fn place_inner_finally(
    facts: &mut Facts<'_>,
    parts: &InnerFinallyParts<'_>,
    at: u32,
) -> Result<PlacedFinally, TwrFailure> {
    place_finally_copy(facts, parts.row.end_bci, &parts.shape).and_then(|placed| {
        if at == parts.row.end_bci {
            Ok(placed)
        } else {
            Err((Unproven::FinallyCopy, at).into())
        }
    })
}

/// The `finally` clause a `try (…)` statement carries directly, before the close chain places it:
/// the whole construct's catch-all row and the handler's own copy shape. The anchor is the
/// table's own geometry — the row starts at the statement's first resource initialisation
/// (`resources[0]`, the header's own first instruction) and ends exactly where the close chain
/// landed (`at`) — which is what keeps it from the inner form: an inner finally's row starts at
/// a position **inside** the body, and a row that begins anywhere else protects something this
/// certificate does not read as the statement's own clause.
pub(super) struct TrailingFinallyParts<'a> {
    pub(super) row: &'a ExceptionHandlerFact,
    pub(super) shape: FinallyCopyShape,
}

pub(super) fn trailing_finally_parts<'a>(
    facts: &mut Facts<'a>,
    chain: &[&'a ExceptionHandlerFact],
    resources: &[Resource],
    at: u32,
) -> Result<Option<TrailingFinallyParts<'a>>, StopReason> {
    let Some(anchor) = resources.first().map(|resource| resource.init().0) else {
        return Ok(None);
    };
    for row in facts.handlers {
        if row.catch_type_index.is_some()
            || row.start_bci >= row.end_bci
            || row.start_bci != anchor
            || row.end_bci != at
            || chain.iter().any(|level| level.ordinal == row.ordinal)
        {
            continue;
        }
        facts.charge(row.start_bci)?;
        let Some(shape) = finally_copy_shape(facts, row) else {
            continue;
        };
        return Ok(Some(TrailingFinallyParts { row, shape }));
    }
    Ok(None)
}

/// The physical pieces read by the narrow copy proof. No region owns them until a later step
/// turns this certificate into a `Plan`.
#[derive(Debug)]
pub(super) struct FinallyCopyProof {
    pub(super) row_ordinal: u32,
    pub(super) protected: (u32, u32),
    pub(super) normal_cleanup: (u32, u32),
    pub(super) handler_cleanup: (u32, u32),
    pub(super) saved_return: (u32, u32),
    pub(super) fallthrough: Option<FinallyFallthrough>,
    pub(super) primary: (u32, u32, u32),
    pub(super) owned: Vec<CanonicalBlockId>,
    pub(super) join: Option<CanonicalBlockId>,
    pub(super) origins: Vec<u32>,
}

/// A loop-local increment `finally`: one comparison inside the protected body saves an int and
/// returns it, and the same pure `iinc` run is the normal return cleanup, the fallthrough cleanup,
/// and the handler cleanup.
///
/// The shapes this admits, and nothing wider:
///
/// * two catch-all rows reach one handler; the second row covers only that handler's binding store;
/// * the protected body is exactly the compare block and the return arm, and no instruction there
///   can throw — the exception edges are the table's block edges, not taken throw sites;
/// * the three cleanups are the same non-zero `iinc` sequence, outside every row, and each copy's
///   last write has one consumer: the fallthrough write feeds the loop header's phi, while the
///   return and handler writes feed a different phi at the handler. The two phis share a slot and
///   are not the same value;
/// * the header phi's other input is the one store of that local before the loop, and the loop
///   exit loads that phi and returns it;
/// * the fallthrough block is the loop latch. Its cleanup is followed by one transfer whose target
///   is fused into the same block as the successor step (`iinc` by one of a different local) and
///   the back edge. A separated latch is not this certificate;
/// * no other instruction writes the incremented local. A protected cleanup, a second write, a
///   cleanup that can throw, a transfer that reaches the header without the increment, or an
///   exception row that does not close on the binding store is refused.
///
/// Unrelated methods return before any charge. Row roles, the binding store and the three copies
/// are that free admission. The effect index is paid for before it is read, and each later pass
/// charges the instruction it is reading.
pub(super) fn prove_local_increment_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let Some(shape) = admit_local_increment_loop_finally(facts, current) else {
        return Ok(None);
    };
    let Some(plan) = local_increment_loop_paid(facts, &shape)? else {
        return Ok(None);
    };
    facts.charge(shape.exit_return)?;
    poll(facts.budget, Some(shape.exit_return))?;
    Ok(Some(plan))
}

struct LocalIncrementLoopGeometry {
    current: CanonicalBlockId,
    return_block: CanonicalBlockId,
    latch: CanonicalBlockId,
    handler: CanonicalBlockId,
    header: CanonicalBlockId,
    start: u32,
    end: u32,
    store: u32,
    reload: u32,
    throw_bci: u32,
    caught: u16,
    saved: u16,
    save: u32,
    saved_load: u32,
    returns: u32,
    normal_incs: Vec<u32>,
    latch_incs: Vec<u32>,
    handler_incs: Vec<u32>,
    step: u32,
    transfer: u32,
    cleanup: u16,
    induction: u16,
    body_ordinal: u32,
    binding_ordinal: u32,
    exit_load: u32,
    exit_return: u32,
}

pub(super) fn phi_for<'a>(
    facts: &'a Facts<'_>,
    block: &CanonicalBlockId,
    slot: Slot,
) -> Option<&'a jarde_jvm::method_ir::SsaPhi> {
    facts
        .ssa
        .phis()
        .iter()
        .find(|phi| phi.block() == block && phi.slot() == slot)
}

pub(super) fn local_write(facts: &Facts<'_>, bci: u32, slot: u16) -> Option<ValueId> {
    facts.step(bci).and_then(|step| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written, value)| (*written == Slot::Local(slot)).then_some(*value))
    })
}

pub(super) fn local_read(facts: &Facts<'_>, bci: u32, slot: u16) -> Option<ValueId> {
    facts.step(bci).and_then(|step| {
        step.instruction
            .reads()
            .iter()
            .find_map(|(read, value)| (*read == Slot::Local(slot)).then_some(*value))
    })
}

pub(super) fn sole_use(
    facts: &mut Facts<'_>,
    value: ValueId,
    block: &CanonicalBlockId,
    at: Option<u32>,
) -> Result<bool, StopReason> {
    let uses: Vec<(CanonicalBlockId, Option<u32>)> = facts
        .ssa
        .value(facts.resolve(value))
        .uses()
        .iter()
        .map(|usage| (usage.block().clone(), usage.bci()))
        .collect();
    for (user, bci) in &uses {
        facts.charge(bci.unwrap_or_else(|| user.bci()))?;
    }
    Ok(uses.len() == 1 && &uses[0].0 == block && uses[0].1 == at)
}

fn resolved_phi_inputs(
    facts: &Facts<'_>,
    phi: &jarde_jvm::method_ir::SsaPhi,
) -> Option<Vec<ValueId>> {
    phi.inputs()
        .iter()
        .map(|input| match input {
            PhiInput::Value(value) => Some(facts.resolve(*value)),
            PhiInput::Itself => None,
        })
        .collect()
}

fn same_ids(mut left: Vec<ValueId>, mut right: Vec<ValueId>) -> bool {
    left.sort_unstable();
    right.sort_unstable();
    left == right
}

/// The last increment's write, when each earlier write is used only by the next increment and the
/// copy arrives as `arriving`. Each copy is charged before its read is used.
fn increment_writes(
    facts: &mut Facts<'_>,
    copies: &[u32],
    slot: u16,
    arriving: ValueId,
    consumer: &CanonicalBlockId,
) -> Result<Option<ValueId>, StopReason> {
    let mut arriving = arriving;
    let mut last = None;
    for (index, bci) in copies.iter().copied().enumerate() {
        facts.charge(bci)?;
        let Some(read) = local_read(facts, bci, slot) else {
            return Ok(None);
        };
        if !facts.same(read, arriving) {
            return Ok(None);
        }
        let Some(written) = local_write(facts, bci, slot) else {
            return Ok(None);
        };
        if index + 1 == copies.len() {
            if !sole_use(facts, written, consumer, None)? {
                return Ok(None);
            }
        } else {
            let next = copies[index + 1];
            let Some(block) = facts.block_of(next).cloned() else {
                return Ok(None);
            };
            if !sole_use(facts, written, &block, Some(next))? {
                return Ok(None);
            }
        }
        arriving = written;
        last = Some(written);
    }
    Ok(last)
}

fn admit_local_increment_loop_finally(
    facts: &Facts<'_>,
    current: &CanonicalBlockId,
) -> Option<LocalIncrementLoopGeometry> {
    if !facts.canonical.completeness().is_complete() || !facts.canonical.unreachable().is_empty() {
        return None;
    }
    let rows = facts.handlers;
    let [first, second] = rows else {
        return None;
    };
    if first.catch_type_index.is_some() || second.catch_type_index.is_some() {
        return None;
    }
    let handler = facts.row_handler(first)?;
    if facts.row_handler(second).as_ref() != Some(&handler) || !handler.path().is_empty() {
        return None;
    }
    let handler_bcis: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let (&store, handler_tail) = handler_bcis.split_first()?;
    if store != handler.bci()
        || !handler_binding(facts, store)
        || !facts.view.successor_ids(&handler).is_empty()
    {
        return None;
    }
    let (&throw_bci, handler_middle) = handler_tail.split_last()?;
    let (&reload_bci, handler_incs) = handler_middle.split_last()?;
    let Operation::Store { slot: caught } = facts.op(store)? else {
        return None;
    };
    let caught = *caught;
    if facts.op(reload_bci) != Some(&Operation::Load { slot: caught })
        || facts.op(throw_bci) != Some(&Operation::Throw)
    {
        return None;
    }
    let binding_end = facts.span_end(store);
    let binding = rows
        .iter()
        .find(|row| row.start_bci == handler.bci() && row.end_bci == binding_end)?;
    let body = rows.iter().find(|row| row.ordinal != binding.ordinal)?;
    if rows
        .iter()
        .filter(|row| row.ordinal != binding.ordinal)
        .count()
        != 1
        || body.start_bci >= body.end_bci
        || body.handler_bci != handler.bci()
        || binding.handler_bci != handler.bci()
        || facts.block_of(body.start_bci) != Some(current)
        || !current.path().is_empty()
    {
        return None;
    }
    let start = body.start_bci;
    let end = body.end_bci;
    let successors = facts.view.successor_ids(current);
    if successors.len() != 2 {
        return None;
    }
    let mut return_block = None;
    let mut latch = None;
    for successor in successors {
        if start <= successor.bci() && successor.bci() < end {
            if return_block.is_some() {
                return None;
            }
            return_block = Some(successor);
        } else if successor.bci() >= end {
            if latch.is_some() {
                return None;
            }
            latch = Some(successor);
        } else {
            return None;
        }
    }
    let return_block = return_block?;
    let latch = latch?;
    if !return_block.path().is_empty() || !latch.path().is_empty() {
        return None;
    }
    if !facts.view.successor_ids(&return_block).is_empty() {
        return None;
    }
    let return_node = facts.view.index_of(&return_block)?;
    let current_node = facts.view.index_of(current)?;
    let return_preds = facts.view.predecessors(return_node);
    if return_preds.len() != 1 || return_preds[0] != current_node {
        return None;
    }
    let return_bcis: Vec<u32> = facts
        .in_block(&return_block)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let save = return_bcis
        .iter()
        .copied()
        .find(|bci| facts.span_end(*bci) == end)?;
    let Operation::Store { slot: saved } = facts.op(save)? else {
        return None;
    };
    let saved = *saved;
    let save_at = return_bcis.iter().position(|bci| *bci == save)?;
    let after = &return_bcis[save_at + 1..];
    if after.len() < 3 {
        return None;
    }
    let returns = *after.last()?;
    let saved_load = after[after.len() - 2];
    let normal_incs = &after[..after.len() - 2];
    if normal_incs.first().copied() != Some(end)
        || facts.op(saved_load) != Some(&Operation::Load { slot: saved })
        || facts.op(returns) != Some(&Operation::Return)
        || saved == caught
    {
        return None;
    }
    let latch_bcis: Vec<u32> = facts
        .in_block(&latch)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    if latch.bci() != latch_bcis.first().copied()? || latch_bcis.len() < normal_incs.len() + 3 {
        return None;
    }
    let latch_incs = &latch_bcis[..normal_incs.len()];
    let transfer = latch_bcis[normal_incs.len()];
    let tail = &latch_bcis[normal_incs.len() + 1..];
    let [step, back] = *tail else {
        return None;
    };
    if facts.op(transfer) != Some(&Operation::Transfer)
        || facts.op(back) != Some(&Operation::Transfer)
        || handler_incs.len() != normal_incs.len()
    {
        return None;
    }
    let normal_ops = straight_increment_copy(facts, normal_incs, caught)?;
    let latch_ops = straight_increment_copy(facts, latch_incs, caught)?;
    let handler_ops = straight_increment_copy(facts, handler_incs, caught)?;
    if normal_ops != latch_ops || normal_ops != handler_ops {
        return None;
    }
    let cleanup = match &normal_ops[0] {
        Operation::Increment { slot, amount } if *amount != 0 => *slot,
        _ => return None,
    };
    if cleanup == caught
        || cleanup == saved
        || normal_ops
            .iter()
            .any(|op| !matches!(op, Operation::Increment { slot, .. } if *slot == cleanup))
    {
        return None;
    }
    let Operation::Increment {
        slot: induction,
        amount: 1,
    } = facts.op(step)?
    else {
        return None;
    };
    let induction = *induction;
    if induction == cleanup || induction == saved || induction == caught {
        return None;
    }
    let latch_succ = facts.view.successor_ids(&latch);
    if latch_succ.len() != 1 {
        return None;
    }
    let header = latch_succ[0].clone();
    if !header.path().is_empty() {
        return None;
    }
    let header_node = facts.view.index_of(&header)?;
    let latch_node = facts.view.index_of(&latch)?;
    let natural = facts.view.loop_entered_at(header_node)?;
    let loop_nodes = BTreeSet::from([header_node, current_node, latch_node]);
    if natural.is_irreducible()
        || natural.blocks() != &loop_nodes
        || natural.latches() != &BTreeSet::from([latch_node])
        || !facts.view.dominates(header_node, current_node)
        || !facts.view.dominates(header_node, latch_node)
    {
        return None;
    }
    let latch_preds = facts.view.predecessors(latch_node);
    if latch_preds.len() != 1 || latch_preds[0] != current_node {
        return None;
    }
    let header_preds = facts.view.predecessors(header_node);
    if header_preds.len() != 2
        || !header_preds.contains(&latch_node)
        || header_preds
            .iter()
            .any(|node| *node != latch_node && loop_nodes.contains(node))
    {
        return None;
    }
    let header_succ = facts.view.successor_ids(&header);
    if header_succ.len() != 2 || !header_succ.iter().any(|block| block == current) {
        return None;
    }
    let exit = header_succ
        .into_iter()
        .find(|block| block != current)?
        .clone();
    let exit_bcis: Vec<u32> = facts
        .in_block(&exit)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let [exit_load, exit_return] = exit_bcis.as_slice() else {
        return None;
    };
    let exit_load = *exit_load;
    let exit_return = *exit_return;
    if facts.op(exit_load) != Some(&Operation::Load { slot: cleanup })
        || facts.op(exit_return) != Some(&Operation::Return)
        || !facts.view.successor_ids(&exit).is_empty()
    {
        return None;
    }
    let exit_node = facts.view.index_of(&exit)?;
    let exit_preds = facts.view.predecessors(exit_node);
    if exit_preds.len() != 1 || exit_preds[0] != header_node || loop_nodes.contains(&exit_node) {
        return None;
    }
    let last = facts.in_block(current).last()?;
    let Operation::Comparison { target, .. } = facts.op(last.bci())? else {
        return None;
    };
    if last.bci() < start
        || last.bci() >= end
        || (*target != return_block.bci() && *target != latch.bci())
    {
        return None;
    }
    let protected = facts.blocks_in((start, end));
    if protected.len() != 2 || &protected[0] != current || protected[1] != return_block {
        return None;
    }
    for instruction in facts.in_block(current) {
        if instruction.bci() >= start {
            break;
        }
        if matches!(
            facts.op(instruction.bci()),
            Some(Operation::Return | Operation::Throw)
        ) {
            return None;
        }
    }
    Some(LocalIncrementLoopGeometry {
        current: current.clone(),
        return_block,
        latch,
        handler,
        header,
        start,
        end,
        store,
        reload: reload_bci,
        throw_bci,
        caught,
        saved,
        save,
        saved_load,
        returns,
        normal_incs: normal_incs.to_vec(),
        latch_incs: latch_incs.to_vec(),
        handler_incs: handler_incs.to_vec(),
        step,
        transfer,
        cleanup,
        induction,
        body_ordinal: body.ordinal,
        binding_ordinal: binding.ordinal,
        exit_load,
        exit_return,
    })
}

fn paid_phi(
    facts: &mut Facts<'_>,
    block: &CanonicalBlockId,
    slot: Slot,
) -> Result<Option<(ValueId, Vec<ValueId>)>, StopReason> {
    let (value, count, at) = {
        let Some(phi) = phi_for(facts, block, slot) else {
            return Ok(None);
        };
        (phi.value(), phi.inputs().len(), phi.block().bci())
    };
    for _ in 0..count {
        facts.charge(at)?;
    }
    let Some(phi) = phi_for(facts, block, slot) else {
        return Ok(None);
    };
    let Some(inputs) = resolved_phi_inputs(facts, phi) else {
        return Ok(None);
    };
    Ok(Some((value, inputs)))
}

type InstructionEffectFlags = BTreeMap<u32, (bool, bool)>;

fn effect_index(
    facts: &mut Facts<'_>,
    at: u32,
) -> Result<Option<InstructionEffectFlags>, StopReason> {
    let count = facts.ssa.effects().instructions().len();
    for _ in 0..count {
        facts.charge(at)?;
    }
    let mut effects = BTreeMap::new();
    for effect in facts.ssa.effects().instructions() {
        if effects
            .insert(
                effect.bci(),
                (effect.may_throw(), effect.handlers().is_empty()),
            )
            .is_some()
        {
            return Ok(None);
        }
    }
    Ok(Some(effects))
}

fn local_increment_loop_paid(
    facts: &mut Facts<'_>,
    shape: &LocalIncrementLoopGeometry,
) -> Result<Option<Plan>, StopReason> {
    let Some(effects) = effect_index(facts, shape.current.bci())? else {
        return Ok(None);
    };
    let Some(&(throw_may, throw_clear)) = effects.get(&shape.throw_bci) else {
        return Ok(None);
    };
    if !throw_may || !throw_clear {
        return Ok(None);
    }
    if !shape
        .normal_incs
        .iter()
        .chain(&shape.latch_incs)
        .chain(&shape.handler_incs)
        .all(|bci| {
            effects
                .get(bci)
                .is_some_and(|(throws, empty)| !*throws && *empty)
        })
    {
        return Ok(None);
    }
    let Some((carry_value, carry_inputs)) =
        paid_phi(facts, &shape.header, Slot::Local(shape.cleanup))?
    else {
        return Ok(None);
    };
    let Some((handler_value, handler_inputs)) =
        paid_phi(facts, &shape.handler, Slot::Local(shape.cleanup))?
    else {
        return Ok(None);
    };
    let Some((index_value, index_inputs)) =
        paid_phi(facts, &shape.header, Slot::Local(shape.induction))?
    else {
        return Ok(None);
    };
    let ints = [carry_value, handler_value, index_value]
        .iter()
        .all(|value| {
            facts.ssa.value(facts.resolve(*value)).ty() == &jarde_jvm::method_ir::Value::Int
        });
    if !ints || facts.same(carry_value, handler_value) || carry_inputs.len() != 2 {
        return Ok(None);
    }
    let Some(latch_write) = increment_writes(
        facts,
        &shape.latch_incs,
        shape.cleanup,
        carry_value,
        &shape.header,
    )?
    else {
        return Ok(None);
    };
    let Some(return_write) = increment_writes(
        facts,
        &shape.normal_incs,
        shape.cleanup,
        carry_value,
        &shape.handler,
    )?
    else {
        return Ok(None);
    };
    let Some(handler_write) = increment_writes(
        facts,
        &shape.handler_incs,
        shape.cleanup,
        handler_value,
        &shape.handler,
    )?
    else {
        return Ok(None);
    };
    let Some(index_write) = increment_writes(
        facts,
        &[shape.step],
        shape.induction,
        index_value,
        &shape.header,
    )?
    else {
        return Ok(None);
    };
    let latch_resolved = facts.resolve(latch_write);
    let init = if carry_inputs[0] == latch_resolved {
        carry_inputs[1]
    } else if carry_inputs[1] == latch_resolved {
        carry_inputs[0]
    } else {
        return Ok(None);
    };
    let (init_at, init_bci) = match facts.ssa.value(init).def() {
        Definition::Instruction { block, bci } => (block.bci(), *bci),
        _ => return Ok(None),
    };
    facts.charge(init_bci)?;
    if init_at >= shape.header.bci()
        || init_bci >= shape.header.bci()
        || facts.op(init_bci)
            != Some(&Operation::Store {
                slot: shape.cleanup,
            })
        || !local_write(facts, init_bci, shape.cleanup)
            .is_some_and(|written| facts.same(written, init))
    {
        return Ok(None);
    }
    if index_inputs.len() != 2 {
        return Ok(None);
    }
    let step_resolved = facts.resolve(index_write);
    let index_init = if index_inputs[0] == step_resolved {
        index_inputs[1]
    } else if index_inputs[1] == step_resolved {
        index_inputs[0]
    } else {
        return Ok(None);
    };
    let (index_at, index_bci) = match facts.ssa.value(index_init).def() {
        Definition::Instruction { block, bci } => (block.bci(), *bci),
        _ => return Ok(None),
    };
    facts.charge(index_bci)?;
    if index_at >= shape.header.bci()
        || index_bci >= shape.header.bci()
        || facts.op(index_bci)
            != Some(&Operation::Store {
                slot: shape.induction,
            })
        || !local_write(facts, index_bci, shape.induction)
            .is_some_and(|written| facts.same(written, index_init))
    {
        return Ok(None);
    }
    let expected_handler = vec![
        facts.resolve(carry_value),
        facts.resolve(return_write),
        facts.resolve(handler_write),
    ];
    if !same_ids(handler_inputs, expected_handler) {
        return Ok(None);
    }
    if !exit_returns_phi(
        facts,
        shape.exit_load,
        shape.exit_return,
        shape.cleanup,
        carry_value,
    )? || !saved_return_chain(facts, shape)?
        || !caught_rethrow(
            facts,
            shape.store,
            shape.reload,
            shape.throw_bci,
            shape.caught,
            &shape.handler,
        )?
    {
        return Ok(None);
    }
    let edges: Vec<(CanonicalBlockId, CanonicalBlockId, CanonicalEdgeKind)> = facts
        .canonical
        .edges()
        .iter()
        .map(|edge| (edge.from().clone(), edge.to().clone(), edge.kind()))
        .collect();
    let mut exceptions = Vec::new();
    for (from, to, kind) in edges {
        facts.charge(from.bci())?;
        match kind {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                if to != shape.handler {
                    return Ok(None);
                }
                exceptions.push((from.bci(), handler_ordinal));
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => return Ok(None),
            CanonicalEdgeKind::Normal => {}
        }
    }
    exceptions.sort_unstable();
    let mut expected_edges = vec![
        (shape.current.bci(), shape.body_ordinal),
        (shape.return_block.bci(), shape.body_ordinal),
        (shape.handler.bci(), shape.binding_ordinal),
    ];
    expected_edges.sort_unstable();
    if exceptions != expected_edges || !caught_blocks_match(facts, &shape.handler, &exceptions)? {
        return Ok(None);
    }
    let sites: Vec<u32> = facts
        .canonical
        .throw_sites()
        .iter()
        .map(|site| site.bci())
        .collect();
    for bci in sites {
        facts.charge(bci)?;
        if (shape.start <= bci && bci < shape.end)
            || shape.normal_incs.contains(&bci)
            || shape.latch_incs.contains(&bci)
            || shape.handler_incs.contains(&bci)
        {
            return Ok(None);
        }
    }
    let mut allowed = BTreeSet::from([init_bci]);
    allowed.extend(shape.normal_incs.iter().copied());
    allowed.extend(shape.latch_incs.iter().copied());
    allowed.extend(shape.handler_incs.iter().copied());
    let order = facts.order.clone();
    for bci in order {
        facts.charge(bci)?;
        let Some(&(may_throw, handlers_empty)) = effects.get(&bci) else {
            return Ok(None);
        };
        let op = facts.op(bci).cloned();
        let covering = facts.covering(bci);
        let ours = covering
            .iter()
            .any(|row| row.ordinal == shape.body_ordinal || row.ordinal == shape.binding_ordinal);
        let quiet = !may_throw && handlers_empty;
        if shape.start <= bci && bci < shape.end {
            if covering.len() != 1 || covering[0].ordinal != shape.body_ordinal || !quiet {
                return Ok(None);
            }
            if matches!(
                op,
                Some(Operation::Return | Operation::Throw | Operation::Invoke(_))
            ) {
                return Ok(None);
            }
        } else if bci == shape.store {
            if covering.len() != 1 || covering[0].ordinal != shape.binding_ordinal || !quiet {
                return Ok(None);
            }
        } else if ours {
            return Ok(None);
        }
        if let Some(Operation::Store { slot } | Operation::Increment { slot, .. }) = op.as_ref()
            && *slot == shape.cleanup
            && !allowed.contains(&bci)
        {
            return Ok(None);
        }
        let Some(step) = facts.step(bci) else {
            return Ok(None);
        };
        let reads = step.instruction.reads().len();
        let writes: Vec<Slot> = step
            .instruction
            .writes()
            .iter()
            .map(|(slot, _)| *slot)
            .collect();
        for _ in 0..reads {
            facts.charge(bci)?;
        }
        for slot in writes {
            facts.charge(bci)?;
            if let Slot::Local(index) = slot
                && index == shape.cleanup
                && !allowed.contains(&bci)
            {
                return Ok(None);
            }
        }
    }
    let mut owned = vec![
        shape.current.clone(),
        shape.return_block.clone(),
        shape.latch.clone(),
        shape.handler.clone(),
    ];
    owned.sort_by_key(CanonicalBlockId::bci);
    if owned.len() != 4 {
        return Ok(None);
    }
    let mut origins = Vec::new();
    for block in &owned {
        let bcis: Vec<u32> = facts
            .in_block(block)
            .iter()
            .map(SsaInstruction::bci)
            .collect();
        for bci in bcis {
            facts.charge(bci)?;
            origins.push(bci);
        }
    }
    origins.sort_unstable();
    let (Some(&normal_first), Some(&normal_last)) =
        (shape.normal_incs.first(), shape.normal_incs.last())
    else {
        return Ok(None);
    };
    let (Some(&latch_first), Some(&latch_last)) =
        (shape.latch_incs.first(), shape.latch_incs.last())
    else {
        return Ok(None);
    };
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (normal_first, facts.span_end(normal_last)),
            completion: FinallyCompletion::SavedReturn {
                save: shape.save,
                returns: shape.returns,
            },
            row_ordinal: shape.body_ordinal,
            structured: true,
        },
        lead: (shape.current.bci(), shape.start),
        body: (shape.start, shape.end),
        owned,
        join: Some(shape.header.clone()),
        enclosing: None,
        finally_fallthrough: Some(FinallyFallthrough {
            cleanup: (latch_first, facts.span_end(latch_last)),
            transfer: shape.transfer,
            continuation: Continuation::Tail {
                span: (shape.step, facts.end_of(&shape.latch)),
            },
            loop_header: Some(shape.header.clone()),
        }),
        nested_finally: None,
        facts: origins,
    }))
}

fn exit_returns_phi(
    facts: &mut Facts<'_>,
    load: u32,
    returns: u32,
    slot: u16,
    phi: ValueId,
) -> Result<bool, StopReason> {
    facts.charge(load)?;
    let Some(read) = local_read(facts, load, slot) else {
        return Ok(false);
    };
    if !facts.same(read, phi) {
        return Ok(false);
    }
    let written = match facts.step(load) {
        Some(step) => step
            .instruction
            .writes()
            .iter()
            .find_map(|(written, value)| matches!(written, Slot::Stack(_)).then_some(*value)),
        None => None,
    };
    let Some(written) = written else {
        return Ok(false);
    };
    let Some(block) = facts.block_of(returns).cloned() else {
        return Ok(false);
    };
    if !sole_use(facts, written, &block, Some(returns))? {
        return Ok(false);
    }
    facts.charge(returns)?;
    let returned = match facts.step(returns) {
        Some(ret) => {
            let reads = ret.instruction.reads();
            if reads.len() == 1 {
                Some(reads[0].1)
            } else {
                None
            }
        }
        None => None,
    };
    Ok(returned.is_some_and(|read| facts.same(read, written)))
}

fn saved_return_chain(
    facts: &mut Facts<'_>,
    shape: &LocalIncrementLoopGeometry,
) -> Result<bool, StopReason> {
    let save = shape.save;
    let load = shape.saved_load;
    let returns = shape.returns;
    let slot = shape.saved;
    let return_block = &shape.return_block;
    let start = shape.start;
    let end = shape.end;
    facts.charge(save)?;
    let Some(written) = local_write(facts, save, slot) else {
        return Ok(false);
    };
    let is_int = facts.ssa.value(facts.resolve(written)).ty() == &jarde_jvm::method_ir::Value::Int;
    if !is_int {
        return Ok(false);
    }
    let save_reads: Vec<ValueId> = match facts.step(save) {
        Some(step) => step
            .instruction
            .reads()
            .iter()
            .map(|(_, read)| *read)
            .collect(),
        None => return Ok(false),
    };
    if save_reads.is_empty()
        || save_reads.iter().any(|read| {
            !matches!(
                facts.ssa.value(facts.resolve(*read)).def(),
                Definition::Instruction { bci, .. } if start <= *bci && *bci < end && *bci != save
            )
        })
    {
        return Ok(false);
    }
    if !sole_use(facts, written, return_block, Some(load))? {
        return Ok(false);
    }
    facts.charge(load)?;
    let Some(read) = local_read(facts, load, slot) else {
        return Ok(false);
    };
    if !facts.same(read, written) {
        return Ok(false);
    }
    let loaded = match facts.step(load) {
        Some(step) => step
            .instruction
            .writes()
            .iter()
            .find_map(|(written, value)| matches!(written, Slot::Stack(_)).then_some(*value)),
        None => None,
    };
    let Some(loaded) = loaded else {
        return Ok(false);
    };
    if !sole_use(facts, loaded, return_block, Some(returns))? {
        return Ok(false);
    }
    facts.charge(returns)?;
    let returned = match facts.step(returns) {
        Some(ret) => {
            let reads = ret.instruction.reads();
            if reads.len() == 1 {
                Some(reads[0].1)
            } else {
                None
            }
        }
        None => None,
    };
    Ok(returned.is_some_and(|read| facts.same(read, loaded)))
}

pub(super) fn caught_rethrow(
    facts: &mut Facts<'_>,
    store: u32,
    reload: u32,
    throw_bci: u32,
    slot: u16,
    handler: &CanonicalBlockId,
) -> Result<bool, StopReason> {
    let stack_value = match phi_for(facts, handler, Slot::Stack(0)) {
        Some(stack) => stack.value(),
        None => return Ok(false),
    };
    facts.charge(store)?;
    let store_reads: Vec<ValueId> = match facts.step(store) {
        Some(step) => step
            .instruction
            .reads()
            .iter()
            .map(|(_, read)| *read)
            .collect(),
        None => return Ok(false),
    };
    if store_reads.len() != 1 || !facts.same(store_reads[0], stack_value) {
        return Ok(false);
    }
    let Some(written) = local_write(facts, store, slot) else {
        return Ok(false);
    };
    let reference = matches!(
        facts.ssa.value(facts.resolve(written)).ty(),
        jarde_jvm::method_ir::Value::Ref(_)
    );
    if !reference || !sole_use(facts, written, handler, Some(reload))? {
        return Ok(false);
    }
    facts.charge(reload)?;
    let Some(read) = local_read(facts, reload, slot) else {
        return Ok(false);
    };
    if !facts.same(read, written) {
        return Ok(false);
    }
    let loaded = match facts.step(reload) {
        Some(step) => step
            .instruction
            .writes()
            .iter()
            .find_map(|(written, value)| matches!(written, Slot::Stack(_)).then_some(*value)),
        None => None,
    };
    let Some(loaded) = loaded else {
        return Ok(false);
    };
    if !sole_use(facts, loaded, handler, Some(throw_bci))? {
        return Ok(false);
    }
    facts.charge(throw_bci)?;
    let thrown = match facts.step(throw_bci) {
        Some(step) => {
            let reads = step.instruction.reads();
            if reads.len() == 1 {
                Some(reads[0].1)
            } else {
                None
            }
        }
        None => None,
    };
    Ok(thrown.is_some_and(|read| facts.same(read, loaded)))
}

fn caught_blocks_match(
    facts: &mut Facts<'_>,
    handler: &CanonicalBlockId,
    exceptions: &[(u32, u32)],
) -> Result<bool, StopReason> {
    let inputs = match phi_for(facts, handler, Slot::Stack(0)) {
        Some(stack) => stack.inputs().to_vec(),
        None => return Ok(false),
    };
    facts.charge(handler.bci())?;
    let mut caught = BTreeSet::new();
    for input in inputs {
        facts.charge(handler.bci())?;
        let PhiInput::Value(value) = input else {
            return Ok(false);
        };
        match facts.ssa.value(facts.resolve(value)).def() {
            Definition::Caught { block, bci } if *bci == block.bci() => {
                caught.insert(block.bci());
            }
            _ => return Ok(false),
        }
    }
    let sources = exceptions
        .iter()
        .map(|(bci, _)| *bci)
        .collect::<BTreeSet<_>>();
    Ok(caught == sources)
}

/// The blocks whose plain transfers enter one block, in BCI order; `None` when the projection
/// does not hold a predecessor it names.
fn normal_predecessors(
    facts: &Facts<'_>,
    block: &CanonicalBlockId,
) -> Option<Vec<CanonicalBlockId>> {
    let node = facts.view.index_of(block)?;
    let mut predecessors = Vec::new();
    for predecessor in facts.view.predecessors(node) {
        predecessors.push(facts.view.id_of(predecessor)?.clone());
    }
    predecessors.sort_by_key(CanonicalBlockId::bci);
    Some(predecessors)
}

/// One conditional saved return and one fallthrough share three physical cleanup copies. Every
/// landmark is read from the catch-all row, the handler's own binding and rethrow and the normal
/// flow: the row ends where the saved store's cleanup copy begins, each condition branch transfers
/// to the fallthrough copy, and the `goto` after that copy fused the method's continuation into its
/// block. Nothing here reads a fixed BCI, opcode list, name or fixture: the certificate is paid for
/// instruction by instruction, and a shape it does not prove keeps its refusal.
pub(super) fn prove_conditional_return_finally(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
) -> Result<Option<FinallyCopyProof>, StopReason> {
    // Admission reads the table and the graph's own completeness: one catch-all row over a body the
    // canonical graph covers wholly, reaches entirely and cloned no block of, and a handler that
    // ends its own run.
    if facts.handlers.len() != 1
        || row.catch_type_index.is_some()
        || row.start_bci >= row.end_bci
        || !facts.canonical.completeness().is_complete()
        || !facts.canonical.unreachable().is_empty()
        || facts
            .canonical
            .blocks()
            .iter()
            .any(|block| !block.id().path().is_empty())
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if !facts.view.successor_ids(&handler).is_empty() {
        return Ok(None);
    }
    // The exceptional copy: the handler binds the reference it was entered with, runs the cleanup
    // and rethrows that very reference, all within its one block.
    let Some(copy) = finally_copy_shape(facts, row) else {
        return Ok(None);
    };
    if copy.entry != handler {
        return Ok(None);
    }
    let Some(primary_load) = facts.previous_bci(copy.rethrow) else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: primary }) = facts.op(copy.primary_store) else {
        return Ok(None);
    };
    let exceptional = copy.cleanup;
    if !caught_value_rethrown(facts, copy.primary_store, primary_load, copy.rethrow) {
        return Ok(None);
    }
    // The row ends exactly where the saved return's cleanup copy begins: the last protected
    // instruction is the store that keeps the value the arm returns, and the copy that follows it
    // runs before the method returns that very value. The producer of that value opens the arm,
    // which is entered with an empty stack: nothing the returned value reads was computed before
    // the branch that selected it, and the value is one instruction's, not a compound expression
    // the saved local would have to stand for.
    let Some(save) = facts.previous_bci(row.end_bci) else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: saved }) = facts.op(save) else {
        return Ok(None);
    };
    let Some(save_step) = facts.step(save) else {
        return Ok(None);
    };
    let return_block = save_step.block.clone();
    let return_bcis: Vec<u32> = facts
        .in_block(&return_block)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some(save_index) = return_bcis.iter().position(|bci| *bci == save) else {
        return Ok(None);
    };
    let (Some(producer_index), Some(load_index), Some(normal_return)) = (
        save_index.checked_sub(1),
        return_bcis.len().checked_sub(2),
        return_bcis.last().copied(),
    ) else {
        return Ok(None);
    };
    let producer = return_bcis[producer_index];
    let return_load = return_bcis[load_index];
    if producer_index != 0
        || load_index <= save_index + 1
        || saved == primary
        || facts.span_end(save) != row.end_bci
        || return_bcis[save_index + 1] != row.end_bci
        || facts.op(normal_return) != Some(&Operation::Return)
        || facts.op(return_load) != Some(&Operation::Load { slot: *saved })
        || facts.ssa.block(&return_block).is_none_or(|names| {
            names
                .entry()
                .iter()
                .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
        })
    {
        return Ok(None);
    }
    let normal = &return_bcis[save_index + 1..load_index];
    // The protected blocks are a chain of condition blocks that each branch to the fallthrough
    // copy and fall into the next, ending in the arm. The chain is walked along the edges, not
    // the BCI order, and every protected block is on it.
    let protected = facts.blocks_in((row.start_bci, row.end_bci));
    let Some(entry_block) = facts.block_of(row.start_bci).cloned() else {
        return Ok(None);
    };
    let Some(test_bci) = facts.in_block(&entry_block).last().map(SsaInstruction::bci) else {
        return Ok(None);
    };
    let Some(Operation::Comparison { target, .. }) = facts.op(test_bci) else {
        return Ok(None);
    };
    let Some(fallthrough_block) = facts.starts.get(target).map(|block| (*block).clone()) else {
        return Ok(None);
    };
    if fallthrough_block == handler || protected.contains(&fallthrough_block) {
        return Ok(None);
    }
    let mut conditions: Vec<CanonicalBlockId> = Vec::new();
    let mut current = entry_block;
    while current != return_block {
        if conditions.len() >= protected.len() {
            return Ok(None);
        }
        let successors = facts.view.successor_ids(&current);
        let inner: Vec<&CanonicalBlockId> = successors
            .iter()
            .filter(|id| protected.contains(*id))
            .collect();
        let leaving: Vec<&CanonicalBlockId> = successors
            .iter()
            .filter(|id| !protected.contains(*id))
            .collect();
        let [next] = inner.as_slice() else {
            return Ok(None);
        };
        let Some(test_bci) = facts.in_block(&current).last().map(SsaInstruction::bci) else {
            return Ok(None);
        };
        if leaving != [&fallthrough_block]
            || !matches!(facts.op(test_bci), Some(Operation::Comparison { target, .. }) if *target == fallthrough_block.bci())
        {
            return Ok(None);
        }
        conditions.push(current.clone());
        current = (*next).clone();
    }
    if conditions.len() + 1 != protected.len() {
        return Ok(None);
    }
    // The arm's one normal entrance is the last condition's fall-through, each later condition is
    // entered by the one before it alone, and the fallthrough copy's entrances are the conditions'
    // branches alone: no edge enters a copy midway and nothing re-enters the chain. No plain
    // transfer enters the handler, the arm returns, and the fallthrough copy's block ends the
    // run. Every exception edge is this row's, from a protected block into the handler.
    let Some(last_condition) = conditions.last() else {
        return Ok(None);
    };
    let (Some(arm_entrances), Some(fallthrough_entrances), Some(handler_entrances)) = (
        normal_predecessors(facts, &return_block),
        normal_predecessors(facts, &fallthrough_block),
        normal_predecessors(facts, &handler),
    ) else {
        return Ok(None);
    };
    let mut condition_entrances = conditions.clone();
    condition_entrances.sort_by_key(CanonicalBlockId::bci);
    if !handler_entrances.is_empty()
        || arm_entrances != std::slice::from_ref(last_condition)
        || fallthrough_entrances != condition_entrances.as_slice()
        || !facts.view.successor_ids(&return_block).is_empty()
        || !facts.view.successor_ids(&fallthrough_block).is_empty()
    {
        return Ok(None);
    }
    for pair in conditions.windows(2) {
        let Some(entrances) = normal_predecessors(facts, &pair[1]) else {
            return Ok(None);
        };
        if entrances != std::slice::from_ref(&pair[0]) {
            return Ok(None);
        }
    }
    if let Some(first) = conditions.first()
        && normal_predecessors(facts, first)
            .is_some_and(|entrances| entrances.iter().any(|block| protected.contains(block)))
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        match edge.kind() {
            jarde_jvm::method_ir::CanonicalEdgeKind::Normal => {}
            jarde_jvm::method_ir::CanonicalEdgeKind::Exception { handler_ordinal } => {
                if edge.to() != &handler
                    || handler_ordinal != row.ordinal
                    || !protected.contains(edge.from())
                {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }
    }
    // The fallthrough copy opens the block every condition branch names, and the `goto` after it
    // fused the method's continuation into that block. The canonical graph fuses only across the
    // one edge that leaves the first block and the one edge that enters the next, so nothing else
    // reaches the continuation and it runs once the whole statement has completed. The `goto`'s
    // target is the node's second constituent: physically the next instruction may be the
    // handler, which the transfer jumps over.
    let fallthrough_bcis: Vec<u32> = facts
        .in_block(&fallthrough_block)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    if fallthrough_bcis.len() <= normal.len() {
        return Ok(None);
    }
    let (fallthrough, rest) = fallthrough_bcis.split_at(normal.len());
    let Some((&transfer, tail)) = rest.split_first() else {
        return Ok(None);
    };
    if tail.is_empty() || facts.op(transfer) != Some(&Operation::Transfer) {
        return Ok(None);
    }
    let Some(node) = facts
        .canonical
        .blocks()
        .iter()
        .find(|block| block.id() == &fallthrough_block)
    else {
        return Ok(None);
    };
    let [copy_start, continuation_start] = node.blocks() else {
        return Ok(None);
    };
    let last = facts.span_end(tail[tail.len() - 1]);
    if *copy_start != fallthrough_block.bci()
        || tail[0] != *continuation_start
        || node.end_bci() != last
    {
        return Ok(None);
    }
    let (Some(normal_code), Some(fallthrough_code), Some(exceptional_code)) = (
        cleanup_sequence(facts, normal, false),
        cleanup_sequence(facts, fallthrough, false),
        cleanup_sequence(facts, &exceptional, false),
    ) else {
        return Ok(None);
    };
    if normal_code != fallthrough_code || normal_code != exceptional_code {
        return Ok(None);
    }
    // The geometry above is the necessary gate and costs nothing. From here the certificate is
    // paid for instruction by instruction, so a budget stop or a cancellation publishes none of
    // it. Every decoded operation is one reachable instruction the SSA names, in BCI order, and
    // nothing the SSA names is undecoded.
    let ops = facts.ops;
    let mut decoded = 0;
    for (at, _) in ops.iter() {
        facts.charge(*at)?;
        if facts.order.get(decoded) != Some(at) {
            return Ok(None);
        }
        decoded += 1;
    }
    if decoded != facts.order.len() {
        return Ok(None);
    }
    // Every value between the producer, the saved local and the consumed return is an actual
    // single-use SSA definition that nothing else in the body reads: a same-numbered slot or a
    // display name is not that proof.
    for (producer_bci, consumer_bci) in [
        (producer, save),
        (save, return_load),
        (return_load, normal_return),
    ] {
        facts.charge(producer_bci)?;
        let (Some(produced), Some(consumed)) = (facts.step(producer_bci), facts.step(consumer_bci))
        else {
            return Ok(None);
        };
        let [(_, value)] = produced.instruction.writes() else {
            return Ok(None);
        };
        let value = facts.resolve(*value);
        let defined = facts.ssa.value(value);
        if !consumed
            .instruction
            .reads()
            .iter()
            .any(|(_, read)| facts.same(*read, value))
            || !matches!(defined.def(), Definition::Instruction { block, bci }
                if *bci == producer_bci && *block == *produced.block)
            || defined.uses().len() != 1
            || defined.uses()[0].bci() != Some(consumer_bci)
            || defined.uses()[0].block() != consumed.block
        {
            return Ok(None);
        }
        let mut reads = 0;
        for at in facts.order.clone() {
            facts.charge(at)?;
            reads += facts.step(at).map_or(0, |step| {
                step.instruction
                    .reads()
                    .iter()
                    .filter(|(_, read)| facts.same(*read, value))
                    .count()
            });
        }
        if reads != 1 {
            return Ok(None);
        }
    }
    // Every instruction is protected by exactly this row or by no row: a protected throw site the
    // row does not take would skip the cleanup, and a cleanup instruction inside the range would
    // run it a second time.
    let mut effects = BTreeMap::new();
    for effect in facts.ssa.effects().instructions() {
        facts.charge(effect.bci())?;
        effects.insert(effect.bci(), effect);
    }
    for at in facts.order.clone() {
        facts.charge(at)?;
        let inside = row.start_bci <= at && at < row.end_bci;
        let covering: Vec<u32> = facts
            .covering(at)
            .iter()
            .map(|other| other.ordinal)
            .collect();
        let Some(effect) = effects.get(&at) else {
            return Ok(None);
        };
        if covering != if inside { vec![row.ordinal] } else { vec![] }
            || effect
                .handlers()
                .iter()
                .any(|ordinal| !inside || *ordinal != row.ordinal)
            || (inside && effect.may_throw() && effect.handlers() != [row.ordinal])
        {
            return Ok(None);
        }
    }
    // The binding store reads the reference the handler was entered with: its entry state's own
    // stack top.
    let (Some(handler_names), Some(primary_step)) =
        (facts.ssa.block(&handler), facts.step(copy.primary_store))
    else {
        return Ok(None);
    };
    let [(_, primary_read)] = primary_step.instruction.reads() else {
        return Ok(None);
    };
    if !handler_names
        .entry()
        .iter()
        .any(|(slot, value)| *slot == Slot::Stack(0) && facts.same(*value, *primary_read))
    {
        return Ok(None);
    }
    let mut owned = protected;
    owned.push(fallthrough_block.clone());
    owned.push(handler.clone());
    owned.sort_by_key(CanonicalBlockId::bci);
    // What the statement replaces: the protected range, the three copies and the continuation,
    // from the row's start to the end of the run. A lead before the row is the caller's to admit
    // and is written as its own text, so it is not an origin here.
    let origins = facts.bcis((row.start_bci, last));
    let Some(&last_bci) = origins.last() else {
        return Ok(None);
    };
    poll(facts.budget, Some(last_bci))?;
    Ok(Some(FinallyCopyProof {
        row_ordinal: row.ordinal,
        protected: (row.start_bci, row.end_bci),
        normal_cleanup: (normal[0], facts.span_end(normal[normal.len() - 1])),
        handler_cleanup: (
            exceptional[0],
            facts.span_end(exceptional[exceptional.len() - 1]),
        ),
        saved_return: (save, normal_return),
        fallthrough: Some(FinallyFallthrough {
            cleanup: (
                fallthrough[0],
                facts.span_end(fallthrough[fallthrough.len() - 1]),
            ),
            transfer,
            continuation: Continuation::Tail {
                span: (tail[0], last),
            },
            loop_header: None,
        }),
        primary: (copy.primary_store, primary_load, copy.rethrow),
        owned,
        join: None,
        origins,
    }))
}

/// Each stack operand must come from an earlier instruction of this copy. The returned producer
/// ordinals make SSA value names local to the copy, so two copies can be compared structurally
/// without accidentally equating unrelated physical `ValueId`s. A copy the null-lead finally's
/// caller admits may also read a local — the cleanup call's receiver and its arguments — and the
/// comparison carries the slot, so two copies agree only where they read the same one.
fn cleanup_sequence(
    facts: &Facts<'_>,
    copy: &[u32],
    admit_loads: bool,
) -> Option<Vec<(Operation, Vec<usize>)>> {
    if copy.is_empty() || copy.len() > 32 {
        return None;
    }
    let mut normalized = Vec::new();
    let mut effects = 0;
    let mut calls = 0;
    for (ordinal, bci) in copy.iter().enumerate() {
        let operation = facts.op(*bci)?;
        let instruction = facts.step(*bci)?.instruction;
        match operation {
            Operation::Push(_) => {}
            Operation::Load { .. } if admit_loads => {}
            Operation::Invoke(_) => {
                effects += 1;
                calls += 1;
            }
            Operation::Field { .. } => effects += 1,
            Operation::Other if instruction.opcode() == 0x57 => {}
            _ => return None,
        }
        let mut producers = Vec::new();
        for (_, read) in stack_operands(instruction) {
            let producer = copy[..ordinal]
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, bci)| {
                    facts
                        .step(*bci)?
                        .instruction
                        .writes()
                        .iter()
                        .any(|(slot, written)| {
                            matches!(slot, Slot::Stack(_)) && facts.same(*written, read)
                        })
                        .then_some(index)
                })?;
            producers.push(producer);
        }
        normalized.push((operation.clone(), producers));
    }
    if effects == 0 || calls > 1 {
        return None;
    }
    for (ordinal, bci) in copy.iter().enumerate() {
        let stack_outputs = facts
            .step(*bci)?
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .count();
        if stack_outputs > 1
            || (stack_outputs == 1
                && normalized
                    .iter()
                    .map(|(_, inputs)| inputs.iter().filter(|input| **input == ordinal).count())
                    .sum::<usize>()
                    != 1)
        {
            return None;
        }
    }
    Some(normalized)
}

/// The only instance-call cleanup admitted by the shared-join certificate. Each copy reads the
/// field afresh, and every produced stack value has exactly its next physical consumer.
fn append_cleanup(
    facts: &mut Facts<'_>,
    start: u32,
) -> Result<Option<(u32, Operation, Operation, Operation)>, StopReason> {
    let mut bcis = [start; 5];
    for index in 1..bcis.len() {
        let Some(next) = facts.next_bci(bcis[index - 1]) else {
            return Ok(None);
        };
        bcis[index] = next;
    }
    let [receiver, field, constant, invoke, pop] = bcis;
    for bci in bcis {
        facts.charge(bci)?;
    }
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Read,
        is_static: false,
        descriptor,
        ..
    }) = facts.op(field)
    else {
        return Ok(None);
    };
    let field_op = facts.op(field).unwrap().clone();
    let constant_op = facts.op(constant).cloned();
    let invoke_op = facts.op(invoke).cloned();
    let valid = facts
        .step(receiver)
        .is_some_and(|step| step.instruction.opcode() == 0x2a)
        && facts.op(receiver) == Some(&Operation::Load { slot: 0 })
        && descriptor.0.as_slice() == b"Ljava/lang/StringBuilder;"
        && matches!(
            facts.op(constant),
            Some(Operation::Push(crate::facts::ConstantValue::String(_)))
        )
        && matches!(facts.op(invoke), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Virtual
                && target.owner() == "java/lang/StringBuilder"
                && target.name() == "append"
                && target.descriptor() == "(Ljava/lang/String;)Ljava/lang/StringBuilder;")
        && facts
            .step(pop)
            .is_some_and(|step| step.instruction.opcode() == 0x57)
        && matches!(facts.op(pop), Some(Operation::Other));
    if !valid {
        return Ok(None);
    }
    let steps: Vec<_> = bcis.iter().filter_map(|bci| facts.step(*bci)).collect();
    if steps.len() != 5
        || steps[0].instruction.reads().len() != 1
        || steps[0].instruction.reads()[0].0 != Slot::Local(0)
        || !matches!(
            facts
                .ssa
                .value(facts.resolve(steps[0].instruction.reads()[0].1))
                .def(),
            Definition::Entry {
                slot: Slot::Local(0),
                ..
            }
        )
        || !steps[2].instruction.reads().is_empty()
        || !steps[4].instruction.writes().is_empty()
    {
        return Ok(None);
    }
    for index in 0..4 {
        let outputs: Vec<_> = steps[index]
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        if outputs.len() != 1
            || steps[index].instruction.writes().len() != 1
            || !matches!(facts.ssa.value(facts.resolve(outputs[0].1)).def(),
                Definition::Instruction { bci, .. } if *bci == bcis[index])
        {
            return Ok(None);
        }
        let expected_consumer = if index == 0 {
            1
        } else if index == 1 || index == 2 {
            3
        } else {
            4
        };
        let expected_operands = stack_operands(steps[expected_consumer].instruction);
        if !expected_operands
            .iter()
            .any(|(_, value)| facts.same(*value, outputs[0].1))
        {
            return Ok(None);
        }
        let mut uses = 0;
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if let Some(step) = facts.step(bci) {
                uses += stack_operands(step.instruction)
                    .iter()
                    .filter(|(_, value)| facts.same(*value, outputs[0].1))
                    .count();
            }
        }
        if uses != 1 {
            return Ok(None);
        }
    }
    let field_reads = steps[1].instruction.reads();
    let invoke_reads = steps[3].instruction.reads();
    let pop_reads = steps[4].instruction.reads();
    if !matches!(field_reads, [(Slot::Stack(0), value)]
        if facts.same(*value, steps[0].instruction.writes()[0].1))
        || !matches!(invoke_reads, [(Slot::Stack(1), argument), (Slot::Stack(0), receiver)]
            if facts.same(*argument, steps[2].instruction.writes()[0].1)
                && facts.same(*receiver, steps[1].instruction.writes()[0].1))
        || !matches!(pop_reads, [(Slot::Stack(0), value)]
            if facts.same(*value, steps[3].instruction.writes()[0].1))
    {
        return Ok(None);
    }
    let (Some(constant_op), Some(invoke_op)) = (constant_op, invoke_op) else {
        return Ok(None);
    };
    Ok(Some((pop, field_op, constant_op, invoke_op)))
}

/// Prove only a straight return/handler pair, before any region ownership or emission. The row's
/// half-open range is checked first: a cleanup call caught by its own handler can run twice.
/// `admit_loads` is the null-lead caller's grant: only that lead's copies read a local, so only
/// that lead's proof compares a copy grammar that carries them.
pub(super) fn prove_finally_copy(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
    admit_loads: bool,
) -> Result<Option<FinallyCopyProof>, StopReason> {
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if row.catch_type_index.is_some() || row.start_bci >= row.end_bci {
        return Ok(None);
    }
    // This slice does not infer a `try` boundary after a call that may throw. In the narrowed
    // snapshot variant that call is `mark(1)`; moving the row start past it loses cleanup.
    for before in facts.bcis((0, row.start_bci)) {
        facts.charge(before)?;
        if matches!(facts.op(before), Some(Operation::Invoke(_))) {
            return Ok(None);
        }
    }
    let before_handler = facts.bcis((row.start_bci, handler.bci()));
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    for bci in before_handler.iter().chain(&exceptional) {
        facts.charge(*bci)?;
    }
    let Some((&normal_return, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    let Some((&return_load, before_return_load)) = normal_middle.split_last() else {
        return Ok(None);
    };
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let Some(cleanup_start) = before_return_load.len().checked_sub(handler_cleanup.len()) else {
        return Ok(None);
    };
    let normal_cleanup = &before_return_load[cleanup_start..];
    let Some(save) = cleanup_start
        .checked_sub(1)
        .and_then(|index| before_return_load.get(index))
        .copied()
    else {
        return Ok(None);
    };
    // Find the normal copy from the return suffix, independently of the exception row's end.
    // This lets the widened [0,23) row reveal that BCI 20 lies *inside* its own protection.
    if normal_cleanup.is_empty() || handler_cleanup.is_empty() {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup)
        .any(|bci| row.start_bci <= *bci && *bci < row.end_bci)
    {
        return Ok(None);
    }
    if row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    // A branch target inside either copy splits a canonical block. Requiring the entire normal
    // suffix in one block (the handler suffix was read from one block above) therefore prevents
    // an extra predecessor from entering after some cleanup instructions have already run.
    let normal_block = facts.block_of(normal_cleanup[0]);
    if normal_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&return_load, &normal_return])
            .any(|bci| facts.block_of(*bci) != normal_block)
    {
        return Ok(None);
    }
    let (
        Some(Operation::Store { slot: saved }),
        Some(Operation::Load { slot: returned }),
        Some(Operation::Store { slot: primary }),
        Some(Operation::Load { slot: reloaded }),
    ) = (
        facts.op(save),
        facts.op(return_load),
        facts.op(primary_store),
        facts.op(primary_load),
    )
    else {
        return Ok(None);
    };
    if saved != returned
        || primary != reloaded
        || facts.op(normal_return) != Some(&Operation::Return)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !facts.view.successor_ids(&handler).is_empty()
    {
        return Ok(None);
    }
    let (Some(normal_code), Some(handler_code)) = (
        cleanup_sequence(facts, normal_cleanup, admit_loads),
        cleanup_sequence(facts, handler_cleanup, admit_loads),
    ) else {
        return Ok(None);
    };
    if normal_code != handler_code {
        return Ok(None);
    }
    // Every protected normal edge stays protected or reaches the one normal copy. A throw has no
    // normal successor and is handled by the row. A return inside the range would skip cleanup.
    let mut protected_blocks = facts.blocks_in((row.start_bci, row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < row.start_bci || instruction.bci() >= row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty()
            && facts.end_of(block) <= row.end_bci
            && last_protected.is_some_and(|last| facts.op(last) != Some(&Operation::Throw))
        {
            return Ok(None);
        }
        for successor in successors {
            if !protected_blocks.contains(&successor) && successor.bci() != row.end_bci {
                return Ok(None);
            }
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for successor in facts.view.successor_ids(block.id()) {
            if successor == handler && block.id() != &handler {
                return Ok(None);
            }
            if normal_block == Some(&successor)
                && block.id() != &successor
                && !protected_blocks.contains(block.id())
            {
                return Ok(None);
            }
        }
    }
    // The return and rethrow consume precisely the loads of the saved value and primary.
    let (
        Some(saved_step),
        Some(return_load_step),
        Some(return_step),
        Some(primary_step),
        Some(primary_load_step),
        Some(throw_step),
    ) = (
        facts.step(save),
        facts.step(return_load),
        facts.step(normal_return),
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    )
    else {
        return Ok(None);
    };
    let one_link = |producer: &SsaInstruction, consumer: &SsaInstruction| {
        let produced = producer
            .writes()
            .iter()
            .find(|(slot, _)| matches!(slot, Slot::Stack(_)));
        let consumed = stack_operands(consumer);
        produced.is_some_and(|(_, value)| consumed.len() == 1 && facts.same(*value, consumed[0].1))
    };
    if !one_link(return_load_step.instruction, return_step.instruction)
        || !one_link(primary_load_step.instruction, throw_step.instruction)
        || !primary_step
            .instruction
            .writes()
            .iter()
            .any(|(_, written)| {
                primary_load_step
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
            })
        || !saved_step.instruction.writes().iter().any(|(_, written)| {
            return_load_step
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
    {
        return Ok(None);
    }
    // No other exception-table row may intercept a protected instruction or either cleanup.
    for bci in facts
        .bcis((row.start_bci, row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| other.ordinal != row.ordinal)
        {
            return Ok(None);
        }
    }
    let mut owned = facts.blocks_in((row.start_bci, facts.span_end(normal_return)));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let mut origins = facts.bcis((row.start_bci, facts.span_end(rethrow)));
    origins.sort_unstable();
    origins.dedup();
    Ok(Some(FinallyCopyProof {
        row_ordinal: row.ordinal,
        protected: (row.start_bci, row.end_bci),
        normal_cleanup: (
            normal_cleanup[0],
            facts.span_end(*normal_cleanup.last().unwrap()),
        ),
        handler_cleanup: (
            handler_cleanup[0],
            facts.span_end(*handler_cleanup.last().unwrap()),
        ),
        saved_return: (save, normal_return),
        fallthrough: None,
        primary: (primary_store, primary_load, rethrow),
        owned,
        join: None,
        origins,
    }))
}

/// Whether a handler's caught value passes through one local and is the exact value rethrown.
pub(super) fn caught_value_rethrown(
    facts: &Facts<'_>,
    store_bci: u32,
    load_bci: u32,
    throw_bci: u32,
) -> bool {
    let (Some(Operation::Store { slot: stored_slot }), Some(Operation::Load { slot: loaded_slot })) =
        (facts.op(store_bci), facts.op(load_bci))
    else {
        return false;
    };
    if stored_slot != loaded_slot
        || facts.op(throw_bci) != Some(&Operation::Throw)
        || !handler_binding(facts, store_bci)
    {
        return false;
    }
    let (Some(stored), Some(reloaded), Some(thrown)) = (
        facts.step(store_bci),
        facts.step(load_bci),
        facts.step(throw_bci),
    ) else {
        return false;
    };
    let stored_values: Vec<ValueId> = stored
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(local) if local == stored_slot))
        .map(|(_, value)| *value)
        .collect();
    let loaded_values: Vec<ValueId> = reloaded
        .instruction
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(local) if local == loaded_slot))
        .map(|(_, value)| *value)
        .collect();
    let produced_values: Vec<ValueId> = reloaded
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let thrown_values: Vec<ValueId> = stack_operands(thrown.instruction)
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let (Some(stored), Some(loaded), Some(produced), Some(thrown)) = (
        stored_values.first(),
        loaded_values.first(),
        produced_values.first(),
        thrown_values.first(),
    ) else {
        return false;
    };
    stored_values.len() == 1
        && loaded_values.len() == 1
        && produced_values.len() == 1
        && thrown_values.len() == 1
        && facts.same(*stored, *loaded)
        && facts.same(*produced, *thrown)
}

/// Proves the bounded two-level return-finally lowering whose normal body and inner try share one
/// canonical block. All boundaries are derived from the four catch-all rows and operation/edge
/// relations; the returned descriptor is only for rendering the two normal inner ranges.
pub(super) fn prove_nested_return_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    if facts.handlers.len() != 4
        || facts
            .handlers
            .iter()
            .any(|row| row.catch_type_index.is_some())
        || facts.canonical.blocks().len() != 6
        || !facts.canonical.unreachable().is_empty()
        || !facts.canonical.completeness().is_complete()
        || facts.order.len() > 64
        || facts.ssa.phis().len() > 32
        || facts.ssa.values().len() > 128
        || facts.canonical.blocks().first().map(|block| block.id()) != Some(current)
    {
        return Ok(None);
    }

    // Charge the complete bounded physical walk before helper comparisons so exact-operation
    // checks cannot turn this certificate into unmetered work.
    for bci in facts.order.clone() {
        facts.charge(bci)?;
    }

    let mut outer_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == current.bci() {
            outer_rows.push(row);
        }
    }
    let [outer] = outer_rows.as_slice() else {
        return Ok(None);
    };
    let mut inner_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == outer.end_bci && row.ordinal != outer.ordinal {
            inner_rows.push(row);
        }
    }
    let [inner] = inner_rows.as_slice() else {
        return Ok(None);
    };

    let Some(outer_handler) = facts.row_handler(outer) else {
        return Ok(None);
    };
    let outer_handler_steps = facts.in_block(&outer_handler);
    let Some(binding) = outer_handler_steps.first().map(SsaInstruction::bci) else {
        return Ok(None);
    };
    if !matches!(facts.op(binding), Some(Operation::Store { .. }))
        || !handler_binding(facts, binding)
    {
        return Ok(None);
    }
    let Some(inner_outer_start) = facts.next_bci(binding) else {
        return Ok(None);
    };
    let mut nested_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == inner_outer_start && row.ordinal != outer.ordinal {
            nested_rows.push(row);
        }
    }
    let [nested] = nested_rows.as_slice() else {
        return Ok(None);
    };
    let Some(nested_handler) = facts.row_handler(nested) else {
        return Ok(None);
    };
    let Some(nested_binding) = facts
        .in_block(&nested_handler)
        .first()
        .map(SsaInstruction::bci)
    else {
        return Ok(None);
    };
    if !matches!(facts.op(nested_binding), Some(Operation::Store { .. }))
        || !handler_binding(facts, nested_binding)
    {
        return Ok(None);
    }
    let Some(self_end) = facts.next_bci(nested_binding) else {
        return Ok(None);
    };
    let mut self_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.start_bci == nested_binding
            && row.end_bci == self_end
            && row.handler_bci == nested_handler.bci()
        {
            self_rows.push(row);
        }
    }
    let [self_row] = self_rows.as_slice() else {
        return Ok(None);
    };
    let Some(outer_transfer) = outer_handler_steps.last().map(SsaInstruction::bci) else {
        return Ok(None);
    };
    let Some(binding_end) = facts.next_bci(binding) else {
        return Ok(None);
    };
    let Some(last_nested_body_bci) = facts
        .bcis((nested.start_bci, nested.end_bci))
        .last()
        .copied()
    else {
        return Ok(None);
    };
    if binding != outer_handler.bci()
        || facts.op(outer_transfer) != Some(&Operation::Transfer)
        || facts.block_of(outer_transfer) != Some(&outer_handler)
        || binding_end != nested.start_bci
        || facts.block_of(last_nested_body_bci) != Some(&outer_handler)
    {
        return Ok(None);
    }
    let outer_normal_cleanup = (nested.end_bci, outer_transfer);
    let outer_normal_cleanup_bcis = facts.bcis(outer_normal_cleanup);
    let Some(last_outer_cleanup_bci) = outer_normal_cleanup_bcis.last().copied() else {
        return Ok(None);
    };
    if facts.next_bci(last_outer_cleanup_bci) != Some(outer_transfer) {
        return Ok(None);
    }
    if [
        outer.ordinal,
        inner.ordinal,
        nested.ordinal,
        self_row.ordinal,
    ]
    .into_iter()
    .collect::<BTreeSet<_>>()
    .len()
        != facts.handlers.len()
    {
        return Ok(None);
    }

    let Some(inner_handler) = facts.row_handler(inner) else {
        return Ok(None);
    };
    let Some(inner_copy) = finally_copy_shape(facts, inner) else {
        return Ok(None);
    };
    let Some(nested_copy) = finally_copy_shape(facts, nested) else {
        return Ok(None);
    };
    if inner_handler == nested_handler
        || outer_handler == inner_handler
        || outer_handler == nested_handler
        || inner_copy.entry != inner_handler
        || nested_copy.entry != nested_handler
        || inner_copy.rethrow == nested_copy.rethrow
    {
        return Ok(None);
    }

    let outer_body = facts.bcis((outer.start_bci, outer.end_bci));
    if outer_body.len() != 4
        || !matches!(facts.op(outer_body[0]), Some(Operation::Push(_)))
        || !matches!(facts.op(outer_body[1]), Some(Operation::Load { .. }))
        || !matches!(
            facts.op(outer_body[2]),
            Some(Operation::Arithmetic {
                op: crate::facts::ArithmeticOp::Divide
            })
        )
        || !matches!(facts.op(outer_body[3]), Some(Operation::Store { .. }))
        || outer_body[0] >= outer_body[1]
        || outer_body[1] >= outer_body[2]
        || outer_body[2] >= outer_body[3]
        || facts.block_of(outer_body[3]) != Some(current)
        || inner.start_bci != outer.end_bci
        || inner.end_bci <= inner.start_bci
        || facts.block_of(inner.start_bci) != Some(current)
        || facts
            .bcis((inner.start_bci, inner.end_bci))
            .last()
            .is_none_or(|bci| facts.block_of(*bci) != Some(current))
    {
        return Ok(None);
    }
    let save = outer_body[3];
    let Some(Operation::Store { slot: saved_slot }) = facts.op(save) else {
        return Ok(None);
    };
    let mut normal_transfers = Vec::new();
    for instruction in facts.in_block(current) {
        facts.charge(instruction.bci())?;
        if instruction.bci() >= inner.end_bci
            && matches!(facts.op(instruction.bci()), Some(Operation::Transfer))
        {
            normal_transfers.push(instruction.bci());
        }
    }
    let [normal_transfer] = normal_transfers.as_slice() else {
        return Ok(None);
    };
    if *normal_transfer <= inner.end_bci
        || facts.in_block(current).last().map(SsaInstruction::bci) != Some(*normal_transfer)
    {
        return Ok(None);
    }
    let normal_cleanup = (inner.end_bci, *normal_transfer);
    let nested_normal_body = facts.bcis((inner.start_bci, inner.end_bci));
    let nested_normal_cleanup = facts.bcis(normal_cleanup);
    if nested_normal_body.is_empty() || nested_normal_cleanup.is_empty() {
        return Ok(None);
    }

    let outer_handler_tail = facts.view.successor_ids(&outer_handler);
    let [rethrow_block] = outer_handler_tail.as_slice() else {
        return Ok(None);
    };
    let tail_steps = facts.in_block(rethrow_block);
    let [tail_load, tail_throw] = tail_steps else {
        return Ok(None);
    };
    if !matches!(facts.op(tail_load.bci()), Some(Operation::Load { .. }))
        || facts.op(tail_throw.bci()) != Some(&Operation::Throw)
        || !facts.view.successor_ids(&inner_handler).is_empty()
        || !facts.view.successor_ids(&nested_handler).is_empty()
        || facts.view.successor_ids(current).len() != 1
    {
        return Ok(None);
    }
    let return_successors = facts.view.successor_ids(current);
    let [return_block] = return_successors.as_slice() else {
        return Ok(None);
    };
    if return_block == &outer_handler
        || return_block == &inner_handler
        || return_block == &nested_handler
    {
        return Ok(None);
    }
    let return_steps = facts.in_block(return_block);
    let [return_load, return_instruction] = return_steps else {
        return Ok(None);
    };
    let Some(return_bci) = (facts.op(return_instruction.bci()) == Some(&Operation::Return))
        .then_some(return_instruction.bci())
    else {
        return Ok(None);
    };
    let Some(Operation::Load { slot: loaded_slot }) = facts.op(return_load.bci()) else {
        return Ok(None);
    };
    if saved_slot != loaded_slot || facts.op(outer_transfer) != Some(&Operation::Transfer) {
        return Ok(None);
    }

    let Some(normal_inner_copy) = cleanup_sequence(facts, &nested_normal_body, false) else {
        return Ok(None);
    };
    let Some(exception_inner_copy) = cleanup_sequence(facts, &inner_copy.cleanup, false) else {
        return Ok(None);
    };
    let Some(normal_outer_cleanup) = cleanup_sequence(facts, &nested_normal_cleanup, false) else {
        return Ok(None);
    };
    let Some(exception_outer_cleanup) = cleanup_sequence(facts, &nested_copy.cleanup, false) else {
        return Ok(None);
    };
    let outer_inner_body = facts.bcis((nested.start_bci, nested.end_bci));
    let Some(exceptional_inner_body) = cleanup_sequence(facts, &outer_inner_body, false) else {
        return Ok(None);
    };
    let Some(exceptional_outer_cleanup) =
        cleanup_sequence(facts, &outer_normal_cleanup_bcis, false)
    else {
        return Ok(None);
    };
    if normal_inner_copy != exceptional_inner_body
        || normal_outer_cleanup != exception_inner_copy
        || normal_outer_cleanup != exceptional_outer_cleanup
        || normal_outer_cleanup != exception_outer_cleanup
    {
        return Ok(None);
    }

    // The normal out-copy and both exceptional out-copies must be outside the rows that route
    // exceptions from the inner body. The two inner-body rows and the outer body row are disjoint.
    let mut protected = [outer, inner, nested, self_row];
    protected.sort_by_key(|row| row.ordinal);
    for bci in facts.order.clone() {
        facts.charge(bci)?;
        let expected: Vec<u32> = protected
            .iter()
            .filter(|row| row.start_bci <= bci && bci < row.end_bci)
            .map(|row| row.ordinal)
            .collect();
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
        let Some(effect) = facts
            .ssa
            .effects()
            .instructions()
            .iter()
            .find(|effect| effect.bci() == bci)
        else {
            return Ok(None);
        };
        if (effect.may_throw() && effect.handlers() != expected)
            || (!effect.may_throw() && !effect.handlers().is_empty())
        {
            return Ok(None);
        }
    }
    let effects = facts.ssa.effects().instructions();
    let throwing: BTreeSet<u32> = effects
        .iter()
        .filter(|effect| effect.may_throw())
        .map(|effect| effect.bci())
        .collect();
    let mut sites = BTreeSet::new();
    for site in facts.canonical.throw_sites() {
        facts.charge(site.bci())?;
        let Some(effect) = effects.iter().find(|effect| effect.bci() == site.bci()) else {
            return Ok(None);
        };
        if !effect.may_throw()
            || site.handlers() != effect.handlers()
            || facts.block_of(site.bci()) != Some(site.block())
            || !sites.insert(site.bci())
        {
            return Ok(None);
        }
    }
    if sites != throwing {
        return Ok(None);
    }

    // State the exception-routing obligations directly as well as checking the complete table:
    // the divide and each `in` body have exactly their own row; every `out` copy is unprotected;
    // the self-row protects only the nonthrowing caught-value store.
    for (range, ordinal) in [
        ((outer.start_bci, outer.end_bci), outer.ordinal),
        ((inner.start_bci, inner.end_bci), inner.ordinal),
        ((nested.start_bci, nested.end_bci), nested.ordinal),
    ] {
        for bci in facts.bcis(range) {
            facts.charge(bci)?;
            let actual_rows: Vec<u32> = facts.covering(bci).iter().map(|row| row.ordinal).collect();
            let Some(effect) = effects.iter().find(|effect| effect.bci() == bci) else {
                return Ok(None);
            };
            if actual_rows.as_slice() != [ordinal]
                || (effect.may_throw() && effect.handlers() != [ordinal])
                || (!effect.may_throw() && !effect.handlers().is_empty())
            {
                return Ok(None);
            }
        }
    }
    let mut unprotected_cleanup_ranges = vec![normal_cleanup, outer_normal_cleanup];
    for copy in [&inner_copy.cleanup, &nested_copy.cleanup] {
        let (Some(first), Some(last)) = (copy.first().copied(), copy.last().copied()) else {
            return Ok(None);
        };
        let range = (first, facts.span_end(last));
        if facts.bcis(range).as_slice() != copy.as_slice() {
            return Ok(None);
        }
        unprotected_cleanup_ranges.push(range);
    }
    for range in unprotected_cleanup_ranges {
        for bci in facts.bcis(range) {
            facts.charge(bci)?;
            let Some(effect) = effects.iter().find(|effect| effect.bci() == bci) else {
                return Ok(None);
            };
            if !facts.covering(bci).is_empty() || !effect.handlers().is_empty() {
                return Ok(None);
            }
        }
    }
    let self_row_bcis = facts.bcis((self_row.start_bci, self_row.end_bci));
    if self_row_bcis.as_slice() != [nested_binding]
        || effects
            .iter()
            .find(|effect| effect.bci() == nested_binding)
            .is_none_or(|effect| effect.may_throw() || !effect.handlers().is_empty())
    {
        return Ok(None);
    }

    if facts.op(*normal_transfer) != Some(&Operation::Transfer) {
        return Ok(None);
    }
    let Some(save_instruction) = facts.step(save) else {
        return Ok(None);
    };
    let stored_values: Vec<ValueId> = save_instruction
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(_)))
        .map(|(_, value)| *value)
        .collect();
    let [stored_value] = stored_values.as_slice() else {
        return Ok(None);
    };
    let reloaded_values: Vec<ValueId> = return_load
        .reads()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Local(_)))
        .map(|(_, value)| *value)
        .collect();
    let [reloaded_value] = reloaded_values.as_slice() else {
        return Ok(None);
    };
    let return_values: Vec<ValueId> = stack_operands(return_instruction)
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let [return_value] = return_values.as_slice() else {
        return Ok(None);
    };
    let loaded_stack_values: Vec<ValueId> = return_load
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let [loaded_stack_value] = loaded_stack_values.as_slice() else {
        return Ok(None);
    };
    if !facts.same(*stored_value, *reloaded_value)
        || !facts.same(*return_value, *loaded_stack_value)
        || !facts.step(outer_body[2]).is_some_and(|divide| {
            divide.instruction.writes().iter().any(|(_, value)| {
                facts.step(save).is_some_and(|store| {
                    store
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
                })
            })
        })
    {
        return Ok(None);
    }
    for (row, copy) in [(inner, &inner_copy), (nested, &nested_copy)] {
        facts.charge(copy.primary_store)?;
        facts.charge(copy.rethrow)?;
        let Some(handler) = facts.row_handler(row) else {
            return Ok(None);
        };
        let instructions = facts.in_block(&handler);
        let Some(load) = instructions.iter().rev().nth(1).map(SsaInstruction::bci) else {
            return Ok(None);
        };
        if !caught_value_rethrown(facts, copy.primary_store, load, copy.rethrow) {
            return Ok(None);
        }
    }
    if !caught_value_rethrown(facts, binding, tail_load.bci(), tail_throw.bci()) {
        return Ok(None);
    }

    let expected_blocks: BTreeSet<_> = [
        current.clone(),
        return_block.clone(),
        inner_handler.clone(),
        outer_handler.clone(),
        rethrow_block.clone(),
        nested_handler.clone(),
    ]
    .into_iter()
    .collect();
    if expected_blocks.len() != facts.canonical.blocks().len()
        || facts
            .canonical
            .blocks()
            .iter()
            .map(|block| block.id().clone())
            .collect::<BTreeSet<_>>()
            != expected_blocks
    {
        return Ok(None);
    }
    let expected_edges = BTreeSet::from([
        (
            CanonicalEdgeKind::Normal,
            current.clone(),
            return_block.clone(),
        ),
        (
            CanonicalEdgeKind::Normal,
            outer_handler.clone(),
            rethrow_block.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: inner.ordinal,
            },
            current.clone(),
            inner_handler.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: outer.ordinal,
            },
            current.clone(),
            outer_handler.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: nested.ordinal,
            },
            outer_handler.clone(),
            nested_handler.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: self_row.ordinal,
            },
            nested_handler.clone(),
            nested_handler.clone(),
        ),
    ]);
    let mut actual_edges = BTreeSet::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        actual_edges.insert((edge.kind(), edge.from().clone(), edge.to().clone()));
    }
    if actual_edges != expected_edges {
        return Ok(None);
    }

    let Some(binding_end) = facts.next_bci(binding) else {
        return Ok(None);
    };
    let mut pieces = vec![
        (outer.start_bci, outer.end_bci),
        (inner.start_bci, inner.end_bci),
        normal_cleanup,
        (*normal_transfer, facts.span_end(*normal_transfer)),
        (inner_copy.entry.bci(), facts.span_end(inner_copy.rethrow)),
        (outer_handler.bci(), binding_end),
        (nested.start_bci, nested.end_bci),
        outer_normal_cleanup,
        (outer_transfer, facts.span_end(outer_transfer)),
        (nested_handler.bci(), facts.end_of(&nested_handler)),
        (rethrow_block.bci(), facts.end_of(rethrow_block)),
        (return_block.bci(), facts.end_of(return_block)),
    ];
    pieces.sort_unstable();
    let end = facts.end_of(rethrow_block).max(facts.end_of(return_block));
    if explained(facts, current.bci(), end, &pieces).is_err() {
        return Ok(None);
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        if !expected_blocks.contains(block.id())
            || facts.in_block(block.id()).iter().any(|instruction| {
                !pieces
                    .iter()
                    .any(|piece| piece.0 <= instruction.bci() && instruction.bci() < piece.1)
            })
        {
            return Ok(None);
        }
    }
    let owned = expected_blocks.into_iter().collect::<Vec<_>>();
    let facts_read = facts.order.clone();
    poll(facts.budget, Some(end))?;
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (outer.end_bci, *normal_transfer),
            completion: FinallyCompletion::SavedReturn {
                save,
                returns: return_bci,
            },
            row_ordinal: outer.ordinal,
            structured: false,
        },
        lead: (current.bci(), current.bci()),
        body: (outer.start_bci, outer.end_bci),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: Some(NestedFinallyCleanup::InnerTry(NestedInnerFinally {
            inner_body: (inner.start_bci, inner.end_bci),
            normal_cleanup,
        })),
        facts: facts_read,
    }))
}

/// The null lead's slot identity: both cleanup copies' call reads the slot the lead initialised.
///
/// The copy proof is structural: the two copies match instruction for instruction, but the `Load`
/// it compares says only "the same slot", not "the value the statement's own flow has". Folding
/// the two calls into one `finally` restates the source only where every argument of the one call
/// each copy makes is the lead slot's own value flow — the `null` the lead writes or the
/// assignment the body fills the slot with, expanded through the joins the read's block put in
/// the way ([`local_null_handler_provenance`]) — and the lead's store and the body's assignments
/// are the only definitions that slot has anywhere the statement owns, either copy included.
/// Anything else — a constant, a call result, another slot's value, a definition the copies or
/// the handler add — is a shape this slice refuses.
pub(super) fn null_lead_copies_read_the_lead(
    facts: &mut Facts<'_>,
    proof: &FinallyCopyProof,
    start: u32,
    slot: u16,
) -> Result<bool, StopReason> {
    // The statement's own definitions of the slot: the lead's store, and the body's assignments.
    // The body must assign — the source declares, then fills — and no other store of the slot
    // may run anywhere the statement owns.
    let Some(lead_store) = facts.previous_bci(proof.protected.0) else {
        return Ok(false);
    };
    let body_stores: Vec<u32> = facts
        .bcis(proof.protected)
        .into_iter()
        .filter(|bci| {
            matches!(
                facts.op(*bci),
                Some(Operation::Store { slot: filled }) if *filled == slot
            )
        })
        .collect();
    if body_stores.is_empty() {
        return Ok(false);
    }
    let end = facts.span_end(proof.primary.2);
    for bci in facts.bcis((start, end)) {
        facts.charge(bci)?;
        let fills_slot = matches!(
            facts.op(bci),
            Some(Operation::Store { slot: filled }) if *filled == slot
        );
        if fills_slot && lead_store != bci && !body_stores.contains(&bci) {
            return Ok(false);
        }
    }
    let local_written = |step: Step<'_>| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written, value)| (*written == Slot::Local(slot)).then_some(*value))
    };
    let Some(lead_value) = facts.step(lead_store).and_then(local_written) else {
        return Ok(false);
    };
    let body_values: Vec<ValueId> = body_stores
        .iter()
        .filter_map(|bci| facts.step(*bci).and_then(local_written))
        .collect();
    for (cleanup, entry, require_body) in [
        (proof.normal_cleanup, proof.normal_cleanup.0, true),
        (proof.handler_cleanup, proof.primary.0, false),
    ] {
        let bcis = facts.bcis(cleanup);
        let Some(sequence) = cleanup_sequence(facts, &bcis, true) else {
            return Ok(false);
        };
        // The one call each copy makes: its descriptor names the arguments, and every argument's
        // producer inside the copy must be a read of the lead slot itself.
        let Some((_, (target, producers))) =
            sequence
                .iter()
                .enumerate()
                .find_map(|(ordinal, entry)| match entry {
                    (Operation::Invoke(target), producers) => Some((ordinal, (target, producers))),
                    _ => None,
                })
        else {
            return Ok(false);
        };
        let Some((parameters, _)) = parse_method_bytes(&target.raw_descriptor().0) else {
            return Ok(false);
        };
        if producers.len() < parameters.len() {
            return Ok(false);
        }
        let mut reads = Vec::new();
        for producer in &producers[producers.len() - parameters.len()..] {
            let Some((Operation::Load { slot: read }, _)) = sequence.get(*producer) else {
                return Ok(false);
            };
            if *read != slot {
                return Ok(false);
            }
            let Some(value) = facts
                .step(bcis[*producer])
                .and_then(|step| {
                    step.instruction
                        .reads()
                        .iter()
                        .find(|(read_slot, _)| *read_slot == Slot::Local(slot))
                })
                .map(|(_, value)| *value)
            else {
                return Ok(false);
            };
            reads.push(value);
        }
        // Each argument's read is the merged value flow of the lead and the body's own
        // assignments. The normal copy runs the body to its end, so its read names a body
        // value; the handler copy may be entered before the body stored, and its read may name
        // the lead's `null` alone — either way no definition outside the two may reach it.
        for value in reads {
            let proven =
                local_null_handler_provenance(facts, value, lead_value, &body_values, entry, slot)?;
            if require_body && !proven {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The two reads are separate instructions and separate SSA values. The first is used only by
/// `ifnull`; the second is the receiver of the one optional call. A source `if (t != null)
/// t.doFinally()` preserves both reads, including when the protected body changed `t`.
fn conditional_cleanup_copy(
    facts: &Facts<'_>,
    copy: &[u32; 6],
    null_exit: u32,
) -> Option<(Operation, Operation)> {
    let [
        first_load,
        first_field,
        branch,
        second_load,
        second_field,
        call,
    ] = *copy;
    let field = facts.op(first_field)?.clone();
    let invoke = facts.op(call)?.clone();
    if facts.op(first_load) != Some(&Operation::Load { slot: 0 })
        || facts.op(second_load) != Some(&Operation::Load { slot: 0 })
        || facts.op(second_field) != Some(&field)
        || facts.op(branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: null_exit,
            })
        || !matches!(&field, Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: false,
            descriptor,
            ..
        } if descriptor.0.starts_with(b"L") && descriptor.0.ends_with(b";"))
        || !matches!(&invoke, Operation::Invoke(target)
            if target.kind() == InvokeKind::Virtual
                && target.descriptor() == "()V"
                && matches!(&field, Operation::Field { descriptor, .. }
                    if descriptor.0 == [b"L".as_slice(), &target.raw_owner().0, b";"].concat()))
    {
        return None;
    }
    let steps: Vec<_> = copy
        .iter()
        .map(|bci| facts.step(*bci))
        .collect::<Option<_>>()?;
    for index in [0, 3] {
        let [(Slot::Local(0), receiver)] = steps[index].instruction.reads() else {
            return None;
        };
        if !matches!(
            facts.ssa.value(facts.resolve(*receiver)).def(),
            Definition::Entry {
                slot: Slot::Local(0),
                ..
            }
        ) {
            return None;
        }
    }
    for (producer, consumer) in [(0, 1), (1, 2), (3, 4), (4, 5)] {
        let outputs: Vec<_> = steps[producer]
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let inputs = stack_operands(steps[consumer].instruction);
        if outputs.len() != 1
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
            || facts
                .order
                .iter()
                .filter(|bci| {
                    facts.step(**bci).is_some_and(|step| {
                        stack_operands(step.instruction)
                            .iter()
                            .any(|(_, value)| facts.same(*value, outputs[0].1))
                    })
                })
                .count()
                != 1
        {
            return None;
        }
    }
    let first_value = steps[1]
        .instruction
        .writes()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Stack(_)))?
        .1;
    let second_value = steps[4]
        .instruction
        .writes()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Stack(_)))?
        .1;
    if facts.same(first_value, second_value) {
        return None;
    }
    Some((field, invoke))
}

/// A bounded Java 8 void finally whose normal and exceptional copies each contain exactly one
/// null branch and one optional call. This is independent of the straight-copy certificate.
pub(super) fn prove_conditional_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [row] = facts.handlers else {
        return Ok(None);
    };
    if row.catch_type_index.is_some()
        || row.start_bci != 0
        || row.start_bci != current.bci()
        || row.start_bci >= row.end_bci
        || facts.order.len() > 64
        || facts.row_handler(row).as_ref().map(CanonicalBlockId::bci) != Some(row.handler_bci)
    {
        return Ok(None);
    }
    let Some(&normal_return) = facts.order.last() else {
        return Ok(None);
    };
    let normal = facts.bcis((row.end_bci, row.handler_bci));
    let handler = facts.bcis((row.handler_bci, normal_return));
    let ([n0, n1, n2, n3, n4, n5, n6], [h0, h1, h2, h3, h4, h5, h6, h7, h8]) =
        (normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    let normal_copy = [*n0, *n1, *n2, *n3, *n4, *n5];
    let handler_copy = [*h1, *h2, *h3, *h4, *h5, *h6];
    if facts.op(*n6) != Some(&Operation::Transfer)
        || facts.op(normal_return) != Some(&Operation::Return)
        || !facts
            .step(normal_return)
            .is_some_and(|step| stack_operands(step.instruction).is_empty())
        || !matches!(facts.op(*h0), Some(Operation::Store { .. }))
        || !matches!(facts.op(*h7), Some(Operation::Load { .. }))
        || facts.op(*h8) != Some(&Operation::Throw)
        || facts.next_bci(*h8) != Some(normal_return)
    {
        return Ok(None);
    }
    let Some((normal_field, normal_call)) =
        conditional_cleanup_copy(facts, &normal_copy, normal_return)
    else {
        return Ok(None);
    };
    let Some((handler_field, handler_call)) = conditional_cleanup_copy(facts, &handler_copy, *h7)
    else {
        return Ok(None);
    };
    if normal_field != handler_field || normal_call != handler_call {
        return Ok(None);
    }
    let (Some(Operation::Store { slot: stored }), Some(Operation::Load { slot: loaded })) =
        (facts.op(*h0), facts.op(*h7))
    else {
        return Ok(None);
    };
    let (Some(store), Some(load), Some(throw)) =
        (facts.step(*h0), facts.step(*h7), facts.step(*h8))
    else {
        return Ok(None);
    };
    let store_input = stack_operands(store.instruction);
    let throw_input = stack_operands(throw.instruction);
    if stored != loaded
        || store_input.len() != 1
        || throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*stored)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let protected = facts.blocks_in((row.start_bci, row.end_bci));
    let normal_blocks = facts.blocks_in((row.end_bci, row.handler_bci));
    let handler_blocks = facts.blocks_in((row.handler_bci, normal_return));
    let (
        Some(normal_entry),
        Some(normal_call_block),
        Some(handler_entry),
        Some(handler_call_block),
        Some(rethrow_block),
        Some(return_block),
    ) = (
        facts.block_at(*n0),
        facts.block_at(*n3),
        facts.block_at(*h0),
        facts.block_at(*h4),
        facts.block_at(*h7),
        facts.block_at(normal_return),
    )
    else {
        return Ok(None);
    };
    if protected.is_empty()
        || normal_blocks.is_empty()
        || handler_blocks.is_empty()
        || !facts.canonical.unreachable().is_empty()
        || facts.canonical.blocks().len()
            != protected.len() + normal_blocks.len() + handler_blocks.len() + 1
        || facts
            .view
            .successor_ids(&normal_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([normal_call_block.clone(), return_block.clone()])
        || facts.view.successor_ids(&normal_call_block) != [return_block.clone()]
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_call_block.clone(), rethrow_block.clone()])
        || facts.view.successor_ids(&handler_call_block) != [rethrow_block.clone()]
        || !facts.view.successor_ids(&rethrow_block).is_empty()
        || !facts.view.successor_ids(&return_block).is_empty()
    {
        return Ok(None);
    }
    for bci in facts.bcis((row.start_bci, facts.span_end(normal_return))) {
        facts.charge(bci)?;
        let expected = if bci < row.end_bci {
            vec![row.ordinal]
        } else {
            Vec::new()
        };
        if facts
            .covering(bci)
            .iter()
            .map(|entry| entry.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (bci < row.end_bci && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_protected = protected.contains(block.id());
            let from_normal = normal_blocks.contains(block.id());
            let from_handler = handler_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    from_protected && handler_ordinal == row.ordinal && edge.to() == &handler_entry
                }
                CanonicalEdgeKind::Normal if from_protected => {
                    protected.contains(edge.to()) || edge.to() == &normal_entry
                }
                CanonicalEdgeKind::Normal if from_normal => {
                    normal_blocks.contains(edge.to()) || edge.to() == &return_block
                }
                CanonicalEdgeKind::Normal if from_handler => handler_blocks.contains(edge.to()),
                CanonicalEdgeKind::Normal => false,
                CanonicalEdgeKind::Return { .. } => block.id() == &return_block,
                CanonicalEdgeKind::Call { .. } => false,
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let owned = facts.blocks_in((row.start_bci, facts.span_end(normal_return)));
    let origins = facts.bcis((row.start_bci, facts.span_end(normal_return)));
    Ok(Some(Plan {
        shape: Shape::ConditionalFinally {
            row_ordinal: row.ordinal,
            normal_cleanup: (*n0, row.handler_bci),
            handler_cleanup: (*h0, facts.span_end(*h8)),
            normal_return,
        },
        lead: (row.start_bci, row.start_bci),
        body: (row.start_bci, row.end_bci),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One release copy of the lock-guard skeleton, read as the three instructions that shape writes:
/// a load of the lock's receiver, the instance field read on it, and the release call.
///
/// The answer is the release target and the SSA value the load read — the value both copies must
/// share and the acquisition's own field read must be on. Two copies are compared by that value and
/// by the field, never by their physical `ValueId`s: the field read each copy makes is a definition
/// of its own.
fn lock_guard_copy(facts: &Facts<'_>, copy: &[u32]) -> Option<(crate::facts::CallTarget, ValueId)> {
    let [load, field, call] = copy else {
        return None;
    };
    let Some(Operation::Load { slot }) = facts.op(*load) else {
        return None;
    };
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Read,
        is_static: false,
        ..
    }) = facts.op(*field)
    else {
        return None;
    };
    let Some(Operation::Invoke(target)) = facts.op(*call) else {
        return None;
    };
    let load_step = facts.step(*load)?;
    let field_step = facts.step(*field)?;
    let call_step = facts.step(*call)?;
    let [(read_slot, receiver)] = load_step.instruction.reads() else {
        return None;
    };
    if read_slot != &Slot::Local(*slot) {
        return None;
    }
    // The field read consumes exactly the value the load produced, and the call exactly the field's.
    let [(Slot::Stack(0), read)] = field_step.instruction.reads() else {
        return None;
    };
    if !load_step
        .instruction
        .writes()
        .iter()
        .any(|(written, value)| matches!(written, Slot::Stack(_)) && facts.same(*value, *read))
    {
        return None;
    }
    let [(Slot::Stack(0), called)] = call_step.instruction.reads() else {
        return None;
    };
    if !field_step
        .instruction
        .writes()
        .iter()
        .any(|(written, value)| matches!(written, Slot::Stack(_)) && facts.same(*value, *called))
    {
        return None;
    }
    Some((target.clone(), facts.resolve(*receiver)))
}

/// The release copies of one `finally` body, in the order the source writes them: consecutive
/// [`lock_guard_copy`] groups of three instructions, one group per statement the clause holds.
///
/// The nested-lock statement's clause is a **sequence** — `b.unlock(); a.unlock();` — so the copy
/// the proof compares is the whole run, group by group. This slice's own bound is two groups; the
/// one-group answer is the shape the single `unlock()` clause has always had, read by the same
/// three-instruction grammar, so nothing about that clause's reading changes here.
fn lock_guard_copies(
    facts: &Facts<'_>,
    copy: &[u32],
) -> Option<Vec<(crate::facts::CallTarget, ValueId)>> {
    if copy.is_empty() || !copy.len().is_multiple_of(3) || copy.len() > 6 {
        return None;
    }
    let mut copies = Vec::with_capacity(copy.len() / 3);
    for group in copy.chunks(3) {
        copies.push(lock_guard_copy(facts, group)?);
    }
    Some(copies)
}

/// The lock guard's **void completion** where the canonical graph fused the method's own
/// value-less `return` into the release copy's block, as the instruction span the run ends at
/// (`recover-branching-guard-body`).
///
/// The `Void` form proves that return as a block of its own — one `Return`, nothing on the stack,
/// reached from nowhere but the transfer. A **branching** protected body puts the release copy in
/// a block of its own, and that block carries no exception edge, so nothing else enters the
/// return and the canonical graph fuses the single-successor/single-predecessor chain: the
/// transfer has no successor block to state, and the completion is the block's own tail after it.
///
/// This is the sibling of the resource guard's tail-span reading (`recover-loop-test-copy-store`):
/// the same fusion, read on the same block, with the **void** completion's own criterion instead
/// of "the statements the run continues with". The tail is exactly the method's own value-less
/// `return` and nothing else, so a tail that holds control flow, a second instruction, or a
/// completion that carries a value stays refused here — as it stays refused where the same return
/// is a block of its own.
fn fused_void_return(facts: &Facts<'_>, transfer: u32) -> Option<(u32, u32)> {
    let block = facts.block_of(transfer)?;
    let instructions = facts.in_block(block);
    let position = instructions
        .iter()
        .position(|instruction| instruction.bci() == transfer)?;
    let [returns] = &instructions[position + 1..] else {
        return None;
    };
    if facts.op(returns.bci()) != Some(&Operation::Return)
        || !facts
            .step(returns.bci())
            .is_some_and(|step| stack_operands(step.instruction).is_empty())
    {
        return None;
    }
    Some((returns.bci(), facts.span_end(returns.bci())))
}

/// The lock-guard certificate: `lock(); try { … } finally { unlock(); }`, and the nested-lock
/// statement beside it: `a.lock(); b.lock(); try { … } finally { b.unlock(); a.unlock(); }`.
///
/// This is a shape of its own beside the resource-close copies, not a relaxation of them. What it
/// proves, instruction by instruction, is:
///
/// * exactly one catch-all row, and the protected range begins where this walk's block does or
///   after it — the instructions of the block before the range are the statement's **lead**, the
///   run the acquisitions stand in, and no row of the table covers one of them;
/// * one or two invocations before the protected range — the acquisitions — whose receivers are
///   instance field reads, and every one of those fields is written nowhere in the method;
/// * both release copies are the same sequence of one or two three-instruction groups, each group
///   loading the same SSA value of a receiver (the definition the matching acquisition's own read
///   is on), reading the same field and calling the same target, and the groups pair with the
///   acquisitions in **reverse** order — the last acquisition's object is released first, which is
///   the nested-lock statement's own invariant;
/// * the handler is exactly `astore; <copies>; aload; athrow`, the rethrow of the value it bound, and
///   has no successor: no other effect runs on the exceptional path;
/// * the release copies lie outside the protected range (a release that could re-enter the handler
///   would run twice) and no instruction of the range returns (a return inside the range would skip
///   the release the source's `finally` runs);
/// * every normal exit of the protected range reaches the release, and every exception edge out of
///   it is this row's — so the two copies cover exactly the exits the one `finally` covers;
/// * the completion is one of the forms javac writes: a saved value returned after the release, a
///   transfer to the method's own value-less return where that return is a block of its own, or the
///   same transfer where the canonical graph fused the trailing return into the release copy's
///   block ([`fused_void_return`], the form a branching body's release copy takes).
///
/// The lead is what admits a call that **may throw**: `lockInterruptibly()` is an acquisition like
/// any other exactly when the row set leaves it outside every protected range, because then the
/// call must complete before the range begins — a throw from it never enters the range and the
/// release must not run, which is what the bytecode itself states. A call the table covers is not
/// this certificate's, and neither is one after the range begins.
///
/// The protected body itself is not this proof's: the walk recovers it as a region of its own, loops
/// included, and the statement is presented only when that walk covered the exact blocks the body's
/// instructions occupy.
pub(super) fn prove_lock_guard_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [row] = facts.handlers else {
        return Ok(None);
    };
    if row.catch_type_index.is_some()
        || row.start_bci < current.bci()
        || row.start_bci >= row.end_bci
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if handler.bci() != row.handler_bci || !facts.view.successor_ids(&handler).is_empty() {
        return Ok(None);
    }
    // The statement's lead: the instructions of this block before the protected range begins. This
    // is where the acquisitions stand, and no row of the table may cover one of them — the row set
    // itself states the ordering a call that may throw needs: it completes before the range, so a
    // throw from it never enters and the release must not run.
    let lead: Vec<u32> = facts.bcis((current.bci(), row.start_bci));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    if lead.iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return) | Some(Operation::Throw)
        )
    }) {
        return Ok(None);
    }
    // The acquisitions: the invocations before the protected range. A nested-lock statement takes
    // up to two of them, and each release copy below pairs with one of them; a call the table
    // covers is not an acquisition this proof states.
    let before: Vec<u32> = facts.bcis((0, row.start_bci));
    let acquisitions: Vec<u32> = before
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Invoke(_))))
        .collect();
    if acquisitions.is_empty() || acquisitions.len() > 2 {
        return Ok(None);
    }
    for acquire in &acquisitions {
        facts.charge(*acquire)?;
        if !facts.covering(*acquire).is_empty() {
            return Ok(None);
        }
    }
    for bci in &before {
        facts.charge(*bci)?;
    }
    // The handler's own instructions: bind, copy, reload, rethrow.
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: primary }), Some(Operation::Load { slot: reloaded })) =
        (facts.op(primary_store), facts.op(primary_load))
    else {
        return Ok(None);
    };
    if handler_cleanup.is_empty()
        || primary != reloaded
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let throw_input = stack_operands(throw.instruction);
    if throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*primary)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let Some(handler_copies) = lock_guard_copies(facts, handler_cleanup) else {
        return Ok(None);
    };
    // The normal path: the release copy, then this shape's completion.
    let before_handler = facts.bcis((row.start_bci, handler.bci()));
    let Some((&normal_last, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    let (normal_cleanup, completion) = match facts.op(normal_last) {
        Some(&Operation::Return) => {
            let Some((&return_load, before_return_load)) = normal_middle.split_last() else {
                return Ok(None);
            };
            let Some(Operation::Load { slot: returned }) = facts.op(return_load) else {
                return Ok(None);
            };
            let Some(cleanup_start) = before_return_load.len().checked_sub(handler_cleanup.len())
            else {
                return Ok(None);
            };
            let normal_cleanup = &before_return_load[cleanup_start..];
            let Some(&save) = cleanup_start
                .checked_sub(1)
                .and_then(|index| before_return_load.get(index))
            else {
                return Ok(None);
            };
            let (Some(Operation::Store { slot: saved }), Some(save_step), Some(load_step)) =
                (facts.op(save), facts.step(save), facts.step(return_load))
            else {
                return Ok(None);
            };
            // The one link the saved return makes: the load the return reads is the store's own value.
            if saved != returned
                || !save_step
                    .instruction
                    .writes()
                    .iter()
                    .any(|(slot, written)| {
                        *slot == Slot::Local(*saved)
                            && load_step
                                .instruction
                                .reads()
                                .iter()
                                .any(|(_, read)| facts.same(*written, *read))
                    })
            {
                return Ok(None);
            }
            (
                normal_cleanup,
                LockGuardCompletion::SavedReturn {
                    save,
                    returns: normal_last,
                },
            )
        }
        Some(&Operation::Transfer) => {
            let Some(cleanup_start) = normal_middle.len().checked_sub(handler_cleanup.len()) else {
                return Ok(None);
            };
            let normal_cleanup = &normal_middle[cleanup_start..];
            let Some(normal_block) = facts.block_of(normal_last) else {
                return Ok(None);
            };
            let successors = facts.view.successor_ids(normal_block);
            let completion = match successors.as_slice() {
                // The method's own trailing value-less return was **fused** into the release
                // copy's block — the canonical graph fuses a single-successor/single-predecessor
                // chain, and a branching body puts the copy in a block of its own with no
                // exception edge of its own, so nothing else enters that return — and the transfer
                // has no successor block to state. The completion is that return read as the
                // block's own tail after the transfer ([`fused_void_return`]), and the run ends
                // where the block does: the builder writes the tail after the `try` statement.
                [] => {
                    let Some(span) = fused_void_return(facts, normal_last) else {
                        return Ok(None);
                    };
                    LockGuardCompletion::Continues {
                        transfer: normal_last,
                        continuation: Continuation::Tail { span },
                    }
                }
                // The transfer's one successor is the method's own value-less return, reached from
                // nowhere else and continuing nowhere.
                _ => {
                    let Some(return_block) = successors.first().cloned() else {
                        return Ok(None);
                    };
                    let returns = return_block.bci();
                    let (Some(return_node), Some(normal_node)) = (
                        facts.view.index_of(&return_block),
                        facts.view.index_of(normal_block),
                    ) else {
                        return Ok(None);
                    };
                    if facts.in_block(&return_block).len() != 1
                        || facts.op(returns) != Some(&Operation::Return)
                        || !facts
                            .step(returns)
                            .is_some_and(|step| stack_operands(step.instruction).is_empty())
                        || !facts.view.successor_ids(&return_block).is_empty()
                        || facts.view.predecessors(return_node) != [normal_node]
                    {
                        return Ok(None);
                    }
                    LockGuardCompletion::Void {
                        transfer: normal_last,
                        returns,
                    }
                }
            };
            (normal_cleanup, completion)
        }
        _ => return Ok(None),
    };
    if normal_cleanup.is_empty() {
        return Ok(None);
    }
    let Some(normal_copies) = lock_guard_copies(facts, normal_cleanup) else {
        return Ok(None);
    };
    // The two copies release the same targets on the same values, group by group.
    if normal_copies != handler_copies {
        return Ok(None);
    }
    // Each copy's own three instructions are the same grammar on the same value as one
    // acquisition's: the field read it calls on is the field the copy reads, from the definition
    // the copy loads. The pairing is the **reverse** of the acquisition order — the last
    // acquisition's object is the first release — which is the nested-lock statement's own
    // invariant, and it is what makes the one `finally` the source's clause.
    if acquisitions.len() != normal_copies.len() {
        return Ok(None);
    }
    let mut fields = Vec::with_capacity(acquisitions.len());
    for (index, copy) in normal_cleanup.chunks(3).enumerate() {
        let acquire = acquisitions[acquisitions.len() - 1 - index];
        let (Some(acquire_field), Some(acquire_load)) = (
            facts.previous_bci(acquire),
            facts
                .previous_bci(acquire)
                .and_then(|field| facts.previous_bci(field)),
        ) else {
            return Ok(None);
        };
        let Some((_, acquire_value)) =
            lock_guard_copy(facts, &[acquire_load, acquire_field, acquire])
        else {
            return Ok(None);
        };
        if facts.op(acquire_field) != facts.op(copy[1]) || acquire_value != normal_copies[index].1 {
            return Ok(None);
        }
        fields.push(facts.op(acquire_field).cloned());
    }
    // The value is an entry definition — the method's own `this` (or a parameter), never a value
    // the body wrote — so the field read at the release is the field read at the acquisition.
    if normal_copies.iter().any(|(_, value)| {
        !matches!(
            facts.ssa.value(facts.resolve(*value)).def(),
            Definition::Entry { .. }
        )
    }) {
        return Ok(None);
    }
    // Every acquired field is written nowhere in the method.
    let order = facts.order.clone();
    for bci in &order {
        facts.charge(*bci)?;
        if matches!(
            facts.op(*bci),
            Some(Operation::Field {
                access: crate::facts::FieldAccess::Write,
                ..
            }) if fields.iter().any(|field| field.as_ref() == facts.op(*bci))
        ) {
            return Ok(None);
        }
    }
    // The range the release follows, and the two copies' own coverage.
    if row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup.iter())
        .any(|bci| row.start_bci <= *bci && *bci < row.end_bci)
    {
        return Ok(None);
    }
    let normal_block = facts.block_of(normal_cleanup[0]);
    if normal_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&normal_last])
            .any(|bci| facts.block_of(*bci) != normal_block)
    {
        return Ok(None);
    }
    let mut protected_blocks = facts.blocks_in((row.start_bci, row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < row.start_bci || instruction.bci() >= row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty()
            && facts.end_of(block) <= row.end_bci
            && last_protected.is_some_and(|last| facts.op(last) != Some(&Operation::Throw))
        {
            return Ok(None);
        }
        // A block that holds the range's own end leaves the range *through* the release copy the
        // block continues into: its successors are the completion's, and the checks below read
        // them. A block that ends inside the range may not leave it anywhere else — such an exit
        // would skip the release the one `finally` runs.
        if facts.end_of(block) <= row.end_bci {
            for successor in successors {
                if !protected_blocks.contains(&successor) && successor.bci() != row.end_bci {
                    return Ok(None);
                }
            }
        }
    }
    // No other row covers a protected instruction or either copy, and every exception edge out of
    // the protected range is this row's own — the handler is entered from the body and nowhere else.
    for bci in facts
        .bcis((row.start_bci, row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| other.ordinal != row.ordinal)
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    if edge.to() != &handler
                        || handler_ordinal != row.ordinal
                        || !protected_blocks.contains(block.id())
                    {
                        return Ok(None);
                    }
                }
                CanonicalEdgeKind::Call { .. } => return Ok(None),
                CanonicalEdgeKind::Normal | CanonicalEdgeKind::Return { .. } => {}
            }
        }
    }
    let mut owned = facts.blocks_in((current.bci(), handler.bci()));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let end = facts.span_end(rethrow);
    let origins: Vec<u32> = facts.bcis((row.start_bci, end));
    let join = match completion {
        LockGuardCompletion::SavedReturn { .. } => None,
        LockGuardCompletion::Void { returns, .. } => facts.block_at(returns),
        LockGuardCompletion::Continues {
            ref continuation, ..
        } => match continuation {
            Continuation::Block(block) => Some(block.clone()),
            Continuation::Tail { .. } => None,
        },
    };
    Ok(Some(Plan {
        shape: Shape::LockGuardFinally {
            row_ordinal: row.ordinal,
            acquires: acquisitions.clone(),
            normal_cleanup: (
                normal_cleanup[0],
                facts.span_end(*normal_cleanup.last().unwrap()),
            ),
            handler_cleanup: (
                handler_cleanup[0],
                facts.span_end(*handler_cleanup.last().unwrap()),
            ),
            completion,
        },
        lead: (current.bci(), row.start_bci),
        body: (row.start_bci, row.end_bci),
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// The straight-increment finally: one catch-all row over a body that states no instruction which
/// can raise, two cleanup copies that are the same pure `iinc` run, and a normal path whose one
/// transfer hands the run to one block of its own.
///
/// The handler is entered with the exception it binds on the stack, stores it into its parameter,
/// runs the copy and rethrows that one value — the same chain the lock guard reads its release
/// with — and the row set states the ordering: the lead before the range is covered by nothing, so
/// a `finally` folded from the two copies runs once per exit path on the slots the increments
/// name. The reading keeps the shape the dead handler edge belongs to: nothing in the body can
/// raise, so the edge the table states is one no instruction takes, and the clause presents what
/// the flat reading left as an uncovered block.
pub(super) fn prove_straight_increment_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [row] = facts.handlers else {
        return Ok(None);
    };
    if row.catch_type_index.is_some()
        || row.start_bci >= row.end_bci
        || row.start_bci < current.bci()
        || facts.block_of(row.start_bci) != Some(current)
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    if handler.bci() != row.handler_bci || !facts.view.successor_ids(&handler).is_empty() {
        return Ok(None);
    }
    // The statement's lead: the run this block states before the protected range begins. No row
    // of the table covers one of its instructions — the ordering the one `finally` needs — and it
    // completes into the range, so no `return` or `athrow` stands there.
    let lead: Vec<u32> = facts.bcis((current.bci(), row.start_bci));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    if lead.iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return) | Some(Operation::Throw)
        )
    }) {
        return Ok(None);
    }
    // The handler's own instructions: bind, copy, reload, rethrow.
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: primary }), Some(Operation::Load { slot: reloaded })) =
        (facts.op(primary_store), facts.op(primary_load))
    else {
        return Ok(None);
    };
    if primary != reloaded
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let throw_input = stack_operands(throw.instruction);
    if throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*primary)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let Some(handler_increments) = straight_increment_copy(facts, handler_cleanup, *primary) else {
        return Ok(None);
    };
    // The normal path: the copy, then the one transfer to the statement's continuation. The
    // certificate reads no other completion — a saved return, a fused tail or the lock guard's own
    // bare void `return` is another shape's, and the copies' grammar already told this one.
    let before_handler = facts.bcis((row.start_bci, handler.bci()));
    let Some((&normal_last, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    if facts.op(normal_last) != Some(&Operation::Transfer) {
        return Ok(None);
    }
    let Some(cleanup_start) = normal_middle.len().checked_sub(handler_cleanup.len()) else {
        return Ok(None);
    };
    let normal_cleanup = &normal_middle[cleanup_start..];
    let Some(normal_block) = facts.block_of(normal_last) else {
        return Ok(None);
    };
    let continuations = facts.view.successor_ids(normal_block);
    let [continuation] = continuations.as_slice() else {
        return Ok(None);
    };
    let (Some(continuation_node), Some(normal_node)) = (
        facts.view.index_of(continuation),
        facts.view.index_of(normal_block),
    ) else {
        return Ok(None);
    };
    if facts.view.predecessors(continuation_node) != [normal_node] {
        return Ok(None);
    }
    if facts.in_block(continuation).len() == 1
        && matches!(facts.op(continuation.bci()), Some(Operation::Return))
        && facts
            .step(continuation.bci())
            .is_some_and(|step| stack_operands(step.instruction).is_empty())
    {
        return Ok(None);
    }
    let Some(normal_increments) = straight_increment_copy(facts, normal_cleanup, *primary) else {
        return Ok(None);
    };
    // The two copies are the same run of increments — slot and amount together. A same-slot
    // different-amount pair is the two statements the source wrote, not one `finally` both paths
    // run, so the whole `Operation` is what the comparison reads.
    if normal_increments != handler_increments {
        return Ok(None);
    }
    // The range the normal copy follows, and the copies' own placement outside it.
    if row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup.iter())
        .any(|bci| row.start_bci <= *bci && *bci < row.end_bci)
    {
        return Ok(None);
    }
    let cleanup_block = facts.block_of(normal_cleanup[0]);
    if cleanup_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&normal_last])
            .any(|bci| facts.block_of(*bci) != cleanup_block)
    {
        return Ok(None);
    }
    let mut protected_blocks = facts.blocks_in((row.start_bci, row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    // The body is the region walk's to present, and the shape this certificate reads states no
    // instruction that can raise: the canonical throw sites name every instruction that can, and
    // none of them stands in the range — the handler edge this certificate accounts for is one no
    // instruction takes, which is exactly the presentation gap the clause closes.
    facts.charge(row.start_bci)?;
    if facts
        .canonical
        .throw_sites()
        .iter()
        .any(|site| row.start_bci <= site.bci() && site.bci() < row.end_bci)
    {
        return Ok(None);
    }
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < row.start_bci || instruction.bci() >= row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty() && facts.end_of(block) <= row.end_bci && last_protected.is_some() {
            return Ok(None);
        }
        // A block that holds the range's own end leaves the range *through* the copy the block
        // continues into. A block that ends inside the range may not leave it anywhere else —
        // such an exit would skip the run the one `finally` folds.
        if facts.end_of(block) <= row.end_bci {
            for successor in &successors {
                if !protected_blocks.contains(successor) && successor.bci() != row.end_bci {
                    return Ok(None);
                }
            }
        }
    }
    // No other row covers a protected instruction or either copy, and every exception edge out of
    // the protected range is this row's own to this handler — the handler is entered from the body
    // and nowhere else.
    for bci in facts
        .bcis((row.start_bci, row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| other.ordinal != row.ordinal)
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    if edge.to() != &handler
                        || handler_ordinal != row.ordinal
                        || !protected_blocks.contains(block.id())
                    {
                        return Ok(None);
                    }
                }
                CanonicalEdgeKind::Call { .. } => return Ok(None),
                CanonicalEdgeKind::Normal | CanonicalEdgeKind::Return { .. } => {}
            }
        }
    }
    // The statement owns the block the range and the copies share, and the handler block — and
    // nothing else: the shape's own handler edge is one no instruction of the body takes, so
    // without the claim the uncovered scan quotes the copy the flat reading left. A further block
    // inside this BCI window is one the run reaches from outside the statement, and claiming it
    // would drop the statements it holds.
    let mut owned = facts.blocks_in((current.bci(), handler.bci()));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    if owned.len() != 2 || !owned.contains(current) {
        return Ok(None);
    }
    let end = facts.span_end(rethrow);
    let origins: Vec<u32> = facts.bcis((row.start_bci, end));
    let continuation_block = continuation.clone();
    if owned.contains(&continuation_block) {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::StraightIncrementFinally {
            row_ordinal: row.ordinal,
            normal_cleanup: (
                normal_cleanup[0],
                facts.span_end(*normal_cleanup.last().unwrap()),
            ),
            handler_cleanup: (
                handler_cleanup[0],
                facts.span_end(*handler_cleanup.last().unwrap()),
            ),
            completion: LockGuardCompletion::Continues {
                transfer: normal_last,
                continuation: Continuation::Block(continuation_block.clone()),
            },
        },
        lead: (current.bci(), row.start_bci),
        body: (row.start_bci, row.end_bci),
        owned,
        join: Some(continuation_block),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One cleanup copy of the straight-increment finally, read as the `Operation`s its instructions
/// state: every instruction of the copy is an `iinc` — none writes the slot the handler bound, and
/// the run holds at most four of them — so the two copies compare slot and amount together and
/// `wide iinc` equals the short form of the same statement.
fn straight_increment_copy(facts: &Facts<'_>, copy: &[u32], bound: u16) -> Option<Vec<Operation>> {
    if copy.is_empty() || copy.len() > 4 {
        return None;
    }
    copy.iter()
        .map(|bci| match facts.op(*bci) {
            Some(increment @ Operation::Increment { slot, .. }) if *slot != bound => {
                Some(increment.clone())
            }
            _ => None,
        })
        .collect()
}

/// One close copy of the resource guard, read as the two instructions that shape writes: a load of
/// the resource local and the `close` call on it.
///
/// The answer is the called target and the SSA value the load read — the value the protected body's
/// own reads and both copies must share, so the one `finally` closes the object the body read. The
/// call states a value-less descriptor and is an instance call: the copies a `finally` folds are
/// statements, not value producers, and a call that returned a value would leave it for a statement
/// the source never wrote.
fn resource_guard_copy(
    facts: &Facts<'_>,
    copy: &[u32],
) -> Option<(crate::facts::CallTarget, ValueId)> {
    let [load, call] = copy else {
        return None;
    };
    let Some(Operation::Load { slot }) = facts.op(*load) else {
        return None;
    };
    let Some(Operation::Invoke(target)) = facts.op(*call) else {
        return None;
    };
    if !matches!(target.kind(), InvokeKind::Virtual | InvokeKind::Interface)
        || target.name() != "close"
        || target.descriptor() != "()V"
    {
        return None;
    }
    let load_step = facts.step(*load)?;
    let call_step = facts.step(*call)?;
    let [(read_slot, receiver)] = load_step.instruction.reads() else {
        return None;
    };
    if read_slot != &Slot::Local(*slot) {
        return None;
    }
    // The call consumes exactly the value the load produced.
    let [(Slot::Stack(0), called)] = call_step.instruction.reads() else {
        return None;
    };
    if !load_step
        .instruction
        .writes()
        .iter()
        .any(|(written, value)| matches!(written, Slot::Stack(_)) && facts.same(*value, *called))
    {
        return None;
    }
    Some((target.clone(), facts.resolve(*receiver)))
}

/// The cheap half of the iterable-cleanup certificate. It reads the row set and the decoded
/// operations only, so a two-row shape this is not — a resource guard, a void close loop — keeps
/// the charges `prove_resource_guard_finally` already makes.
fn handler_loop_finally_cheap(facts: &Facts<'_>) -> bool {
    let [body, binding] = facts.handlers else {
        return false;
    };
    if body.catch_type_index.is_some()
        || binding.catch_type_index.is_some()
        || binding.ordinal != body.ordinal + 1
        || binding.handler_bci != body.handler_bci
        || binding.start_bci != binding.handler_bci
        || body.start_bci >= body.end_bci
        || body.end_bci > body.handler_bci
        || facts.next_bci(binding.start_bci) != Some(binding.end_bci)
        || !matches!(facts.op(binding.start_bci), Some(Operation::Store { .. }))
    {
        return false;
    }
    let protected = facts.bcis((body.start_bci, body.end_bci));
    let Some(&last) = protected.last() else {
        return false;
    };
    if !matches!(facts.op(last), Some(Operation::Invoke(_))) {
        return false;
    }
    if protected.iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(
                Operation::Comparison { .. }
                    | Operation::Transfer
                    | Operation::Return
                    | Operation::Throw
                    | Operation::Switch { .. }
            )
        )
    }) {
        return false;
    }
    facts
        .bcis((body.end_bci, body.handler_bci))
        .iter()
        .any(|bci| {
            matches!(
                facts.op(*bci),
                Some(Operation::Comparison { target, .. })
                    if body.end_bci < *target && *target < body.handler_bci
            )
        })
}

struct ReadInstr {
    op: Operation,
    local_reads: Vec<(u16, ValueId)>,
    local_writes: Vec<(u16, ValueId)>,
    stack_reads: Vec<ValueId>,
    stack_writes: Vec<ValueId>,
}

fn read_instr(facts: &mut Facts<'_>, bci: u32) -> Result<Option<ReadInstr>, StopReason> {
    facts.charge(bci)?;
    let (Some(step), Some(op)) = (facts.step(bci), facts.op(bci).cloned()) else {
        return Ok(None);
    };
    let local_reads = step
        .instruction
        .reads()
        .iter()
        .filter_map(|(slot, value)| match slot {
            Slot::Local(slot) => Some((*slot, *value)),
            Slot::Stack(_) => None,
        })
        .collect();
    let local_writes = step
        .instruction
        .writes()
        .iter()
        .filter_map(|(slot, value)| match slot {
            Slot::Local(slot) => Some((*slot, *value)),
            Slot::Stack(_) => None,
        })
        .collect();
    let stack_reads = stack_operands(step.instruction)
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    let stack_writes = step
        .instruction
        .writes()
        .iter()
        .filter_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
        .collect();
    Ok(Some(ReadInstr {
        op,
        local_reads,
        local_writes,
        stack_reads,
        stack_writes,
    }))
}

struct IterableCopy {
    list_value: ValueId,
    this_value: ValueId,
    iterator_target: crate::facts::CallTarget,
    has_next_target: crate::facts::CallTarget,
    next_target: crate::facts::CallTarget,
    item_target: crate::facts::CallTarget,
    compare: CompareOp,
    compare_targets_exit: bool,
    checkcast: Option<JvmBytes>,
    bcis: Vec<u32>,
    exit: CanonicalBlockId,
    header: CanonicalBlockId,
}

fn interface_call(
    op: &Operation,
    name: &str,
    descriptor: &str,
) -> Option<crate::facts::CallTarget> {
    match op {
        Operation::Invoke(target)
            if target.kind() == InvokeKind::Interface
                && target.is_interface_reference()
                && target.name() == name
                && target.descriptor() == descriptor =>
        {
            Some(target.clone())
        }
        _ => None,
    }
}

/// The value that enters the cleanup. A phi is only that value when every input is: the
/// handler's self-edge does not create a second `this` or list.
fn outside_value(facts: &Facts<'_>, value: ValueId, boundary: u32) -> Option<ValueId> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    let mut found = None;
    while let Some(value) = pending.pop() {
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        match facts.ssa.value(value).def() {
            Definition::Entry { .. } => {}
            Definition::Instruction { bci, .. } if *bci < boundary => {}
            Definition::Phi { block, slot } => {
                let phi = facts.ssa.phis().iter().find(|phi| {
                    phi.block() == block && phi.slot() == *slot && facts.same(phi.value(), value)
                })?;
                for input in phi.inputs() {
                    match input {
                        PhiInput::Itself => {}
                        PhiInput::Value(input) => pending.push(*input),
                    }
                }
                continue;
            }
            Definition::Instruction { .. } | Definition::Caught { .. } => return None,
        }
        if let Some(previous) = found {
            if !facts.same(previous, value) {
                return None;
            }
        } else {
            found = Some(value);
        }
    }
    found
}

pub(super) fn rethrow_keeps_binding(
    facts: &Facts<'_>,
    store: u32,
    load: u32,
    throw_bci: u32,
) -> bool {
    let (Some(stored), Some(reloaded), Some(thrown)) =
        (facts.step(store), facts.step(load), facts.step(throw_bci))
    else {
        return false;
    };
    let Some(Operation::Store { slot }) = facts.op(store) else {
        return false;
    };
    if facts.op(load) != Some(&Operation::Load { slot: *slot })
        || facts.op(throw_bci) != Some(&Operation::Throw)
        || !handler_binding(facts, store)
    {
        return false;
    }
    let Some(written) = stored
        .instruction
        .writes()
        .iter()
        .find_map(|(written, value)| (*written == Slot::Local(*slot)).then_some(*value))
    else {
        return false;
    };
    let Some(read) = reloaded
        .instruction
        .reads()
        .iter()
        .find_map(|(read, value)| (*read == Slot::Local(*slot)).then_some(*value))
    else {
        return false;
    };
    let Some(carrier) = outside_value(facts, read, load) else {
        return false;
    };
    if !facts.same(carrier, written) {
        return false;
    }
    let produced: Vec<ValueId> = reloaded
        .instruction
        .writes()
        .iter()
        .filter_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
        .collect();
    let thrown_values: Vec<ValueId> = stack_operands(thrown.instruction)
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    produced.len() == 1 && thrown_values.len() == 1 && facts.same(produced[0], thrown_values[0])
}

fn single_use_at(facts: &Facts<'_>, value: ValueId, bci: u32) -> bool {
    let uses = facts.ssa.value(facts.resolve(value)).uses();
    matches!(uses, [use_] if use_.bci() == Some(bci))
}

/// One iterator cleanup: a three-instruction prelude, a header that tests `hasNext`, and one
/// latch that reads `next` and makes the per-item call. Slots are this copy's own; the caller
/// matches the two copies by value and target.
fn parse_iterable_cleanup(
    facts: &mut Facts<'_>,
    start: u32,
    limit: u32,
    binding_store: Option<u32>,
) -> Result<Option<IterableCopy>, StopReason> {
    if start >= limit {
        return Ok(None);
    }
    let mut headers = Vec::new();
    for block in facts.blocks_in((start, limit)) {
        facts.charge(block.bci())?;
        let Some(node) = facts.view.index_of(&block) else {
            return Ok(None);
        };
        let Some(loop_of) = facts.view.loop_entered_at(node).cloned() else {
            continue;
        };
        if loop_of.header() == node {
            headers.push((block, node, loop_of));
        }
    }
    let [(header, header_node, loop_of)] = headers.as_slice() else {
        return Ok(None);
    };
    let header = header.clone();
    let header_node = *header_node;
    let loop_of = loop_of.clone();
    if loop_of.is_irreducible()
        || loop_of.latches().len() != 1
        || loop_of.blocks().len() != 2
        || !loop_of.blocks().contains(&header_node)
    {
        return Ok(None);
    }
    let latch_node = *loop_of.latches().iter().next().expect("one latch");
    if latch_node == header_node || !loop_of.blocks().contains(&latch_node) {
        return Ok(None);
    }
    let Some(latch) = facts.view.id_of(latch_node).cloned() else {
        return Ok(None);
    };
    let outside: Vec<usize> = facts
        .view
        .predecessors(header_node)
        .into_iter()
        .filter(|node| !loop_of.blocks().contains(node))
        .collect();
    let [prelude_node] = outside.as_slice() else {
        return Ok(None);
    };
    if facts.view.successors(*prelude_node) != [header_node] {
        return Ok(None);
    }
    for node in loop_of.blocks() {
        facts.charge(
            facts
                .view
                .id_of(*node)
                .map(CanonicalBlockId::bci)
                .unwrap_or(0),
        )?;
        if *node == header_node {
            continue;
        }
        if facts
            .view
            .predecessors(*node)
            .iter()
            .any(|predecessor| !loop_of.blocks().contains(predecessor))
        {
            return Ok(None);
        }
    }
    let mut exits = BTreeSet::new();
    for node in loop_of.blocks() {
        for successor in facts.view.successors(*node) {
            if !loop_of.blocks().contains(&successor) {
                exits.insert(successor);
            }
        }
    }
    let Some(exit_node) = exits.iter().copied().next() else {
        return Ok(None);
    };
    if exits.len() != 1 {
        return Ok(None);
    }
    let Some(exit) = facts.view.id_of(exit_node).cloned() else {
        return Ok(None);
    };
    if facts.view.successor_ids(&latch) != [header.clone()]
        || facts.view.successor_ids(&header).len() != 2
        || !facts
            .view
            .successor_ids(&header)
            .iter()
            .any(|successor| successor == &latch)
        || !facts
            .view
            .successor_ids(&header)
            .iter()
            .any(|successor| successor == &exit)
    {
        return Ok(None);
    }
    for node in loop_of.blocks() {
        let Some(block) = facts.view.id_of(*node) else {
            return Ok(None);
        };
        facts.charge(block.bci())?;
        for edge in facts.canonical.edges() {
            if edge.to() == block || edge.from() == block {
                facts.charge(block.bci())?;
                if matches!(edge.kind(), CanonicalEdgeKind::Exception { .. }) {
                    return Ok(None);
                }
            }
        }
    }
    let Some(prelude) = facts.view.id_of(*prelude_node).cloned() else {
        return Ok(None);
    };
    let block_bcis: Vec<u32> = facts
        .in_block(&prelude)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let prelude_bcis: Vec<u32> = block_bcis
        .iter()
        .copied()
        .filter(|bci| *bci >= start && *bci < header.bci())
        .collect();
    if let Some(store) = binding_store {
        // The same canonical block: the binding store is the prelude's first instruction, and
        // nothing else of the block stands before the iterator instructions.
        let store_heads_block = block_bcis.first() == Some(&store)
            && !block_bcis.iter().any(|bci| *bci != store && *bci < start);
        // The binding row can split that store into the prelude's only predecessor. The
        // predecessor holds the store and nothing else, and its only normal successor is the
        // prelude — a second entry or a second write is a different handler.
        if !store_heads_block && !binding_store_is_only_predecessor(facts, &prelude, store) {
            return Ok(None);
        }
    }
    let [list_load, iterator_call, iterator_store] = prelude_bcis.as_slice() else {
        return Ok(None);
    };
    let header_bcis: Vec<u32> = facts
        .in_block(&header)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let [test_load, has_next, branch] = header_bcis.as_slice() else {
        return Ok(None);
    };
    let latch_bcis: Vec<u32> = facts
        .in_block(&latch)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some(list_load) = read_instr(facts, *list_load)? else {
        return Ok(None);
    };
    let Some(iterator_call) = read_instr(facts, *iterator_call)? else {
        return Ok(None);
    };
    let Some(iterator_store) = read_instr(facts, *iterator_store)? else {
        return Ok(None);
    };
    let Some(test_load) = read_instr(facts, *test_load)? else {
        return Ok(None);
    };
    let Some(has_next) = read_instr(facts, *has_next)? else {
        return Ok(None);
    };
    let Some(branch) = read_instr(facts, *branch)? else {
        return Ok(None);
    };
    let Some(iterator_target) =
        interface_call(&iterator_call.op, "iterator", "()Ljava/util/Iterator;")
    else {
        return Ok(None);
    };
    let Some(has_next_target) = interface_call(&has_next.op, "hasNext", "()Z") else {
        return Ok(None);
    };
    let (Some((list_slot, list_loaded)), Some(list_stack)) = (
        list_load.local_reads.first().copied(),
        list_load.stack_writes.first().copied(),
    ) else {
        return Ok(None);
    };
    let (Some(iterator_stack), Some((iterator_slot, iterator_value))) = (
        iterator_call.stack_writes.first().copied(),
        iterator_store.local_writes.first().copied(),
    ) else {
        return Ok(None);
    };
    if list_load.local_reads.len() != 1
        || list_load.stack_writes.len() != 1
        || !list_load.stack_reads.is_empty()
        || iterator_call.stack_reads != [list_stack]
        || iterator_store.stack_reads != [iterator_stack]
        || iterator_store.local_writes.len() != 1
        || !matches!(list_load.op, Operation::Load { slot } if slot == list_slot)
        || !matches!(iterator_store.op, Operation::Store { slot } if slot == iterator_slot)
        || !single_use_at(facts, list_stack, prelude_bcis[1])
        || !single_use_at(facts, iterator_stack, prelude_bcis[2])
    {
        return Ok(None);
    }
    let Some(list_value) = outside_value(facts, list_loaded, start) else {
        return Ok(None);
    };
    // A loop that never rewrites the iterator has no header phi: both loads read the one
    // store before the loop. A phi is accepted only when it is that store plus the latch's
    // own unchanged value.
    let phi_value = facts.ssa.phis().iter().find_map(|phi| {
        let inputs = phi.inputs();
        (phi.block() == &header
            && phi.slot() == Slot::Local(iterator_slot)
            && inputs.len() == 2
            && inputs.contains(&PhiInput::Itself)
            && inputs.iter().any(|input| {
                matches!(input, PhiInput::Value(value) if facts.same(*value, iterator_value))
            })
            && inputs
                .iter()
                .all(|input| matches!(input, PhiInput::Itself | PhiInput::Value(_))))
        .then_some(phi.value())
    });
    let (Some((test_slot, test_value)), Some(test_stack)) = (
        test_load.local_reads.first().copied(),
        test_load.stack_writes.first().copied(),
    ) else {
        return Ok(None);
    };
    let Operation::Comparison {
        op: compare,
        target: compare_target,
    } = branch.op
    else {
        return Ok(None);
    };
    if test_slot != iterator_slot
        || !(facts.same(test_value, iterator_value)
            || phi_value.is_some_and(|value| facts.same(test_value, value)))
        || has_next.stack_reads != [test_stack]
        || branch.stack_reads.len() != 1
        || !single_use_at(facts, test_stack, header_bcis[1])
        || !single_use_at(
            facts,
            has_next.stack_writes.first().copied().unwrap_or(test_stack),
            header_bcis[2],
        )
        || has_next.stack_writes.len() != 1
    {
        return Ok(None);
    }
    let targets_exit = compare_target == exit.bci();
    let targets_latch = compare_target == latch.bci();
    if targets_exit == targets_latch {
        return Ok(None);
    }
    let mut latch_reads = Vec::new();
    for bci in &latch_bcis {
        let Some(read) = read_instr(facts, *bci)? else {
            return Ok(None);
        };
        latch_reads.push((*bci, read));
    }
    if latch_reads.len() < 5 {
        return Ok(None);
    }
    let (_, next_load) = &latch_reads[0];
    let (_, next_call) = &latch_reads[1];
    let mut cursor = 2;
    let checkcast = if matches!(latch_reads[cursor].1.op, Operation::CheckCast { .. }) {
        let Operation::CheckCast { ty } = &latch_reads[cursor].1.op else {
            return Ok(None);
        };
        let cast = Some(ty.clone());
        cursor += 1;
        cast
    } else {
        None
    };
    if cursor >= latch_reads.len() {
        return Ok(None);
    }
    let (element_store_bci, element_store) = &latch_reads[cursor];
    cursor += 1;
    let Some(next_target) = interface_call(&next_call.op, "next", "()Ljava/lang/Object;") else {
        return Ok(None);
    };
    let (Some((next_slot, next_local)), Some(next_stack)) = (
        next_load.local_reads.first().copied(),
        next_load.stack_writes.first().copied(),
    ) else {
        return Ok(None);
    };
    let Some(next_result) = next_call.stack_writes.first().copied() else {
        return Ok(None);
    };
    let (Some((element_slot, element_value)), Some(stored_stack)) = (
        element_store.local_writes.first().copied(),
        element_store.stack_reads.first().copied(),
    ) else {
        return Ok(None);
    };
    let iterator_uses = facts.ssa.value(facts.resolve(iterator_value)).uses();
    if next_slot != iterator_slot
        || !facts.same(next_local, test_value)
        || iterator_uses.iter().any(|use_| match use_.bci() {
            Some(bci) => bci != header_bcis[0] && bci != latch_bcis[0],
            None => use_.block() != &header,
        })
        || next_call.stack_reads != [next_stack]
    {
        return Ok(None);
    }
    if next_call.stack_writes.len() != 1
        || !matches!(element_store.op, Operation::Store { slot } if slot == element_slot)
        || element_store.local_writes.len() != 1
        || element_store.stack_reads.len() != 1
        || !single_use_at(facts, next_stack, latch_bcis[1])
    {
        return Ok(None);
    }
    let element_input = if let Some(cast) = checkcast.as_ref() {
        let (_, cast_read) = &latch_reads[2];
        let Operation::CheckCast { ty } = &cast_read.op else {
            return Ok(None);
        };
        if ty != cast || cast_read.stack_reads != [next_result] || cast_read.stack_writes.len() != 1
        {
            return Ok(None);
        }
        let Some(cast_stack) = cast_read.stack_writes.first().copied() else {
            return Ok(None);
        };
        if !single_use_at(facts, next_result, latch_reads[2].0)
            || !single_use_at(facts, cast_stack, *element_store_bci)
            || !facts.same(stored_stack, cast_stack)
        {
            return Ok(None);
        }
        cast_stack
    } else if !single_use_at(facts, next_result, *element_store_bci)
        || !facts.same(stored_stack, next_result)
    {
        return Ok(None);
    } else {
        next_result
    };
    let _ = element_input;
    let tail = &latch_reads[cursor..];
    let Some(((_, transfer), call_and_loads)) = tail.split_last() else {
        return Ok(None);
    };
    let Some(((_, item_call), loads)) = call_and_loads.split_last() else {
        return Ok(None);
    };
    if !matches!(transfer.op, Operation::Transfer)
        || loads.is_empty()
        || !loads
            .iter()
            .all(|(_, load)| matches!(load.op, Operation::Load { .. }))
        || loads.len() != item_call.stack_reads.len()
    {
        return Ok(None);
    }
    let Operation::Invoke(item_target) = &item_call.op else {
        return Ok(None);
    };
    let item_target = item_target.clone();
    let (Some((this_slot, this_loaded)), Some(this_stack)) = (
        loads[0].1.local_reads.first().copied(),
        loads[0].1.stack_writes.first().copied(),
    ) else {
        return Ok(None);
    };
    let Some(this_value) = outside_value(facts, this_loaded, start) else {
        return Ok(None);
    };
    if loads[0].1.local_reads.len() != 1
        || !facts.same(this_stack, item_call.stack_reads[0])
        || !matches!(loads[0].1.op, Operation::Load { slot } if slot == this_slot)
    {
        return Ok(None);
    }
    for (load, operand) in loads
        .iter()
        .skip(1)
        .zip(item_call.stack_reads.iter().skip(1))
    {
        let (Some((slot, value)), Some(stack)) = (
            load.1.local_reads.first().copied(),
            load.1.stack_writes.first().copied(),
        ) else {
            return Ok(None);
        };
        if slot != element_slot
            || !facts.same(value, element_value)
            || !facts.same(stack, *operand)
            || load.1.local_reads.len() != 1
        {
            return Ok(None);
        }
    }
    let element_uses = facts.ssa.value(facts.resolve(element_value)).uses();
    if element_uses.len() != loads.len() - 1
        || element_uses.iter().any(|use_| {
            !loads
                .iter()
                .skip(1)
                .any(|(bci, _)| use_.bci() == Some(*bci))
        })
    {
        return Ok(None);
    }
    let mut bcis = prelude_bcis.clone();
    bcis.extend(header_bcis.iter().copied());
    bcis.extend(latch_bcis.iter().copied());
    for bci in &bcis {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    let _ = (list_slot, this_slot);
    Ok(Some(IterableCopy {
        list_value,
        this_value,
        iterator_target,
        has_next_target,
        next_target,
        item_target,
        compare,
        compare_targets_exit: targets_exit,
        checkcast,
        bcis,
        exit,
        header,
    }))
}

fn copies_equivalent(facts: &Facts<'_>, left: &IterableCopy, right: &IterableCopy) -> bool {
    facts.same(left.list_value, right.list_value)
        && facts.same(left.this_value, right.this_value)
        && left.iterator_target == right.iterator_target
        && left.has_next_target == right.has_next_target
        && left.next_target == right.next_target
        && left.item_target == right.item_target
        && left.compare == right.compare
        && left.compare_targets_exit == right.compare_targets_exit
        && left.checkcast == right.checkcast
        && left.bcis.len() == right.bcis.len()
        && left.header != right.header
        && left.exit != right.exit
}

fn void_return_after(
    facts: &mut Facts<'_>,
    exit: &CanonicalBlockId,
) -> Result<Option<(CanonicalBlockId, u32)>, StopReason> {
    let exit_bcis: Vec<u32> = facts
        .in_block(exit)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    // The goto's target can be fused into this block: `goto; return` and no successor.
    if let [transfer, return_bci] = exit_bcis.as_slice() {
        let (Some(transfer), Some(returned)) = (
            read_instr(facts, *transfer)?,
            read_instr(facts, *return_bci)?,
        ) else {
            return Ok(None);
        };
        if matches!(transfer.op, Operation::Transfer)
            && matches!(returned.op, Operation::Return)
            && returned.stack_reads.is_empty()
            && facts.view.successor_ids(exit).is_empty()
        {
            return Ok(Some((exit.clone(), *return_bci)));
        }
        return Ok(None);
    }
    let [transfer] = exit_bcis.as_slice() else {
        return Ok(None);
    };
    let Some(transfer) = read_instr(facts, *transfer)? else {
        return Ok(None);
    };
    let successors = facts.view.successor_ids(exit);
    let [return_block] = successors.as_slice() else {
        return Ok(None);
    };
    if !matches!(transfer.op, Operation::Transfer) || return_block == exit {
        return Ok(None);
    }
    let Some(exit_node) = facts.view.index_of(exit) else {
        return Ok(None);
    };
    let Some(return_node) = facts.view.index_of(return_block) else {
        return Ok(None);
    };
    if facts.view.predecessors(return_node) != [exit_node] {
        return Ok(None);
    }
    let return_bcis: Vec<u32> = facts
        .in_block(return_block)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let [return_bci] = return_bcis.as_slice() else {
        return Ok(None);
    };
    let Some(returned) = read_instr(facts, *return_bci)? else {
        return Ok(None);
    };
    if !matches!(returned.op, Operation::Return)
        || !returned.stack_reads.is_empty()
        || !facts.view.successor_ids(return_block).is_empty()
    {
        return Ok(None);
    }
    Ok(Some((return_block.clone(), *return_bci)))
}

/// Two equivalent iterable cleanups around one throwing call. The normal copy completes the
/// method; the handler copy rethrows the throwable it bound. Nothing is published unless both
/// loops, the rows and the value identity all hold.
pub(super) fn prove_handler_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    if !handler_loop_finally_cheap(facts) {
        return Ok(None);
    }
    let [body_row, binding_row] = facts.handlers else {
        return Ok(None);
    };
    let body_row = body_row.clone();
    let binding_row = binding_row.clone();
    let Some(handler) = facts.row_handler(&body_row) else {
        return Ok(None);
    };
    facts.charge(handler.bci())?;
    if handler.bci() != body_row.handler_bci
        || facts.row_handler(&binding_row).as_ref() != Some(&handler)
        || facts.next_bci(handler.bci()) != Some(binding_row.end_bci)
    {
        return Ok(None);
    }
    let body_start = body_row.start_bci;
    let body_end = body_row.end_bci;
    if body_start < current.bci() {
        return Ok(None);
    }
    let lead = facts.bcis((current.bci(), body_start));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    let body = facts.bcis((body_start, body_end));
    let mut body_invokes = 0usize;
    for bci in &body {
        facts.charge(*bci)?;
        let covering: Vec<u32> = facts.covering(*bci).iter().map(|row| row.ordinal).collect();
        if covering != [body_row.ordinal] {
            return Ok(None);
        }
        if matches!(facts.op(*bci), Some(Operation::Invoke(_))) {
            body_invokes += 1;
        }
    }
    if body_invokes != 1
        || !matches!(
            facts.op(*body.last().unwrap_or(&body_start)),
            Some(Operation::Invoke(_))
        )
    {
        return Ok(None);
    }
    let Some(store_read) = read_instr(facts, handler.bci())? else {
        return Ok(None);
    };
    if !matches!(store_read.op, Operation::Store { .. }) || !handler_binding(facts, handler.bci()) {
        return Ok(None);
    }
    facts.charge(handler.bci())?;
    if facts
        .covering(handler.bci())
        .iter()
        .map(|row| row.ordinal)
        .collect::<Vec<_>>()
        != [binding_row.ordinal]
    {
        return Ok(None);
    }
    let Some(normal) = parse_iterable_cleanup(facts, body_end, handler.bci(), None)? else {
        return Ok(None);
    };
    let Some(handler_copy) = parse_iterable_cleanup(
        facts,
        binding_row.end_bci,
        facts.span_end(*facts.order.last().unwrap_or(&binding_row.end_bci)),
        Some(handler.bci()),
    )?
    else {
        return Ok(None);
    };
    if !copies_equivalent(facts, &normal, &handler_copy) {
        return Ok(None);
    }
    // Same block: the row ends on the first iterator instruction. Split block: the row ends on
    // the `goto`, and the iterator instructions are the next block.
    let copy_starts = handler_copy.bcis.first().copied();
    let starts_at_row_end = copy_starts == Some(binding_row.end_bci);
    let starts_after_transfer = facts.op(binding_row.end_bci) == Some(&Operation::Transfer)
        && copy_starts == facts.next_bci(binding_row.end_bci);
    if !starts_at_row_end && !starts_after_transfer {
        return Ok(None);
    }
    let Some(prelude) = facts.block_of(handler_copy.bcis[0]).cloned() else {
        return Ok(None);
    };
    // The binding row can split the handler: the store, with at most the `goto` that names
    // the iterator prelude, is its own block, and that prelude is entered from nowhere else.
    let prelude_follows_store = binding_store_is_only_predecessor(facts, &prelude, handler.bci());
    if prelude != handler && !prelude_follows_store {
        return Ok(None);
    }
    let Some((return_block, return_bci)) = void_return_after(facts, &normal.exit)? else {
        return Ok(None);
    };
    let exit_bcis: Vec<u32> = facts
        .in_block(&handler_copy.exit)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let [reload, rethrow] = exit_bcis.as_slice() else {
        return Ok(None);
    };
    for bci in [*reload, *rethrow] {
        facts.charge(bci)?;
        if !facts.covering(bci).is_empty() {
            return Ok(None);
        }
    }
    let rethrown = caught_value_rethrown(facts, handler.bci(), *reload, *rethrow)
        || rethrow_keeps_binding(facts, handler.bci(), *reload, *rethrow);
    if !rethrown || !facts.view.successor_ids(&handler_copy.exit).is_empty() {
        return Ok(None);
    }
    let body_blocks = facts.blocks_in((body_start, body_end));
    for edge in facts.canonical.edges().iter() {
        facts.charge(edge.from().bci())?;
        match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                let body_edge = handler_ordinal == body_row.ordinal
                    && edge.to() == &handler
                    && body_blocks.contains(edge.from());
                let binding_edge = handler_ordinal == binding_row.ordinal
                    && edge.to() == &handler
                    && edge.from() == &handler;
                if !body_edge && !binding_edge {
                    return Ok(None);
                }
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => return Ok(None),
            CanonicalEdgeKind::Normal => {}
        }
    }
    let mut accounted = BTreeSet::from_iter(lead.iter().copied());
    accounted.extend(body.iter().copied());
    accounted.extend(normal.bcis.iter().copied());
    accounted.extend(facts.in_block(&normal.exit).iter().map(SsaInstruction::bci));
    accounted.insert(return_bci);
    accounted.extend(facts.in_block(&handler).iter().map(SsaInstruction::bci));
    accounted.extend(handler_copy.bcis.iter().copied());
    accounted.extend(exit_bcis.iter().copied());
    let order = facts.order.clone();
    for bci in &order {
        facts.charge(*bci)?;
    }
    if accounted != BTreeSet::from_iter(order.iter().copied()) {
        return Ok(None);
    }
    let mut owned = facts.blocks_in((current.bci(), facts.span_end(*rethrow)));
    owned.sort_by_key(CanonicalBlockId::bci);
    owned.dedup();
    let fused_return = return_block == normal.exit;
    if !owned.contains(&handler) || (!fused_return && owned.contains(&return_block)) {
        return Ok(None);
    }
    // A stack producer of any instruction in the protected range that stands before the range
    // is rendered inside the `try`: the call's own operands, an `idiv` consumed by an in-range
    // `istore` or `ineg`, or a `getfield` discarded by an in-range `pop`. The original throw
    // would not enter the handler. An entry value (`this`, a parameter) is not an instruction
    // the statement moves. A local load has no stack operand, so it may still read a value
    // already stored outside the range.
    if !call_stack_defined_in_body(facts, &body, body_start)? {
        return Ok(None);
    }
    // A no-argument `invokestatic` has no stack operand, so the closure above never sees the
    // value `discarded_evaluations` still writes as its qualifier: the `pop` immediately before
    // the call, and the instruction immediately before that `pop`, in the same canonical block.
    // Either of those two standing before the range is code the `try` would run that the handler
    // does not cover. An ordinary `checkcast` the builder skips is refused here as well.
    if static_qualifier_before_body(facts, &body, body_start)? {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::HandlerLoopFinally {
            rows: [body_row.ordinal, binding_row.ordinal],
            normal_cleanup: (body_end, normal.exit.bci()),
            handler_cleanup: (binding_row.end_bci, handler_copy.exit.bci()),
            rethrow: *rethrow,
        },
        lead: (current.bci(), body_start),
        body: (body_start, body_end),
        owned,
        join: (!fused_return).then_some(return_block),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        // Every instruction the proof accounted, including a leading `goto` fused into the
        // body block. The builder writes no statement for that transfer, so the plan's facts
        // are the source-map anchor it would otherwise lose.
        facts: accounted.into_iter().collect(),
    }))
}

/// The qualifier `discarded_evaluations` attaches to a static call: the instruction immediately
/// before the call, in the same canonical block, is a `pop`, and the instruction immediately
/// before that `pop` produces the one stack value the `pop` reads. Returns whether that `pop` or
/// its producer stands before `body_start`.
fn static_qualifier_before_body(
    facts: &mut Facts<'_>,
    body: &[u32],
    body_start: u32,
) -> Result<bool, StopReason> {
    for &call in body {
        facts.charge(call)?;
        let Some(Operation::Invoke(target)) = facts.op(call) else {
            continue;
        };
        if target.kind() != InvokeKind::Static {
            continue;
        }
        let Some((pop_bci, producer_bci, discarded)) = (|| {
            let block = facts.block_of(call)?;
            let instructions = facts.in_block(block);
            let index = instructions
                .iter()
                .position(|instruction| instruction.bci() == call)?;
            let pop = instructions.get(index.checked_sub(1)?)?;
            if pop.opcode() != 0x57 {
                return None;
            }
            let operands = stack_operands(pop);
            let [(_, discarded)] = operands.as_slice() else {
                return None;
            };
            let producer = instructions.get(index.checked_sub(2)?)?;
            Some((pop.bci(), producer.bci(), *discarded))
        })() else {
            continue;
        };
        facts.charge(pop_bci)?;
        facts.charge(producer_bci)?;
        let produced_here = matches!(
            facts.ssa.value(discarded).def(),
            Definition::Instruction { bci, .. } if *bci == producer_bci
        );
        if produced_here && (pop_bci < body_start || producer_bci < body_start) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Stack operands of every instruction in the protected range, and every stack producer they
/// inline, are defined in that range or are the method's entry values. An instruction before
/// `body_start` would be copied into the `try` — an `idiv` feeding an in-range `istore` or
/// `ineg`, or a `getfield` discarded by an in-range `pop` — and a caught value is not an entry
/// the statement may move.
fn call_stack_defined_in_body(
    facts: &mut Facts<'_>,
    body: &[u32],
    body_start: u32,
) -> Result<bool, StopReason> {
    let mut pending = Vec::new();
    for &bci in body {
        facts.charge(bci)?;
        let Some(step) = facts.step(bci) else {
            return Ok(false);
        };
        pending.extend(
            stack_operands(step.instruction)
                .into_iter()
                .map(|(_, value)| (bci, value)),
        );
    }
    let mut seen = BTreeSet::new();
    while let Some((at, value)) = pending.pop() {
        facts.charge(at)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        let definition = facts.ssa.value(value).def().clone();
        match definition {
            Definition::Entry { .. } => {}
            Definition::Instruction { bci, .. } if bci < body_start => return Ok(false),
            Definition::Instruction { bci, .. } => {
                facts.charge(bci)?;
                let Some(producer) = facts.step(bci) else {
                    return Ok(false);
                };
                pending.extend(
                    stack_operands(producer.instruction)
                        .into_iter()
                        .map(|(_, operand)| (bci, operand)),
                );
            }
            Definition::Phi { block, slot } => {
                let at = block.bci();
                facts.charge(at)?;
                let Some(phi) = facts.ssa.phis().iter().find(|phi| {
                    phi.block() == &block && phi.slot() == slot && facts.same(phi.value(), value)
                }) else {
                    return Ok(false);
                };
                let inputs: Vec<ValueId> = phi
                    .inputs()
                    .iter()
                    .filter_map(|input| match input {
                        PhiInput::Value(input) => Some(*input),
                        PhiInput::Itself => None,
                    })
                    .collect();
                pending.extend(inputs.into_iter().map(|input| (at, input)));
            }
            Definition::Caught { .. } => return Ok(false),
        }
    }
    Ok(true)
}

/// The binding `astore` is the prelude's only normal predecessor. That block is the store, or
/// the store plus the one `goto` that names the prelude — the transfer an exception-table end
/// leaves behind when it splits the handler. A second predecessor is a second entry; any other
/// instruction is a second write.
fn binding_store_is_only_predecessor(
    facts: &Facts<'_>,
    prelude: &CanonicalBlockId,
    store: u32,
) -> bool {
    let Some(prelude_node) = facts.view.index_of(prelude) else {
        return false;
    };
    let predecessors = facts.view.predecessors(prelude_node);
    let [predecessor] = predecessors.as_slice() else {
        return false;
    };
    let Some(block) = facts.view.id_of(*predecessor) else {
        return false;
    };
    if facts.view.successor_ids(block) != [prelude.clone()] {
        return false;
    }
    let instructions: Vec<u32> = facts
        .in_block(block)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    match instructions.as_slice() {
        [only] => *only == store,
        [stored, transfer] => *stored == store && facts.op(*transfer) == Some(&Operation::Transfer),
        _ => false,
    }
}

/// The row-set resource guard: `try { … } finally { r.close(); }` over one resource **local**.
///
/// This is a shape of its own beside the lock guard, not a relaxation of it. What it proves,
/// instruction by instruction, is:
///
/// * the row set is one catch-all body row plus, at most, one more catch-all row over the handler's
///   own binding store alone; every row reaches the same handler, whose only successor is none;
/// * the protected range begins at or after the walk's own block — the instructions before it are
///   the statement's lead and no row covers them — and the body row ends exactly where the normal
///   close copy begins;
/// * the handler is exactly `astore p; <load r>; invoke close; aload p; athrow`: the rethrow of the
///   value it bound, with the close between the binding and the reload;
/// * both close copies are the same two-instruction grammar — a load of one local slot and a
///   value-less `close` instance call consuming it — and both loads read the same SSA value, which
///   is the value the method's **one** store to that slot wrote, that store standing before the
///   protected range;
/// * every load of that slot in the method reads that same value, the protected body's own loop
///   reads included: the body read the object and both copies close that object;
/// * the copies lie outside every row of the set (a close that could re-enter the handler would run
///   twice), no instruction of the range returns (a return inside the range would skip the close),
///   and every normal exit of the range reaches the normal copy;
/// * every exception edge out of the protected range is the body row's own, and the only other edge
///   into the handler is the binding row's own over the binding store — so the copies cover exactly
///   the exits the one `finally` covers;
/// * the protected body holds a loop (a normal back edge inside the range) and an invocation the
///   loop can throw from, and the completion is the saved-value form javac writes for a method that
///   returns the body's own value — the value's store stands in the body, the close runs, and the
///   return reads the slot back. The other normal-path forms (`readAll`'s transfer past the close
///   into the statement's continuation, and the value-less completion the fixed CF-16 certificate
///   proves) are **not** this certificate's: a run that completes by transferring keeps its
///   refusal, which is what keeps the fixed certificates' own shapes where they are.
///
/// The protected body itself is not this proof's: the walk recovers it as a region of its own, loops
/// included, and the statement is presented only when that walk covered the exact blocks the body's
/// instructions occupy.
pub(super) fn prove_resource_guard_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // The cheap half, read before anything is charged: one catch-all body row, the resource
    // lowering's binding row beside it, and both reaching one handler.
    let rows = facts.handlers;
    let Some((body_row, binding_rows)) = rows.split_first() else {
        return Ok(None);
    };
    if rows.len() > 2
        || body_row.catch_type_index.is_some()
        || body_row.start_bci < current.bci()
        || body_row.start_bci >= body_row.end_bci
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(body_row) else {
        return Ok(None);
    };
    if handler.bci() != body_row.handler_bci
        || !facts.view.successor_ids(&handler).is_empty()
        || !rows.iter().all(|row| {
            row.catch_type_index.is_none()
                && row.handler_bci == body_row.handler_bci
                && facts.row_handler(row).as_ref() == Some(&handler)
        })
    {
        return Ok(None);
    }
    // A second row protects the handler's own binding store and nothing else: the store's own
    // half-open range, so the row cannot cover a copy.
    for row in binding_rows {
        if (row.start_bci, row.end_bci) != (handler.bci(), facts.span_end(handler.bci())) {
            return Ok(None);
        }
    }
    // The statement's lead: the instructions of this block before the protected range begin. No row
    // covers one of them, and none returns — the range follows the object's construction.
    let lead: Vec<u32> = facts.bcis((current.bci(), body_row.start_bci));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty() {
            return Ok(None);
        }
    }
    if lead.iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return) | Some(Operation::Throw)
        )
    }) {
        return Ok(None);
    }
    // The handler's own instructions: bind, copy, reload, rethrow.
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: primary }), Some(Operation::Load { slot: reloaded })) =
        (facts.op(primary_store), facts.op(primary_load))
    else {
        return Ok(None);
    };
    if handler_cleanup.is_empty()
        || primary != reloaded
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let throw_input = stack_operands(throw.instruction);
    if throw_input.len() != 1
        || !store.instruction.writes().iter().any(|(slot, written)| {
            *slot == Slot::Local(*primary)
                && load
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_)) && facts.same(*written, throw_input[0].1)
        })
    {
        return Ok(None);
    }
    let Some(handler_copy) = resource_guard_copy(facts, handler_cleanup) else {
        return Ok(None);
    };
    // The normal path: the close copy, then this shape's completion.
    let before_handler = facts.bcis((body_row.start_bci, handler.bci()));
    let Some((&normal_last, normal_middle)) = before_handler.split_last() else {
        return Ok(None);
    };
    let (normal_cleanup, completion) = match facts.op(normal_last) {
        Some(&Operation::Return) => {
            let Some((&return_load, before_return_load)) = normal_middle.split_last() else {
                return Ok(None);
            };
            let Some(Operation::Load { slot: returned }) = facts.op(return_load) else {
                return Ok(None);
            };
            let Some(cleanup_start) = before_return_load.len().checked_sub(handler_cleanup.len())
            else {
                return Ok(None);
            };
            let normal_cleanup = &before_return_load[cleanup_start..];
            let Some(&save) = cleanup_start
                .checked_sub(1)
                .and_then(|index| before_return_load.get(index))
            else {
                return Ok(None);
            };
            let (Some(Operation::Store { slot: saved }), Some(save_step), Some(load_step)) =
                (facts.op(save), facts.step(save), facts.step(return_load))
            else {
                return Ok(None);
            };
            // The one link the saved return makes: the load the return reads is the store's value.
            if saved != returned
                || !save_step
                    .instruction
                    .writes()
                    .iter()
                    .any(|(slot, written)| {
                        *slot == Slot::Local(*saved)
                            && load_step
                                .instruction
                                .reads()
                                .iter()
                                .any(|(_, read)| facts.same(*written, *read))
                    })
            {
                return Ok(None);
            }
            (
                normal_cleanup,
                LockGuardCompletion::SavedReturn {
                    save,
                    returns: normal_last,
                },
            )
        }
        Some(&Operation::Transfer) => {
            let Some(cleanup_start) = normal_middle.len().checked_sub(handler_cleanup.len()) else {
                return Ok(None);
            };
            let normal_cleanup = &normal_middle[cleanup_start..];
            // The transfer's one successor is the statement's own continuation: the block the run
            // continues at after the `finally`, reached from nowhere else. The body's completion is
            // carried past the close into it (`recover-loop-test-copy-store`): the source's
            // `try { … } finally { r.close(); }` whose body does not return, so what follows the
            // statement — the value the method answers is built there — is a statement of the run
            // and not of the guard.
            let Some(normal_block) = facts.block_of(normal_last) else {
                return Ok(None);
            };
            let continuation = match facts.view.successor_ids(normal_block).as_slice() {
                [continuation] => {
                    let (Some(continuation_node), Some(normal_node)) = (
                        facts.view.index_of(continuation),
                        facts.view.index_of(normal_block),
                    ) else {
                        return Ok(None);
                    };
                    if facts.view.predecessors(continuation_node) != [normal_node] {
                        return Ok(None);
                    }
                    Continuation::Block(continuation.clone())
                }
                // The goto's target was fused into the transfer's own block — a single-predecessor
                // chain — so the continuation is that block's tail after the transfer and the run
                // ends where the block does. Only a tail the Java writer can state as the
                // statements it is may be read this way: every instruction but the last is a
                // straight one (the transfer's own target is the tail's first instruction, so
                // nothing else enters it), and the last completes the run.
                [] => {
                    let instructions = facts.in_block(normal_block);
                    let Some(position) = instructions
                        .iter()
                        .position(|instruction| instruction.bci() == normal_last)
                    else {
                        return Ok(None);
                    };
                    let tail = &instructions[position + 1..];
                    let Some((last, straight)) = tail.split_last() else {
                        return Ok(None);
                    };
                    let Some(first) = straight.first() else {
                        return Ok(None);
                    };
                    if straight.iter().any(|instruction| {
                        !matches!(
                            facts.op(instruction.bci()),
                            Some(
                                Operation::Push(_)
                                    | Operation::Load { .. }
                                    | Operation::Store { .. }
                                    | Operation::Arithmetic { .. }
                                    | Operation::Negate
                                    | Operation::PrimitiveConversion { .. }
                                    | Operation::Invoke(_)
                                    | Operation::Field { .. }
                                    | Operation::Transfer
                            )
                        )
                    }) || !matches!(
                        facts.op(last.bci()),
                        Some(Operation::Return | Operation::Throw)
                    ) {
                        return Ok(None);
                    }
                    let span = (first.bci(), facts.span_end(last.bci()));
                    Continuation::Tail { span }
                }
                _ => return Ok(None),
            };
            (
                normal_cleanup,
                LockGuardCompletion::Continues {
                    transfer: normal_last,
                    continuation,
                },
            )
        }
        _ => return Ok(None),
    };
    if normal_cleanup.is_empty() {
        return Ok(None);
    }
    let Some(normal_copy) = resource_guard_copy(facts, normal_cleanup) else {
        return Ok(None);
    };
    // The two copies close the same target on the same value.
    if normal_copy != handler_copy {
        return Ok(None);
    }
    let slot = match facts.op(handler_cleanup[0]) {
        Some(Operation::Load { slot }) => *slot,
        _ => return Ok(None),
    };
    // The local's whole definition: one store, before the protected range, and that store's value is
    // the value every load of the slot reads — the loop's own reads and both copies'.
    let mut definition = None;
    let mut body_reads = 0;
    let mut calls = 0;
    for bci in facts.order.clone() {
        facts.charge(bci)?;
        match facts.op(bci) {
            Some(Operation::Store { slot: stored }) if *stored == slot => {
                if definition.is_some() || bci >= body_row.start_bci {
                    return Ok(None);
                }
                let Some(value) = facts.step(bci).and_then(|step| {
                    step.instruction
                        .writes()
                        .iter()
                        .find(|(written, _)| *written == Slot::Local(slot))
                        .map(|(_, value)| *value)
                }) else {
                    return Ok(None);
                };
                definition = Some(value);
                continue;
            }
            Some(Operation::Load { slot: loaded }) if *loaded == slot => {
                let Some(step) = facts.step(bci) else {
                    return Ok(None);
                };
                let Some(written) = definition else {
                    return Ok(None);
                };
                if !step
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*read, written))
                {
                    return Ok(None);
                }
                if body_row.start_bci <= bci && bci < body_row.end_bci {
                    body_reads += 1;
                }
            }
            Some(Operation::Invoke(_)) if body_row.start_bci <= bci && bci < body_row.end_bci => {
                calls += 1;
            }
            _ => {}
        }
    }
    let Some(definition) = definition else {
        return Ok(None);
    };
    // The resource is a value the method's own construction wrote, never a merged or caught one:
    // the lead's store is a statement, and the value it wrote is a definition of this body.
    if !matches!(
        facts.ssa.value(facts.resolve(definition)).def(),
        Definition::Instruction { .. }
    ) {
        return Ok(None);
    }
    // The handle crosses the body's loop and the close: the body read the slot at least once and
    // holds a loop and a throwing call, so the `finally` is what makes the read's failure safe.
    if body_reads == 0 || calls == 0 {
        return Ok(None);
    }
    // The range the normal copy follows, and the copies' own coverage.
    if body_row.end_bci != normal_cleanup[0] {
        return Ok(None);
    }
    if normal_cleanup
        .iter()
        .chain(handler_cleanup.iter())
        .any(|bci| body_row.start_bci <= *bci && *bci < body_row.end_bci)
    {
        return Ok(None);
    }
    let normal_block = facts.block_of(normal_cleanup[0]);
    if normal_block.is_none()
        || normal_cleanup
            .iter()
            .chain([&normal_last])
            .any(|bci| facts.block_of(*bci) != normal_block)
    {
        return Ok(None);
    }
    let mut protected_blocks = facts.blocks_in((body_row.start_bci, body_row.end_bci));
    protected_blocks.sort_by_key(CanonicalBlockId::bci);
    let mut looped = false;
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < body_row.start_bci || instruction.bci() >= body_row.end_bci {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty()
            && facts.end_of(block) <= body_row.end_bci
            && last_protected.is_some_and(|last| facts.op(last) != Some(&Operation::Throw))
        {
            return Ok(None);
        }
        // A block that holds the range's own end leaves the range *through* the close copy the
        // block continues into: its successors are the completion's, and the checks below read
        // them. A block that ends inside the range may not leave it anywhere else — such an exit
        // would skip the close the one `finally` runs.
        if facts.end_of(block) <= body_row.end_bci {
            for successor in successors {
                if !protected_blocks.contains(&successor)
                    && successor.bci() != body_row.end_bci
                    && successor.bci() != normal_cleanup[0]
                {
                    return Ok(None);
                }
                // A normal back edge inside the range is the loop this shape is: the read the close
                // protects happens more than once.
                if protected_blocks.contains(&successor) && successor.bci() <= block.bci() {
                    looped = true;
                }
            }
        }
    }
    if !looped {
        return Ok(None);
    }
    // No row outside the set covers a protected instruction, either copy, or the handler's own
    // instructions; the binding row covers the binding store alone.
    for bci in facts
        .bcis((body_row.start_bci, body_row.end_bci))
        .into_iter()
        .chain(normal_cleanup.iter().copied())
        .chain(handler_cleanup.iter().copied())
        .chain([primary_store, primary_load, rethrow])
    {
        facts.charge(bci)?;
        if facts
            .covering(bci)
            .iter()
            .any(|other| !rows.iter().any(|row| row.ordinal == other.ordinal))
        {
            return Ok(None);
        }
    }
    if facts
        .covering(handler.bci())
        .iter()
        .map(|row| row.ordinal)
        .collect::<Vec<_>>()
        != binding_rows
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
    {
        return Ok(None);
    }
    // Every exception edge out of the protected range is the body row's own to this handler, and
    // the handler's own edge — the binding row's — enters it from itself.
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    let body_edge = handler_ordinal == body_row.ordinal
                        && edge.to() == &handler
                        && protected_blocks.contains(block.id());
                    let binding_edge = binding_rows.iter().any(|row| {
                        row.ordinal == handler_ordinal
                            && edge.to() == &handler
                            && block.id() == &handler
                    });
                    if !body_edge && !binding_edge {
                        return Ok(None);
                    }
                }
                CanonicalEdgeKind::Call { .. } => return Ok(None),
                CanonicalEdgeKind::Normal | CanonicalEdgeKind::Return { .. } => {}
            }
        }
    }
    let mut owned = facts.blocks_in((current.bci(), handler.bci()));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let end = facts.span_end(rethrow);
    let origins: Vec<u32> = facts.bcis((body_row.start_bci, end));
    // The run continues nowhere of its own where the body writes its own return; the continuation
    // completion joins the block its transfer names, which is the statement's own lexical successor
    // and no block the statement owns.
    let join = match completion {
        LockGuardCompletion::SavedReturn { .. } => None,
        LockGuardCompletion::Continues {
            ref continuation, ..
        } => match continuation {
            Continuation::Block(block) => Some(block.clone()),
            Continuation::Tail { .. } => None,
        },
        LockGuardCompletion::Void { returns, .. } => facts.block_at(returns),
    };
    if let Some(join) = join.as_ref()
        && owned.contains(join)
    {
        return Ok(None);
    }
    Ok(Some(Plan {
        shape: Shape::ResourceGuardFinally {
            rows: rows.iter().map(|row| row.ordinal).collect(),
            slot,
            normal_cleanup: (
                normal_cleanup[0],
                facts.span_end(*normal_cleanup.last().unwrap()),
            ),
            handler_cleanup: (
                handler_cleanup[0],
                facts.span_end(*handler_cleanup.last().unwrap()),
            ),
            completion,
        },
        lead: (current.bci(), body_row.start_bci),
        body: (body_row.start_bci, body_row.end_bci),
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One guarded-call copy: test load, `ifnull` to the copy's own exit, receiver load, and the one
/// call. Both loads read the same value of one slot, the load's output is each consumer's only
/// operand, and the call takes no operand beside its receiver — its owner, name and descriptor
/// stay whatever the pool states, matched against the other copy by the caller.
fn nullable_close_copy(
    facts: &Facts<'_>,
    copy: &[u32; 4],
    exit: u32,
    slot: u16,
) -> Option<(ValueId, Operation)> {
    let [test_load, branch, receiver_load, close] = *copy;
    if facts.op(test_load) != Some(&Operation::Load { slot })
        || facts.op(branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: exit,
            })
        || facts.op(receiver_load) != Some(&Operation::Load { slot })
        || !matches!(facts.op(close), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Virtual && target.descriptor() == "()V")
    {
        return None;
    }
    let steps = copy
        .map(|bci| facts.step(bci))
        .into_iter()
        .collect::<Option<Vec<_>>>()?;
    let local_value = match steps[0].instruction.reads() {
        [(Slot::Local(read_slot), value)] if *read_slot == slot => *value,
        _ => return None,
    };
    if !matches!(steps[2].instruction.reads(), [(Slot::Local(read_slot), value)]
        if *read_slot == slot && facts.same(*value, local_value))
    {
        return None;
    }
    for (producer, consumer) in [(0, 1), (2, 3)] {
        let outputs = steps[producer].instruction.writes();
        let inputs = stack_operands(steps[consumer].instruction);
        if outputs.len() != 1
            || !matches!(outputs[0].0, Slot::Stack(_))
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
        {
            return None;
        }
    }
    Some((local_value, facts.op(close)?.clone()))
}

/// Expand only the handler's local phi. Its leaves are the lead's null and the one assignment; a
/// same-numbered slot with another producer is not the source variable. A phi met for the first
/// time charges its own block once, and a cycle ends on the blocks already expanded.
fn nullable_resource_value(
    facts: &mut Facts<'_>,
    value: ValueId,
    null_value: ValueId,
    resource_value: ValueId,
    slot: Slot,
    handler_block: &CanonicalBlockId,
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut expanded = BTreeSet::new();
    let mut found_resource = false;
    while let Some(value) = pending.pop() {
        let value = facts.resolve(value);
        if facts.same(value, resource_value) {
            found_resource = true;
            continue;
        }
        if facts.same(value, null_value) {
            continue;
        }
        let Definition::Phi {
            block,
            slot: phi_slot,
        } = facts.ssa.value(value).def()
        else {
            return Ok(false);
        };
        if *phi_slot != slot {
            return Ok(false);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *phi_slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        if !expanded.insert(block.clone()) {
            continue;
        }
        facts.charge(block.bci())?;
        for input in phi.inputs() {
            match input {
                PhiInput::Value(input) => pending.push(*input),
                PhiInput::Itself if block == handler_block => {}
                PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(found_resource)
}

/// The two-row nullable-resource lowering: null initialization, one resource assignment, saved
/// return, and two conditional closes. The certificate reads the lowering's structure — the table
/// shape, the lead, the one assignment, the two copies, the saved return and the edges — with no
/// slot, call or name pinned: the resource's, binding's and saved return's slots and both calls'
/// owners and names are whatever the bytes and frames state. Every instruction and edge is
/// accounted for before Plan.
pub(super) fn prove_nullable_resource_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // The table shape: two catch-all rows of adjacent ordinals, the self row one instruction wide
    // and both rows entering the same handler, whose first instruction is the self row's range —
    // so a self row stretched over the handler's own close is not this lowering.
    let [body_row, self_row] = facts.handlers else {
        return Ok(None);
    };
    let (start, body_start, cleanup_start, handler_start) = (
        current.bci(),
        body_row.start_bci,
        body_row.end_bci,
        body_row.handler_bci,
    );
    if body_row.catch_type_index.is_some()
        || self_row.catch_type_index.is_some()
        || self_row.ordinal != body_row.ordinal + 1
        || self_row.start_bci != handler_start
        || self_row.handler_bci != handler_start
        || facts.next_bci(self_row.start_bci) != Some(self_row.end_bci)
        || !(start < body_start && body_start < cleanup_start && cleanup_start < handler_start)
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let lead = facts.bcis((start, body_start));
    let body = facts.bcis((body_start, cleanup_start));
    let normal = facts.bcis((cleanup_start, handler_start));
    let handler = facts.bcis((handler_start, facts.span_end(last_bci)));
    // The three regions are exactly the shape's own lengths — two, six and seven instructions —
    // whatever the slots and calls inside them are.
    let (
        [null_push, null_save],
        [n0, n1, n2, n3, return_load, normal_return],
        [primary_store, h0, h1, h2, h3, primary_load, rethrow],
    ) = (lead.as_slice(), normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    let local_written = |step: Step<'_>, slot| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written_slot, value)| {
                (*written_slot == Slot::Local(slot)).then_some(*value)
            })
    };
    // The lead is exactly `null; store`, into a slot no receiver occupies, both instructions of
    // the entry block, and the null the store's only operand.
    let Some(null_save_step) = facts.step(*null_save) else {
        return Ok(None);
    };
    let Some(Operation::Store {
        slot: resource_slot,
    }) = facts.op(*null_save)
    else {
        return Ok(None);
    };
    let resource_slot = *resource_slot;
    let Some(null_push_step) = facts.step(*null_push) else {
        return Ok(None);
    };
    let Some(null_value) = local_written(null_save_step, resource_slot) else {
        return Ok(None);
    };
    if resource_slot == 0
        || facts.op(*null_push) != Some(&Operation::Push(crate::facts::ConstantValue::Null))
        || facts.block_of(*null_push) != Some(current)
        || facts.block_of(*null_save) != Some(current)
        || !matches!(stack_operands(null_save_step.instruction).as_slice(), [(_, read)]
            if null_push_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)))
    {
        return Ok(None);
    }
    // A body that never leaves the entry block is the one-block lowering the local-null
    // certificate owns, which runs after this one; this certificate keeps only bodies a statement
    // of their own has branched.
    if body.iter().all(|bci| facts.block_of(*bci) == Some(current)) {
        return Ok(None);
    }
    // The handler binds one pending throwable: a store of a slot distinct from the resource's,
    // whose read value is the reference an exception edge hands this handler.
    let Some(Operation::Store { slot: binding_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let binding_slot = *binding_slot;
    if binding_slot == resource_slot || !handler_binding(facts, *primary_store) {
        return Ok(None);
    }
    // The one assignment: the body stores the resource slot exactly once, from a value some body
    // instruction produced — not the lead's null, and nothing defined in the lead or the copies.
    let resource_stores: Vec<u32> = body
        .iter()
        .copied()
        .filter(|bci| {
            matches!(
                facts.op(*bci),
                Some(Operation::Store {
                    slot: filled,
                }) if *filled == resource_slot
            )
        })
        .collect();
    let [resource_store] = resource_stores.as_slice() else {
        return Ok(None);
    };
    let Some(resource_step) = facts.step(*resource_store) else {
        return Ok(None);
    };
    let Some(resource_value) = local_written(resource_step, resource_slot) else {
        return Ok(None);
    };
    let produced_operands = stack_operands(resource_step.instruction);
    let [(_, produced)] = produced_operands.as_slice() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: producer_bci, ..
    } = facts.ssa.value(facts.resolve(*produced)).def()
    else {
        return Ok(None);
    };
    if !(body_start <= *producer_bci && *producer_bci < cleanup_start)
        || facts.op(*producer_bci) == Some(&Operation::Push(crate::facts::ConstantValue::Null))
    {
        return Ok(None);
    }
    // The two closes: each copy is the same four-instruction guarded call, and the calls are the
    // same member whatever its owner and name state.
    let (Some((normal_value, normal_call)), Some((handler_value, handler_call))) = (
        nullable_close_copy(facts, &[*n0, *n1, *n2, *n3], *return_load, resource_slot),
        nullable_close_copy(facts, &[*h0, *h1, *h2, *h3], *primary_load, resource_slot),
    ) else {
        return Ok(None);
    };
    if normal_call != handler_call {
        return Ok(None);
    }
    // The normal close reads the one assignment's own value: the assignment is what reaches the
    // normal exit, not a merge and not the lead's null.
    if !facts.same(normal_value, resource_value) {
        return Ok(None);
    }
    // The handler close reads the handler's own entry value, whose leaves are the lead's null and
    // the one assignment, in the resource's own slot.
    let Some(handler_block) = facts.block_of(*primary_store).cloned() else {
        return Ok(None);
    };
    if !nullable_resource_value(
        facts,
        handler_value,
        null_value,
        resource_value,
        Slot::Local(resource_slot),
        &handler_block,
    )? {
        return Ok(None);
    }
    // The saved return: the body's last instruction stores the statement's value in a slot of its
    // own, straight before the cleanup; the normal copy's return reads it back, and the handler's
    // rethrow reads the binding back.
    let Some(&saved_return) = body.last() else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: saved_slot }) = facts.op(saved_return) else {
        return Ok(None);
    };
    let saved_slot = *saved_slot;
    if saved_slot == resource_slot
        || saved_slot == binding_slot
        || facts.next_bci(saved_return) != Some(cleanup_start)
    {
        return Ok(None);
    }
    let (
        Some(save_step),
        Some(return_load_step),
        Some(return_step),
        Some(primary_store_step),
        Some(primary_load_step),
        Some(throw_step),
    ) = (
        facts.step(saved_return),
        facts.step(*return_load),
        facts.step(*normal_return),
        facts.step(*primary_store),
        facts.step(*primary_load),
        facts.step(*rethrow),
    )
    else {
        return Ok(None);
    };
    let Some(saved_value) = local_written(save_step, saved_slot) else {
        return Ok(None);
    };
    let Some(binding_value) = local_written(primary_store_step, binding_slot) else {
        return Ok(None);
    };
    if facts.op(*return_load) != Some(&Operation::Load { slot: saved_slot })
        || facts.op(*normal_return) != Some(&Operation::Return)
        || facts.op(*primary_load) != Some(&Operation::Load { slot: binding_slot })
        || !return_load_step
            .instruction
            .reads()
            .iter()
            .any(|(slot, value)| {
                *slot == Slot::Local(saved_slot) && facts.same(*value, saved_value)
            })
        || !matches!(stack_operands(return_step.instruction).as_slice(), [(_, read)]
            if return_load_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)))
        || !primary_load_step
            .instruction
            .reads()
            .iter()
            .any(|(slot, value)| {
                *slot == Slot::Local(binding_slot) && facts.same(*value, binding_value)
            })
        || !matches!(stack_operands(throw_step.instruction).as_slice(), [(_, read)]
            if primary_load_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)))
    {
        return Ok(None);
    }
    let protected = facts.blocks_in((body_start, cleanup_start));
    let normal_blocks = facts.blocks_in((cleanup_start, handler_start));
    let handler_blocks = facts.blocks_in((handler_start, facts.span_end(*rethrow)));
    let (
        Some(normal_entry),
        Some(normal_call_block),
        Some(return_block),
        Some(handler_entry),
        Some(handler_call_block),
        Some(rethrow_block),
    ) = (
        facts.block_of(*n0).cloned(),
        facts.block_at(*n2),
        facts.block_at(*return_load),
        facts.block_at(*primary_store),
        facts.block_at(*h2),
        facts.block_at(*primary_load),
    )
    else {
        return Ok(None);
    };
    let owned = facts.blocks_in((start, facts.span_end(*rethrow)));
    if owned.len() != facts.canonical.blocks().len()
        || facts
            .view
            .successor_ids(&normal_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([normal_call_block.clone(), return_block.clone()])
        || facts.view.successor_ids(&normal_call_block) != [return_block.clone()]
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_call_block.clone(), rethrow_block.clone()])
        || facts.view.successor_ids(&handler_call_block) != [rethrow_block.clone()]
        || !facts.view.successor_ids(&return_block).is_empty()
        || !facts.view.successor_ids(&rethrow_block).is_empty()
    {
        return Ok(None);
    }
    // The statement's whole extent, with the rethrow its last instruction: every instruction
    // covered by exactly the row the shape gives it — the body by the body row, the binding store
    // by the self row, everything else, both closes included, by none — and the body ends in the
    // saved return, not in a return of its own.
    if facts.op(*rethrow) != Some(&Operation::Throw) {
        return Ok(None);
    }
    for bci in facts.bcis((start, facts.span_end(*rethrow))) {
        facts.charge(bci)?;
        let expected = if body_start <= bci && bci < cleanup_start {
            Some(body_row.ordinal)
        } else if bci == handler_start {
            Some(self_row.ordinal)
        } else {
            None
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected.into_iter().collect::<Vec<_>>()
            || (body_start <= bci
                && bci < cleanup_start
                && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    // Every edge is one the shape states: exception edges from the protected blocks into the
    // handler and from the handler into itself, normal edges inside the copies and inside the
    // body (the body's own branches included), and a return edge only out of the return block.
    // Each edge charges its source block once.
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                edge.to() == &handler_entry
                    && ((protected.contains(edge.from()) && handler_ordinal == body_row.ordinal)
                        || (edge.from() == &handler_entry && handler_ordinal == self_row.ordinal))
            }
            CanonicalEdgeKind::Normal if normal_blocks.contains(edge.from()) => {
                normal_blocks.contains(edge.to())
            }
            CanonicalEdgeKind::Normal if protected.contains(edge.from()) => {
                protected.contains(edge.to()) || edge.to() == &normal_entry
            }
            CanonicalEdgeKind::Normal if handler_blocks.contains(edge.from()) => {
                handler_blocks.contains(edge.to())
            }
            CanonicalEdgeKind::Return { .. } => edge.from() == &return_block,
            _ => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    let origins = facts.bcis((start, facts.span_end(*rethrow)));
    Ok(Some(Plan {
        shape: Shape::NullableResourceFinally {
            row_ordinal: body_row.ordinal,
            normal_cleanup: (*n0, *return_load),
            handler_cleanup: (*primary_store, facts.span_end(*rethrow)),
            saved_return: (saved_return, *normal_return),
        },
        lead: (start, body_start),
        body: (body_start, cleanup_start),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One eight-instruction flag-guarded field read-modify-write, optionally followed by the same
/// guarded-throw tail in both copies: `iload flag; ifne exit; aload_0; dup; getfield F;
/// iconst K; isub; putfield F [`getstatic B; ifeq exit; new C; dup; ldc "S"; invokespecial
/// C.<init>(Ljava/lang/String;)V; athrow`]`. The value the branch tests is returned to the
/// caller, which ties it to the certificate's own flag writes; the field and the constant come
/// back so the two copies can be checked against one parameter set, and the tail's guard field,
/// class and message with them. Nothing here decides what the copies mean — only that this
/// exact shape, with one consumer per intermediate value, is what the bytes say.
#[derive(Clone, Debug, Eq, PartialEq)]
struct FlagCleanupGuard {
    /// The static `boolean` the tail reads, as the pool states it.
    field: (JvmBytes, JvmBytes, JvmBytes),
    /// The class the tail allocates.
    class: jarde_reader::model::JvmBytes,
    /// The message constant the tail passes the constructor, with exact JVM UTF-16 units.
    message: jarde_reader::model::JvmString,
}

fn flag_cleanup_copy(
    facts: &Facts<'_>,
    copy: &[u32],
    exit: u32,
    slot: u16,
) -> Option<(ValueId, Operation, i64, Option<FlagCleanupGuard>)> {
    let [
        test_load,
        branch,
        receiver_load,
        duplicate,
        field_read,
        constant,
        subtract,
        field_write,
        tail @ ..,
    ] = copy
    else {
        return None;
    };
    if !tail.is_empty() && tail.len() != 7 {
        return None;
    }
    let [
        test_load,
        branch,
        receiver_load,
        duplicate,
        field_read,
        constant,
        subtract,
        field_write,
    ] = [
        *test_load,
        *branch,
        *receiver_load,
        *duplicate,
        *field_read,
        *constant,
        *subtract,
        *field_write,
    ];
    let read = facts.op(field_read)?.clone();
    let write = facts.op(field_write)?.clone();
    let (
        Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: false,
            owner,
            name,
            descriptor,
        },
        Operation::Field {
            access: crate::facts::FieldAccess::Write,
            is_static: false,
            owner: write_owner,
            name: write_name,
            descriptor: write_descriptor,
        },
    ) = (&read, &write)
    else {
        return None;
    };
    if facts.op(test_load) != Some(&Operation::Load { slot })
        || facts.op(branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNotZero,
                target: exit,
            })
        || facts.op(receiver_load) != Some(&Operation::Load { slot: 0 })
        || facts.op(duplicate) != Some(&Operation::Duplicate)
        || facts.op(subtract)
            != Some(&Operation::Arithmetic {
                op: crate::facts::ArithmeticOp::Subtract,
            })
        || descriptor.0.as_slice() != b"I"
        || (owner, name, descriptor) != (write_owner, write_name, write_descriptor)
        || !matches!(
            facts.op(constant),
            Some(Operation::Push(crate::facts::ConstantValue::Int(_)))
        )
    {
        return None;
    }
    let steps: Vec<_> = copy
        .iter()
        .map(|bci| facts.step(*bci))
        .collect::<Option<_>>()?;
    // The receiver both field accesses act on is the method's own `this`, read once and
    // duplicated: the write's receiver is the `dup`'s lower copy, the read's its upper copy.
    let [(Slot::Local(0), receiver)] = steps[2].instruction.reads() else {
        return None;
    };
    if !matches!(
        facts.ssa.value(facts.resolve(*receiver)).def(),
        Definition::Entry {
            slot: Slot::Local(0),
            ..
        }
    ) {
        return None;
    }
    let (_, receiver_output) = steps[2]
        .instruction
        .writes()
        .iter()
        .copied()
        .find(|(written, _)| matches!(written, Slot::Stack(_)))?;
    let [(Slot::Local(read_slot), flag)] = steps[0].instruction.reads() else {
        return None;
    };
    if *read_slot != slot {
        return None;
    }
    let (_, flag_stack) = steps[0]
        .instruction
        .writes()
        .iter()
        .copied()
        .find(|(written, _)| matches!(written, Slot::Stack(_)))?;
    let stack_writes = |index: usize| -> Option<Vec<(Slot, ValueId)>> {
        let mut writes: Vec<(Slot, ValueId)> = steps[index]
            .instruction
            .writes()
            .iter()
            .filter(|(written, _)| matches!(written, Slot::Stack(_)))
            .copied()
            .collect();
        writes.sort_by_key(|(written, _)| match written {
            Slot::Stack(depth) => *depth,
            Slot::Local(slot) => u32::from(*slot),
        });
        Some(writes)
    };
    let duplicated = stack_writes(3)?;
    if duplicated.len() != 2 || duplicated[0].1 == duplicated[1].1 {
        return None;
    }
    let branch_inputs = stack_operands(steps[1].instruction);
    let duplicate_inputs = stack_operands(steps[3].instruction);
    let read_inputs = stack_operands(steps[4].instruction);
    let subtract_inputs = stack_operands(steps[6].instruction);
    let write_inputs = stack_operands(steps[7].instruction);
    let (Some(push_output), Some(read_output), Some(subtract_output)) = (
        stack_writes(5)?.first().map(|(_, value)| *value),
        stack_writes(4)?.first().map(|(_, value)| *value),
        stack_writes(6)?.first().map(|(_, value)| *value),
    ) else {
        return None;
    };
    if branch_inputs.len() != 1
        || duplicate_inputs.len() != 1
        || read_inputs.len() != 1
        || subtract_inputs.len() != 2
        || write_inputs.len() != 2
        || !facts.same(branch_inputs[0].1, flag_stack)
        || !facts.same(duplicate_inputs[0].1, receiver_output)
        || !facts.same(read_inputs[0].1, duplicated[1].1)
        || !facts.same(write_inputs[0].1, duplicated[0].1)
        || !facts.same(subtract_inputs[0].1, read_output)
        || !facts.same(subtract_inputs[1].1, push_output)
        || !facts.same(write_inputs[1].1, subtract_output)
    {
        return None;
    }
    // Every value the copy builds inside itself is consumed exactly once, where the copy
    // consumes it. The flag and the receiver are shared with the rest of the method, so their
    // consumers are the caller's linkage proof, not a count here.
    let consumed = |value: ValueId, consumer: u32| -> bool {
        facts
            .order
            .iter()
            .filter(|bci| {
                **bci != consumer
                    && facts.step(**bci).is_some_and(|step| {
                        stack_operands(step.instruction)
                            .iter()
                            .any(|(_, read)| facts.same(*read, value))
                    })
            })
            .count()
            == 0
    };
    for (value, consumer) in [
        (duplicated[0].1, field_write),
        (duplicated[1].1, field_read),
        (read_output, subtract),
        (push_output, subtract),
        (subtract_output, field_write),
    ] {
        if !consumed(value, consumer) {
            return None;
        }
    }
    let Operation::Push(crate::facts::ConstantValue::Int(constant)) = facts.op(constant)? else {
        return None;
    };
    let guard = if tail.is_empty() {
        None
    } else {
        let [
            guard_read,
            guard_branch,
            allocate,
            duplicate_throw,
            message,
            construct,
            rethrow_new,
        ] = tail
        else {
            return None;
        };
        let [
            guard_read,
            guard_branch,
            allocate,
            duplicate_throw,
            message,
            construct,
            rethrow_new,
        ] = [
            *guard_read,
            *guard_branch,
            *allocate,
            *duplicate_throw,
            *message,
            *construct,
            *rethrow_new,
        ];
        let Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            owner: guard_owner,
            name: guard_name,
            descriptor: guard_descriptor,
        } = facts.op(guard_read)?
        else {
            return None;
        };
        if guard_descriptor.0.as_slice() != b"Z"
            || facts.op(guard_branch)
                != Some(&Operation::Comparison {
                    op: CompareOp::JumpIfZero,
                    target: exit,
                })
        {
            return None;
        }
        let Operation::Allocate { ty: class } = facts.op(allocate)? else {
            return None;
        };
        let Operation::Push(crate::facts::ConstantValue::String(message)) = facts.op(message)?
        else {
            return None;
        };
        let Operation::Invoke(target) = facts.op(construct)? else {
            return None;
        };
        if target.kind() != InvokeKind::Special
            || target.name() != "<init>"
            || target.descriptor() != "(Ljava/lang/String;)V"
            || target.raw_owner() != class
            || facts.op(rethrow_new) != Some(&Operation::Throw)
        {
            return None;
        }
        // The tail's own value flow, under the same one-consumer-per-value discipline: the
        // allocation feeds the `dup` alone, the `dup`'s upper copy and the message feed the
        // constructor alone, the constructor's initialized value feeds the `athrow` alone — and
        // the `dup`'s lower copy reads nowhere, because the constructor call converts it in
        // place, which is what makes the `athrow` throw the initialized instance. The indexes
        // are the full copy's: the eight read-modify-write instructions, then the tail.
        let (Some(allocate_output), Some(message_output), Some(initialized)) = (
            stack_writes(10)?.first().map(|(_, value)| *value),
            stack_writes(12)?.first().map(|(_, value)| *value),
            stack_writes(13)?.first().map(|(_, value)| *value),
        ) else {
            return None;
        };
        let tail_thrown = stack_writes(11)?;
        if tail_thrown.len() != 2 || tail_thrown[0].1 == tail_thrown[1].1 {
            return None;
        }
        let guard_value = stack_writes(8)?.first().map(|(_, value)| *value)?;
        let construct_inputs = stack_operands(steps[13].instruction);
        let guard_branch_inputs = stack_operands(steps[9].instruction);
        let throw_inputs = stack_operands(steps[14].instruction);
        if construct_inputs.len() != 2
            || guard_branch_inputs.len() != 1
            || throw_inputs.len() != 1
            || !facts.same(guard_branch_inputs[0].1, guard_value)
            || !facts.same(construct_inputs[0].1, tail_thrown[1].1)
            || !facts.same(construct_inputs[1].1, message_output)
            || !facts.same(throw_inputs[0].1, initialized)
        {
            return None;
        }
        for (value, consumer) in [
            (allocate_output, duplicate_throw),
            (tail_thrown[1].1, construct),
            (message_output, construct),
            (initialized, rethrow_new),
        ] {
            if !consumed(value, consumer) {
                return None;
            }
        }
        // The `dup`'s lower copy is the one value the conversion kills: no instruction may read
        // it, the `athrow` included.
        if !consumed(tail_thrown[0].1, rethrow_new) {
            return None;
        }
        Some(FlagCleanupGuard {
            field: (
                guard_owner.clone(),
                guard_name.clone(),
                guard_descriptor.clone(),
            ),
            class: class.clone(),
            message: message.clone(),
        })
    };
    Some((*flag, read, *constant, guard))
}

/// The cleanup copies read the flag the lead initialises and the body sets. The normal copy
/// runs only after the body completed, so its read must be the `true` store's own value. The
/// handler copy runs after any protected instruction, so its read may carry either write: a
/// direct definition or a handler phi whose inputs are both, expanded to a fixpoint.
fn flag_value_provenance(
    facts: &mut Facts<'_>,
    value: ValueId,
    lead_store: ValueId,
    set_store: ValueId,
    handler_entry: u32,
    flag_slot: u16,
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(false);
        }
        if facts.same(value, lead_store) || facts.same(value, set_store) {
            continue;
        }
        let Definition::Phi { block, slot } = facts.ssa.value(value).def() else {
            return Ok(false);
        };
        if *slot != Slot::Local(flag_slot) {
            return Ok(false);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself if block.bci() == handler_entry => {}
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(true)
}

/// Whether one value is the expected one, through the join phis a two-predecessor block may
/// put in the read's way: the direct definition or a phi whose every input is, expanded to a
/// fixpoint.
fn value_is(facts: &mut Facts<'_>, value: ValueId, expected: ValueId) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(false);
        }
        if facts.same(value, expected) {
            continue;
        }
        let Definition::Phi { block, slot } = facts.ssa.value(value).def() else {
            return Ok(false);
        };
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(true)
}

/// The fixed two-row flag lowering: a two-instruction `false` initialisation, a body that sets
/// the same local `true` exactly once before it saves the returned value, and two equivalent
/// eight-instruction field-update copies. Every instruction and edge is accounted for before
/// Plan; the body, the lead and the normal copy's own test may share the entry block, which is
/// why the body's ownership is read instruction by instruction and not block by block.
pub(super) fn prove_flag_conditional_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [body_row, self_row] = facts.handlers else {
        return Ok(None);
    };
    let (start, body_start, cleanup_start, handler_start) = (
        current.bci(),
        body_row.start_bci,
        body_row.end_bci,
        body_row.handler_bci,
    );
    if body_row.catch_type_index.is_some()
        || self_row.catch_type_index.is_some()
        || self_row.ordinal != body_row.ordinal + 1
        || self_row.start_bci != handler_start
        || self_row.handler_bci != handler_start
        || facts.next_bci(self_row.start_bci) != Some(self_row.end_bci)
        || facts.order.len() > 64
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let lead = facts.bcis((start, body_start));
    let body = facts.bcis((body_start, cleanup_start));
    let normal = facts.bcis((cleanup_start, handler_start));
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let handler = facts.bcis((handler_start, facts.span_end(last_bci)));
    let (
        [false_push, false_store],
        [
            n0,
            n1,
            n2,
            _n3,
            _n4,
            _n5,
            _n6,
            _n7,
            normal_tail @ ..,
            return_load,
            normal_return,
        ],
        [
            primary_store,
            h0,
            _h1,
            h2,
            _h3,
            _h4,
            _h5,
            _h6,
            _h7,
            handler_tail @ ..,
            primary_load,
            rethrow,
        ],
    ) = (lead.as_slice(), normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    // The two copies are the same length: the read-modify-write core alone, or the core with the
    // same seven-instruction guarded-throw tail in both. Anything else is not this lowering.
    if normal_tail.len() != handler_tail.len()
        || (!normal_tail.is_empty() && normal_tail.len() != 7)
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot: flag_slot }) = facts.op(*false_store) else {
        return Ok(None);
    };
    let flag_slot = *flag_slot;
    if flag_slot == 0
        || facts.op(*false_push) != Some(&Operation::Push(crate::facts::ConstantValue::Int(0)))
        || facts.op(*n0) != Some(&Operation::Load { slot: flag_slot })
        || !matches!(facts.op(*primary_store), Some(Operation::Store { .. }))
        || !matches!(facts.op(*primary_load), Some(Operation::Load { .. }))
        || facts.op(*rethrow) != Some(&Operation::Throw)
        || facts.next_bci(*rethrow).is_some()
    {
        return Ok(None);
    }
    // The lead is the method's own first two instructions, and the body, the lead and the
    // normal copy's test share the entry block: the body's ownership is proved per instruction.
    if body.is_empty()
        || facts.block_of(*false_push) != Some(current)
        || facts.block_of(*false_store) != Some(current)
        || body
            .iter()
            .copied()
            .chain([*n0, *n1])
            .any(|bci| facts.block_of(bci) != Some(current))
    {
        return Ok(None);
    }
    // The body sets the flag `true` exactly once, immediately before it saves the returned
    // value: the store's only successors in the body are the save's load and store, and the
    // save ends the body.
    let flag_stores: Vec<u32> = body
        .iter()
        .copied()
        .filter(
            |bci| matches!(facts.op(*bci), Some(Operation::Store { slot }) if *slot == flag_slot),
        )
        .collect();
    if flag_stores.len() != 1 {
        return Ok(None);
    }
    let set_true = flag_stores[0];
    let Some(save_store) = body.last().copied() else {
        return Ok(None);
    };
    let Some(one_push) = facts.previous_bci(set_true) else {
        return Ok(None);
    };
    let Some(save_load) = facts.previous_bci(save_store) else {
        return Ok(None);
    };
    if facts.op(one_push) != Some(&Operation::Push(crate::facts::ConstantValue::Int(1)))
        || !matches!(facts.op(save_load), Some(Operation::Load { .. }))
        || facts.next_bci(set_true) != Some(save_load)
        || facts.next_bci(save_load) != Some(save_store)
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot: save_slot }) = facts.op(save_store) else {
        return Ok(None);
    };
    let save_slot = *save_slot;
    if save_slot == flag_slot {
        return Ok(None);
    }
    // The slot is written nowhere else: the lead's `false` and the body's one `true` are the
    // only definitions either copy's condition can read.
    if facts
        .bcis((start, facts.span_end(last_bci)))
        .into_iter()
        .any(|bci| {
            bci != *false_store
                && bci != set_true
                && matches!(facts.op(bci), Some(Operation::Store { slot }) if *slot == flag_slot)
        })
    {
        return Ok(None);
    }
    // The normal copy's completion is the saved value's own return; the handler's is the
    // pending throwable's rethrow, whose binding store the self-protecting row covers.
    if facts.op(*return_load) != Some(&Operation::Load { slot: save_slot })
        || facts.op(*normal_return) != Some(&Operation::Return)
        || !handler_binding(facts, *primary_store)
    {
        return Ok(None);
    }
    let (
        Some((normal_flag, normal_field, normal_constant, normal_guard)),
        Some((handler_flag, handler_field, handler_constant, handler_guard)),
    ) = (
        flag_cleanup_copy(
            facts,
            &normal[..8 + normal_tail.len()],
            *return_load,
            flag_slot,
        ),
        flag_cleanup_copy(
            facts,
            &handler[1..9 + handler_tail.len()],
            *primary_load,
            flag_slot,
        ),
    )
    else {
        return Ok(None);
    };
    if normal_field != handler_field
        || normal_constant != handler_constant
        || normal_guard != handler_guard
    {
        return Ok(None);
    }
    let (Some(normal_step), Some(save_step), Some(false_step), Some(return_step), Some(throw_step)) = (
        facts.step(*return_load),
        facts.step(save_store),
        facts.step(*false_store),
        facts.step(*normal_return),
        facts.step(*rethrow),
    ) else {
        return Ok(None);
    };
    let local_written = |step: Step<'_>, slot| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written_slot, value)| {
                (*written_slot == Slot::Local(slot)).then_some(*value)
            })
    };
    let Some(Operation::Store { slot: primary_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let primary_slot = *primary_slot;
    let (Some(set_step), Some(primary_step)) = (facts.step(set_true), facts.step(*primary_store))
    else {
        return Ok(None);
    };
    let (Some(set_value), Some(lead_value), Some(saved_value), Some(primary_value)) = (
        local_written(set_step, flag_slot),
        local_written(false_step, flag_slot),
        local_written(save_step, save_slot),
        local_written(primary_step, primary_slot),
    ) else {
        return Ok(None);
    };
    let return_inputs = stack_operands(return_step.instruction);
    let throw_inputs = stack_operands(throw_step.instruction);
    let primary_load_step = facts.step(*primary_load);
    let proven = flag_value_provenance(
        facts,
        handler_flag,
        lead_value,
        set_value,
        handler_start,
        flag_slot,
    )?;
    let primary_load_reads_ok = primary_load_step.is_some_and(|step| {
        step.instruction.reads().iter().any(|(slot, value)| {
            *slot == Slot::Local(primary_slot) && facts.same(*value, primary_value)
        })
    });
    let return_reads_ok = normal_step.instruction.reads().iter().any(|(slot, value)| {
        *slot == Slot::Local(save_slot) && value_is(facts, *value, saved_value).unwrap_or(false)
    });
    let return_input_ok = matches!(return_inputs.as_slice(), [(_, read)]
        if normal_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let throw_input_ok = throw_inputs.iter().any(|(_, value)| {
        facts.step(*primary_load).is_some_and(|step| {
            step.instruction
                .writes()
                .iter()
                .any(|(_, written)| facts.same(*written, *value))
        })
    });
    if !facts.same(normal_flag, set_value)
        || !proven
        || facts.op(*primary_load) != Some(&Operation::Load { slot: primary_slot })
        || !primary_load_reads_ok
        || !return_reads_ok
        || !return_input_ok
        || !throw_input_ok
    {
        return Ok(None);
    }
    let protected = facts.blocks_in((body_start, cleanup_start));
    let handler_blocks = facts.blocks_in((handler_start, facts.span_end(*rethrow)));
    let mut normal_throw_block = None;
    let mut handler_throw_block = None;
    if !normal_tail.is_empty() {
        let Some(block) = facts.block_of(normal[10]) else {
            return Ok(None);
        };
        normal_throw_block = Some(block.clone());
    }
    if !handler_tail.is_empty() {
        let Some(block) = facts.block_of(handler[11]) else {
            return Ok(None);
        };
        handler_throw_block = Some(block.clone());
    }
    let (
        Some(update_block),
        Some(return_block),
        Some(handler_entry),
        Some(handler_update_block),
        Some(rethrow_block),
    ) = (
        facts.block_of(*n2).cloned(),
        facts.block_of(*normal_return).cloned(),
        facts.block_of(*primary_store).cloned(),
        facts.block_of(*h2).cloned(),
        facts.block_of(*rethrow).cloned(),
    )
    else {
        return Ok(None);
    };
    // With the guarded-throw tail the update arm branches once more: the throw block ends in an
    // `athrow` no exception row covers, so its own effect is the copy's completion there.
    let (update_exits, handler_update_exits) = (
        match (&normal_throw_block, &return_block) {
            (Some(throw), return_block) => {
                BTreeSet::from([(*throw).clone(), (*return_block).clone()])
            }
            (None, return_block) => BTreeSet::from([(*return_block).clone()]),
        },
        match (&handler_throw_block, &rethrow_block) {
            (Some(throw), rethrow_block) => {
                BTreeSet::from([(*throw).clone(), (*rethrow_block).clone()])
            }
            (None, rethrow_block) => BTreeSet::from([(*rethrow_block).clone()]),
        },
    );
    let owned = facts.blocks_in((start, facts.span_end(*rethrow)));
    if owned.len() != facts.canonical.blocks().len()
        || protected.is_empty()
        || facts
            .view
            .successor_ids(current)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([update_block.clone(), return_block.clone()])
        || facts
            .view
            .successor_ids(&update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != update_exits
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_update_block.clone(), rethrow_block.clone()])
        || facts
            .view
            .successor_ids(&handler_update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != handler_update_exits
        || normal_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || handler_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || !facts.view.successor_ids(&return_block).is_empty()
        || !facts.view.successor_ids(&rethrow_block).is_empty()
    {
        return Ok(None);
    }
    for bci in facts.bcis((start, facts.span_end(*rethrow))) {
        facts.charge(bci)?;
        let expected: Vec<u32> = if body_start <= bci && bci < cleanup_start {
            vec![body_row.ordinal]
        } else if bci == handler_start {
            vec![self_row.ordinal]
        } else {
            Vec::new()
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (body_start <= bci
                && bci < cleanup_start
                && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_handler = handler_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    edge.to() == &handler_entry
                        && ((protected.contains(block.id()) && handler_ordinal == body_row.ordinal)
                            || (block.id() == &handler_entry
                                && handler_ordinal == self_row.ordinal))
                }
                CanonicalEdgeKind::Normal if block.id() == current => {
                    edge.to() == &update_block || edge.to() == &return_block
                }
                CanonicalEdgeKind::Normal if block.id() == &update_block => {
                    edge.to() == &return_block
                        || normal_throw_block
                            .as_ref()
                            .is_some_and(|throw| edge.to() == throw)
                }
                CanonicalEdgeKind::Normal if from_handler => {
                    handler_blocks.contains(edge.to()) || edge.to() == &rethrow_block
                }
                CanonicalEdgeKind::Return { .. } => block.id() == &return_block,
                _ => false,
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let origins = facts.bcis((start, facts.span_end(*rethrow)));
    Ok(Some(Plan {
        shape: Shape::FlagConditionalFinally {
            row_ordinal: body_row.ordinal,
            flag_slot,
            normal_cleanup: (cleanup_start, *return_load),
            handler_cleanup: (*h0, *primary_load),
            saved_return: (save_store, *normal_return),
        },
        lead: (start, body_start),
        body: (body_start, cleanup_start),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// One four-instruction null-guarded optional call on a local slot, optionally followed by the
/// same seven-instruction guarded-throw tail both copies may share: `aload s; ifnull exit;
/// aload s; invokevirtual T ()V [`getstatic B; ifeq exit; new C; dup; ldc "S"; invokespecial
/// C.<init>(Ljava/lang/String;)V; athrow`]`. The call's target comes back so the two copies can
/// be checked against one parameter set — the certificate requires no owner or name of its own,
/// only that both copies call the same one `()V` on the slot's value — and the tail's guard
/// field, class and message with it. Nothing here decides what the copy means — only that this
/// exact shape, with one consumer per intermediate value, is what the bytes say.
fn local_null_cleanup_copy(
    facts: &Facts<'_>,
    copy: &[u32],
    exit: u32,
    slot: u16,
) -> Option<(ValueId, Operation, Option<FlagCleanupGuard>)> {
    let [test_load, branch, receiver_load, close, tail @ ..] = copy else {
        return None;
    };
    if !tail.is_empty() && tail.len() != 7 {
        return None;
    }
    if facts.op(*test_load) != Some(&Operation::Load { slot })
        || facts.op(*branch)
            != Some(&Operation::Comparison {
                op: CompareOp::JumpIfNull,
                target: exit,
            })
        || facts.op(*receiver_load) != Some(&Operation::Load { slot })
        || !matches!(facts.op(*close), Some(Operation::Invoke(target))
            if target.kind() == InvokeKind::Virtual && target.descriptor() == "()V")
    {
        return None;
    }
    let target = match facts.op(*close)? {
        Operation::Invoke(target) => Operation::Invoke(target.clone()),
        _ => return None,
    };
    let steps: Vec<_> = copy
        .iter()
        .map(|bci| facts.step(*bci))
        .collect::<Option<_>>()?;
    // The branch and the call act on the one value the first `aload` put on the stack: the two
    // loads read the same slot's same definition, which is what makes both copies' tests
    // decisions about one variable.
    let [(Slot::Local(read_slot), test_value)] = steps[0].instruction.reads() else {
        return None;
    };
    if *read_slot != slot {
        return None;
    }
    if !matches!(steps[2].instruction.reads(), [(Slot::Local(read_slot), value)]
        if *read_slot == slot && facts.same(*value, *test_value))
    {
        return None;
    }
    // Every value the copy builds inside itself is consumed exactly once, where the copy
    // consumes it.
    let consumed = |value: ValueId, consumer: u32| -> bool {
        facts
            .order
            .iter()
            .filter(|bci| {
                **bci != consumer
                    && facts.step(**bci).is_some_and(|step| {
                        stack_operands(step.instruction)
                            .iter()
                            .any(|(_, read)| facts.same(*read, value))
                    })
            })
            .count()
            == 0
    };
    for (producer, consumer) in [(0, 1), (2, 3)] {
        let outputs: Vec<_> = steps[producer]
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let inputs = stack_operands(steps[consumer].instruction);
        if outputs.len() != 1
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
            || !consumed(outputs[0].1, copy[consumer])
        {
            return None;
        }
    }
    let guard = if tail.is_empty() {
        None
    } else {
        let [
            guard_read,
            guard_branch,
            allocate,
            duplicate_throw,
            message,
            construct,
            rethrow_new,
        ] = tail
        else {
            return None;
        };
        let Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            owner: guard_owner,
            name: guard_name,
            descriptor: guard_descriptor,
        } = facts.op(*guard_read)?
        else {
            return None;
        };
        if guard_descriptor.0.as_slice() != b"Z"
            || facts.op(*guard_branch)
                != Some(&Operation::Comparison {
                    op: CompareOp::JumpIfZero,
                    target: exit,
                })
        {
            return None;
        }
        let Operation::Allocate { ty: class } = facts.op(*allocate)? else {
            return None;
        };
        let Operation::Push(crate::facts::ConstantValue::String(message)) = facts.op(*message)?
        else {
            return None;
        };
        let Operation::Invoke(construct_target) = facts.op(*construct)? else {
            return None;
        };
        if construct_target.kind() != InvokeKind::Special
            || construct_target.name() != "<init>"
            || construct_target.descriptor() != "(Ljava/lang/String;)V"
            || construct_target.raw_owner() != class
            || facts.op(*rethrow_new) != Some(&Operation::Throw)
        {
            return None;
        }
        // The tail's own value flow, under the same one-consumer-per-value discipline: the
        // allocation feeds the `dup` alone, the `dup`'s upper copy and the message feed the
        // constructor alone, the constructor's initialized value feeds the `athrow` alone — and
        // the `dup`'s lower copy reads nowhere, because the constructor call converts it in
        // place, which is what makes the `athrow` throw the initialized instance. The indexes
        // are the full copy's: the four guarded-call instructions, then the tail.
        let (Some(allocate_output), Some(message_output), Some(initialized)) = (
            stack_writes_at(facts, copy, 6)?
                .first()
                .map(|(_, value)| *value),
            stack_writes_at(facts, copy, 8)?
                .first()
                .map(|(_, value)| *value),
            stack_writes_at(facts, copy, 9)?
                .first()
                .map(|(_, value)| *value),
        ) else {
            return None;
        };
        let tail_thrown = stack_writes_at(facts, copy, 7)?;
        if tail_thrown.len() != 2 || tail_thrown[0].1 == tail_thrown[1].1 {
            return None;
        }
        let guard_value = stack_writes_at(facts, copy, 4)?
            .first()
            .map(|(_, value)| *value)?;
        let construct_inputs = stack_operands(steps[9].instruction);
        let guard_branch_inputs = stack_operands(steps[5].instruction);
        let throw_inputs = stack_operands(steps[10].instruction);
        if construct_inputs.len() != 2
            || guard_branch_inputs.len() != 1
            || throw_inputs.len() != 1
            || !facts.same(guard_branch_inputs[0].1, guard_value)
            || !facts.same(construct_inputs[0].1, tail_thrown[1].1)
            || !facts.same(construct_inputs[1].1, message_output)
            || !facts.same(throw_inputs[0].1, initialized)
        {
            return None;
        }
        for (value, consumer) in [
            (allocate_output, *duplicate_throw),
            (tail_thrown[1].1, *construct),
            (message_output, *construct),
            (initialized, *rethrow_new),
        ] {
            if !consumed(value, consumer) {
                return None;
            }
        }
        // The `dup`'s lower copy is the one value the conversion kills: no instruction may read
        // it, the `athrow` included.
        if !consumed(tail_thrown[0].1, *rethrow_new) {
            return None;
        }
        Some(FlagCleanupGuard {
            field: (
                guard_owner.clone(),
                guard_name.clone(),
                guard_descriptor.clone(),
            ),
            class: class.clone(),
            message: message.clone(),
        })
    };
    Some((*test_value, target, guard))
}

/// The stack slots one copy instruction writes, addressed by the copy's own index.
fn stack_writes_at(facts: &Facts<'_>, copy: &[u32], index: usize) -> Option<Vec<(Slot, ValueId)>> {
    let mut writes: Vec<_> = facts
        .step(*copy.get(index)?)?
        .instruction
        .writes()
        .iter()
        .filter(|(written, _)| matches!(written, Slot::Stack(_)))
        .copied()
        .collect();
    writes.sort_by_key(|(written, _)| match written {
        Slot::Stack(depth) => *depth,
        Slot::Local(slot) => u32::from(*slot),
    });
    Some(writes)
}

/// The handler copy runs after any protected instruction, so its read of the cleanup slot may
/// carry the lead's null or one body assignment: a direct definition or a handler phi whose
/// inputs are those, expanded to a fixpoint. The `Ok` flag answers whether the body's own
/// written value is among the read's sources — the proof that the copy really reads the value
/// the body wrote, not the lead's null alone.
fn local_null_handler_provenance(
    facts: &mut Facts<'_>,
    value: ValueId,
    lead_store: ValueId,
    body_stores: &[ValueId],
    handler_entry: u32,
    slot: u16,
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    let mut found_body = false;
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(false);
        }
        if body_stores.iter().any(|store| facts.same(value, *store)) {
            found_body = true;
            continue;
        }
        if facts.same(value, lead_store) {
            continue;
        }
        let Definition::Phi {
            block,
            slot: phi_slot,
        } = facts.ssa.value(value).def()
        else {
            return Ok(false);
        };
        if *phi_slot != Slot::Local(slot) {
            return Ok(false);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *phi_slot && facts.same(phi.value(), value)
        }) else {
            return Ok(false);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself if block.bci() == handler_entry => {}
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(false),
            }
        }
    }
    Ok(found_body)
}

/// The fixed two-row nullable-local lowering: a two-instruction `null` initialisation, a body
/// whose same-slot assignments all precede its saved return, and two equivalent four-instruction
/// optional-call copies, with the shared optional guarded-throw tail both copies may carry.
/// Every instruction and edge is accounted for before Plan; the body, the lead and the normal
/// copy's own test share the entry block, which is why the body's ownership is read instruction
/// by instruction and not block by block.
pub(super) fn prove_local_null_conditional_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [body_row, self_row] = facts.handlers else {
        return Ok(None);
    };
    let (start, body_start, cleanup_start, handler_start) = (
        current.bci(),
        body_row.start_bci,
        body_row.end_bci,
        body_row.handler_bci,
    );
    if body_row.catch_type_index.is_some()
        || self_row.catch_type_index.is_some()
        || self_row.ordinal != body_row.ordinal + 1
        || self_row.start_bci != handler_start
        || self_row.handler_bci != handler_start
        || facts.next_bci(self_row.start_bci) != Some(self_row.end_bci)
        || facts.order.len() > 64
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let lead = facts.bcis((start, body_start));
    let body = facts.bcis((body_start, cleanup_start));
    let normal = facts.bcis((cleanup_start, handler_start));
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let handler = facts.bcis((handler_start, facts.span_end(last_bci)));
    let (
        [null_push, null_store],
        [
            _test_load,
            _branch,
            _receiver_load,
            _close,
            normal_tail @ ..,
            return_load,
            normal_return,
        ],
        [
            primary_store,
            _handler_test_load,
            _handler_branch,
            _handler_receiver_load,
            _handler_close,
            handler_tail @ ..,
            primary_load,
            rethrow,
        ],
    ) = (lead.as_slice(), normal.as_slice(), handler.as_slice())
    else {
        return Ok(None);
    };
    // The two copies are the same length: the four guarded-call instructions alone, or the core
    // with the same seven-instruction guarded-throw tail in both. Anything else is not this
    // lowering.
    if normal_tail.len() != handler_tail.len()
        || (!normal_tail.is_empty() && normal_tail.len() != 7)
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot }) = facts.op(*null_store) else {
        return Ok(None);
    };
    let slot = *slot;
    if slot == 0
        || facts.op(*null_push) != Some(&Operation::Push(crate::facts::ConstantValue::Null))
        || !matches!(facts.op(*return_load), Some(Operation::Load { .. }))
        || facts.op(*normal_return) != Some(&Operation::Return)
        || !matches!(facts.op(*primary_store), Some(Operation::Store { slot: stored }) if *stored != slot)
        || !matches!(facts.op(*primary_load), Some(Operation::Load { slot: loaded }) if *loaded != slot)
        || facts.op(*rethrow) != Some(&Operation::Throw)
        || facts.next_bci(*rethrow).is_some()
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot: primary_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let primary_slot = *primary_slot;
    // The lead is the method's own first two instructions, and the body, the lead and the
    // normal copy's test share the entry block: the body's ownership is proved per instruction.
    if body.is_empty()
        || facts.block_of(*null_push) != Some(current)
        || facts.block_of(*null_store) != Some(current)
        || body
            .iter()
            .copied()
            .chain([normal[0], normal[1]])
            .any(|bci| facts.block_of(bci) != Some(current))
    {
        return Ok(None);
    }
    // The body fills the slot, and only there: the lead's `null` and the body's assignments are
    // the only definitions either copy's condition can read. An assignment anywhere else — the
    // copies themselves, the handler, the code after the statement — is not this lowering.
    let body_store_bcis: Vec<u32> = body
        .iter()
        .copied()
        .filter(|bci| {
            matches!(facts.op(*bci), Some(Operation::Store { slot: filled }) if *filled == slot)
        })
        .collect();
    if body_store_bcis.is_empty()
        || facts
            .bcis((start, facts.span_end(last_bci)))
            .into_iter()
            .any(|bci| {
                bci != *null_store
                    && !body_store_bcis.contains(&bci)
                    && matches!(
                        facts.op(bci),
                        Some(Operation::Store { slot: filled }) if *filled == slot
                    )
            })
    {
        return Ok(None);
    }
    // The body's completion is the saved return: the statement's last instruction stores the
    // returned value, and the slot it stores is not the cleanup's own.
    let Some(save_store) = body.last().copied() else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: save_slot }) = facts.op(save_store) else {
        return Ok(None);
    };
    let save_slot = *save_slot;
    if save_slot == slot || facts.next_bci(save_store) != Some(cleanup_start) {
        return Ok(None);
    }
    // The normal copy's completion is the saved value's own return; the handler's is the
    // pending throwable's rethrow, whose binding store the self-protecting row covers.
    if facts.op(*return_load) != Some(&Operation::Load { slot: save_slot })
        || facts.op(*primary_load) != Some(&Operation::Load { slot: primary_slot })
        || !handler_binding(facts, *primary_store)
    {
        return Ok(None);
    }
    let (
        Some((normal_value, normal_target, normal_guard)),
        Some((handler_value, handler_target, handler_guard)),
    ) = (
        local_null_cleanup_copy(facts, &normal[..4 + normal_tail.len()], *return_load, slot),
        local_null_cleanup_copy(
            facts,
            &handler[1..5 + handler_tail.len()],
            *primary_load,
            slot,
        ),
    )
    else {
        return Ok(None);
    };
    if normal_target != handler_target || normal_guard != handler_guard {
        return Ok(None);
    }
    let (
        Some(null_step),
        Some(null_store_step),
        Some(save_step),
        Some(return_step),
        Some(throw_step),
    ) = (
        facts.step(*null_push),
        facts.step(*null_store),
        facts.step(save_store),
        facts.step(*normal_return),
        facts.step(*rethrow),
    )
    else {
        return Ok(None);
    };
    let local_written = |step: Step<'_>, slot| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(written_slot, value)| {
                (*written_slot == Slot::Local(slot)).then_some(*value)
            })
    };
    let (Some(lead_value), Some(saved_value), Some(primary_value)) = (
        local_written(null_store_step, slot),
        local_written(save_step, save_slot),
        facts
            .step(*primary_store)
            .and_then(|step| local_written(step, primary_slot)),
    ) else {
        return Ok(None);
    };
    // Every body assignment's right-hand value has a producer of its own, and none of them is a
    // null constant: the lead's `aconst_null` is the one null source either copy's test reads,
    // which is what makes the folded cleanup's `!= null` the body-assigned test.
    for bci in &body_store_bcis {
        let Some(step) = facts.step(*bci) else {
            return Ok(None);
        };
        let Some(written) = local_written(step, slot) else {
            return Ok(None);
        };
        let Definition::Instruction { bci: producer, .. } =
            facts.ssa.value(facts.resolve(written)).def()
        else {
            return Ok(None);
        };
        if facts.op(*producer) == Some(&Operation::Push(crate::facts::ConstantValue::Null)) {
            return Ok(None);
        }
    }
    let last_body_store = body_store_bcis[body_store_bcis.len() - 1];
    let Some(last_store_value) = facts
        .step(last_body_store)
        .and_then(|step| local_written(step, slot))
    else {
        return Ok(None);
    };
    let body_store_values: Vec<_> = body_store_bcis
        .iter()
        .filter_map(|bci| facts.step(*bci).and_then(|step| local_written(step, slot)))
        .collect();
    let return_inputs = stack_operands(return_step.instruction);
    let throw_inputs = stack_operands(throw_step.instruction);
    let handler_proven = local_null_handler_provenance(
        facts,
        handler_value,
        lead_value,
        &body_store_values,
        handler_start,
        slot,
    )?;
    let lead_operand_ok = matches!(stack_operands(null_store_step.instruction).as_slice(), [(_, read)]
        if null_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let return_reads_ok = facts.step(*return_load).is_some_and(|step| {
        step.instruction.reads().iter().any(|(read_slot, value)| {
            *read_slot == Slot::Local(save_slot) && facts.same(*value, saved_value)
        })
    });
    let return_input_ok = matches!(return_inputs.as_slice(), [(_, read)]
        if facts.step(*return_load).is_some_and(|step| step
            .instruction
            .writes()
            .iter()
            .any(|(_, value)| facts.same(*value, *read))));
    let primary_load_reads_ok = facts.step(*primary_load).is_some_and(|step| {
        step.instruction.reads().iter().any(|(read_slot, value)| {
            *read_slot == Slot::Local(primary_slot) && facts.same(*value, primary_value)
        })
    });
    let throw_input_ok = matches!(throw_inputs.as_slice(), [(_, read)]
        if facts.step(*primary_load).is_some_and(|step| step
            .instruction
            .writes()
            .iter()
            .any(|(_, written)| facts.same(*written, *read))));
    if !lead_operand_ok {
        return Ok(None);
    }
    if !handler_proven {
        return Ok(None);
    }
    if !facts.same(normal_value, last_store_value) {
        return Ok(None);
    }
    if !return_reads_ok {
        return Ok(None);
    }
    if !return_input_ok {
        return Ok(None);
    }
    if !primary_load_reads_ok {
        return Ok(None);
    }
    if !throw_input_ok {
        return Ok(None);
    }
    let protected = facts.blocks_in((body_start, cleanup_start));
    let handler_blocks = facts.blocks_in((handler_start, facts.span_end(*rethrow)));
    let mut normal_throw_block = None;
    let mut handler_throw_block = None;
    if !normal_tail.is_empty() {
        let Some(block) = facts.block_of(normal[10]) else {
            return Ok(None);
        };
        normal_throw_block = Some(block.clone());
    }
    if !handler_tail.is_empty() {
        let Some(block) = facts.block_of(handler[11]) else {
            return Ok(None);
        };
        handler_throw_block = Some(block.clone());
    }
    let (
        Some(update_block),
        Some(return_block),
        Some(handler_entry),
        Some(handler_update_block),
        Some(rethrow_block),
    ) = (
        facts.block_of(normal[2]).cloned(),
        facts.block_of(*return_load).cloned(),
        facts.block_of(*primary_store).cloned(),
        facts.block_of(handler[3]).cloned(),
        facts.block_of(*rethrow).cloned(),
    )
    else {
        return Ok(None);
    };
    // With the guarded-throw tail the update arm branches once more: the throw block ends in an
    // `athrow` no exception row covers, so its own effect is the copy's completion there.
    let (update_exits, handler_update_exits) = (
        match (&normal_throw_block, &return_block) {
            (Some(throw), return_block) => {
                BTreeSet::from([(*throw).clone(), (*return_block).clone()])
            }
            (None, return_block) => BTreeSet::from([(*return_block).clone()]),
        },
        match (&handler_throw_block, &rethrow_block) {
            (Some(throw), rethrow_block) => {
                BTreeSet::from([(*throw).clone(), (*rethrow_block).clone()])
            }
            (None, rethrow_block) => BTreeSet::from([(*rethrow_block).clone()]),
        },
    );
    let owned = facts.blocks_in((start, facts.span_end(*rethrow)));
    if owned.len() != facts.canonical.blocks().len()
        || protected.is_empty()
        || facts
            .view
            .successor_ids(current)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([update_block.clone(), return_block.clone()])
        || facts
            .view
            .successor_ids(&update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != update_exits
        || facts
            .view
            .successor_ids(&handler_entry)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != BTreeSet::from([handler_update_block.clone(), rethrow_block.clone()])
        || facts
            .view
            .successor_ids(&handler_update_block)
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            != handler_update_exits
        || normal_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || handler_throw_block
            .as_ref()
            .is_some_and(|throw| !facts.view.successor_ids(throw).is_empty())
        || !facts.view.successor_ids(&return_block).is_empty()
        || !facts.view.successor_ids(&rethrow_block).is_empty()
    {
        return Ok(None);
    }
    for bci in facts.bcis((start, facts.span_end(*rethrow))) {
        facts.charge(bci)?;
        let expected: Vec<u32> = if body_start <= bci && bci < cleanup_start {
            vec![body_row.ordinal]
        } else if bci == handler_start {
            vec![self_row.ordinal]
        } else {
            Vec::new()
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (body_start <= bci
                && bci < cleanup_start
                && facts.op(bci) == Some(&Operation::Return))
        {
            return Ok(None);
        }
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_handler = handler_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } => {
                    edge.to() == &handler_entry
                        && ((protected.contains(block.id()) && handler_ordinal == body_row.ordinal)
                            || (block.id() == &handler_entry
                                && handler_ordinal == self_row.ordinal))
                }
                CanonicalEdgeKind::Normal if block.id() == current => {
                    edge.to() == &update_block || edge.to() == &return_block
                }
                CanonicalEdgeKind::Normal if block.id() == &update_block => {
                    edge.to() == &return_block
                        || normal_throw_block
                            .as_ref()
                            .is_some_and(|throw| edge.to() == throw)
                }
                CanonicalEdgeKind::Normal if from_handler => {
                    handler_blocks.contains(edge.to()) || edge.to() == &rethrow_block
                }
                CanonicalEdgeKind::Return { .. } => block.id() == &return_block,
                _ => false,
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let origins = facts.bcis((start, facts.span_end(*rethrow)));
    Ok(Some(Plan {
        shape: Shape::LocalNullConditionalFinally {
            row_ordinal: body_row.ordinal,
            slot,
            normal_cleanup: (cleanup_start, *return_load),
            handler_cleanup: (handler[1], *primary_load),
            saved_return: (save_store, *normal_return),
        },
        lead: (start, body_start),
        body: (body_start, cleanup_start),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// The first and last instructions of a cleanup. The caller separately proves the three
/// effects identical; this only finds the return/throw after each copy.
fn shared_cleanup_span(facts: &Facts<'_>, start: u32) -> Option<(u32, u32)> {
    match facts.op(start)? {
        Operation::Invoke(_) => Some((start, start)),
        Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            descriptor,
            ..
        } if descriptor.0.as_slice() == b"I" => {
            let push = facts.next_bci(start)?;
            let add = facts.next_bci(push)?;
            let write = facts.next_bci(add)?;
            matches!(
                facts.op(push),
                Some(Operation::Push(crate::facts::ConstantValue::Int(_)))
            )
            .then_some(())?;
            (facts.op(add)
                == Some(&Operation::Arithmetic {
                    op: crate::facts::ArithmeticOp::Add,
                }))
            .then_some(())?;
            matches!(facts.op(write), Some(Operation::Field { access: crate::facts::FieldAccess::Write, is_static: true, descriptor, .. }) if descriptor.0.as_slice() == b"I")
                .then_some((start, write))
        }
        _ => None,
    }
}

fn shared_cleanup_copies(
    facts: &mut Facts<'_>,
    copies: [(u32, u32); 3],
) -> Result<bool, StopReason> {
    let first = facts.op(copies[0].0);
    if let Some(Operation::Invoke(target)) = first {
        return Ok(target.kind() == InvokeKind::Static
            && target.descriptor() == "()V"
            && copies.iter().all(|&(start, last)| {
                start == last
                    && facts.op(start) == first
                    && facts.step(start).is_some_and(|step| {
                        stack_operands(step.instruction).is_empty()
                            && !step
                                .instruction
                                .writes()
                                .iter()
                                .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
                    })
            }));
    }
    let Some(read) = first.cloned() else {
        return Ok(false);
    };
    let mut constant = None;
    for &(start, last) in &copies {
        let Some(push) = facts.next_bci(start) else {
            return Ok(false);
        };
        let Some(add) = facts.next_bci(push) else {
            return Ok(false);
        };
        let Some(write) = facts.next_bci(add) else {
            return Ok(false);
        };
        let Some(Operation::Push(crate::facts::ConstantValue::Int(value))) = facts.op(push) else {
            return Ok(false);
        };
        if write != last
            || facts.op(start) != Some(&read)
            || constant.is_some_and(|prior| prior != *value)
            || facts.op(add)
                != Some(&Operation::Arithmetic {
                    op: crate::facts::ArithmeticOp::Add,
                })
            || facts
                .step(add)
                .is_none_or(|step| step.instruction.opcode() != 0x60)
        {
            return Ok(false);
        }
        constant = Some(*value);
        let Some(Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: true,
            descriptor,
            ..
        }) = facts.op(start)
        else {
            return Ok(false);
        };
        if descriptor.0.as_slice() != b"I"
            || facts.op(write)
                != Some(&Operation::Field {
                    access: crate::facts::FieldAccess::Write,
                    is_static: true,
                    owner: match &read {
                        Operation::Field { owner, .. } => owner.clone(),
                        _ => return Ok(false),
                    },
                    name: match &read {
                        Operation::Field { name, .. } => name.clone(),
                        _ => return Ok(false),
                    },
                    descriptor: JvmBytes::from_unicode("I"),
                })
        {
            return Ok(false);
        }
        for (producer, consumer) in [(start, add), (push, add), (add, write)] {
            let (Some(produced), Some(consumed)) = (facts.step(producer), facts.step(consumer))
            else {
                return Ok(false);
            };
            let outputs: Vec<_> = produced
                .instruction
                .writes()
                .iter()
                .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
                .collect();
            if outputs.len() != 1
                || stack_operands(consumed.instruction)
                    .iter()
                    .filter(|(_, value)| facts.same(outputs[0].1, *value))
                    .count()
                    != 1
            {
                return Ok(false);
            }
            let mut consumers = 0;
            for bci in facts.order.clone() {
                facts.charge(bci)?;
                if let Some(step) = facts.step(bci) {
                    consumers += stack_operands(step.instruction)
                        .iter()
                        .filter(|(_, value)| facts.same(outputs[0].1, *value))
                        .count();
                }
            }
            if consumers != 1 {
                return Ok(false);
            }
        }
        if stack_operands(facts.step(add).unwrap().instruction).len() != 2
            || stack_operands(facts.step(write).unwrap().instruction).len() != 1
            || !facts.step(start).unwrap().instruction.reads().is_empty()
            || !facts.step(push).unwrap().instruction.reads().is_empty()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The exact Java 8 empty-catch lowering has two *same-range* rows. Its catch store is only
/// the parameter binding; all three cleanup calls are outside both rows. Prove the entire
/// method shape so no edge can enter a hidden copy or skip the one shared return.
pub(super) fn prove_empty_catch_call_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [named, any] = facts.handlers else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        named_store,
        catch_copy,
        catch_jump,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        returns,
    ] = facts.order.as_slice()
    else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        named_store,
        catch_copy,
        catch_jump,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        returns,
    ] = [
        *body,
        *normal,
        *normal_jump,
        *named_store,
        *catch_copy,
        *catch_jump,
        *primary_store,
        *primary_copy,
        *primary_load,
        *rethrow,
        *returns,
    ];
    if body != 0
        || current.bci() != body
        || named.ordinal + 1 != any.ordinal
        || named.catch_type_index.is_none()
        || any.catch_type_index.is_some()
        || (named.start_bci, named.end_bci) != (body, normal)
        || (any.start_bci, any.end_bci) != (body, normal)
        || named.handler_bci != named_store
        || any.handler_bci != primary_store
        || !matches!(facts.op(body), Some(Operation::Invoke(call))
            if call.kind() == InvokeKind::Static && call.descriptor() == "()V")
        || facts.op(normal_jump) != Some(&Operation::Transfer)
        || facts.op(catch_jump) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.op(returns) != Some(&Operation::Return)
        || !facts
            .step(returns)
            .is_some_and(|step| step.instruction.reads().is_empty())
        || !matches!(facts.op(named_store), Some(Operation::Store { .. }))
        || !matches!(facts.op(primary_store), Some(Operation::Store { .. }))
        || !handler_binding(facts, named_store)
        || !handler_binding(facts, primary_store)
        || !shared_cleanup_copies(
            facts,
            [
                (normal, normal),
                (catch_copy, catch_copy),
                (primary_copy, primary_copy),
            ],
        )?
    {
        return Ok(None);
    }
    // The body and each copy consume no argument or receiver and leave no operand stack value.
    for bci in [body, normal, catch_copy, primary_copy] {
        facts.charge(bci)?;
        let Some(step) = facts.step(bci) else {
            return Ok(None);
        };
        if !stack_operands(step.instruction).is_empty()
            || step
                .instruction
                .writes()
                .iter()
                .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
        {
            return Ok(None);
        }
    }
    // Exact physical coverage: the only protected instruction is the body call.
    for bci in facts.order.clone() {
        facts.charge(bci)?;
        let expected = if bci == body {
            &[named.ordinal, any.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
    }
    let (Some(body_block), Some(named_block), Some(primary_block), Some(join)) = (
        facts.block_at(body),
        facts.row_handler(named),
        facts.row_handler(any),
        facts.block_at(returns),
    ) else {
        return Ok(None);
    };
    if body_block != *current
        || named_block.bci() != named_store
        || primary_block.bci() != primary_store
        || [
            (&body_block, &[body, normal, normal_jump][..]),
            (&named_block, &[named_store, catch_copy, catch_jump]),
            (
                &primary_block,
                &[primary_store, primary_copy, primary_load, rethrow],
            ),
            (&join, &[returns]),
        ]
        .iter()
        .any(|(block, expected)| {
            facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .collect::<Vec<_>>()
                != *expected
        })
        || facts.canonical.blocks().len() != 4
        || facts.view.successor_ids(&body_block) != [join.clone()]
        || facts.view.successor_ids(&named_block) != [join.clone()]
        || !facts.view.successor_ids(&primary_block).is_empty()
        || !facts.view.successor_ids(&join).is_empty()
    {
        return Ok(None);
    }
    let Some(join_node) = facts.view.index_of(&join) else {
        return Ok(None);
    };
    if facts.view.predecessors(join_node).len() != 2 {
        return Ok(None);
    }
    // The named parameter has no instruction consumer. The catch-all slot feeds only the
    // load, and the load's stack value feeds only athrow, preserving the incoming Throwable.
    let (Some(named_step), Some(saved), Some(loaded), Some(thrown)) = (
        facts.step(named_store),
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    let Some((_, named_value)) = named_step
        .instruction
        .writes()
        .iter()
        .find(|(slot, _)| matches!(slot, Slot::Local(_)))
    else {
        return Ok(None);
    };
    if facts
        .order
        .iter()
        .copied()
        .filter(|bci| *bci != named_store)
        .any(|bci| {
            facts.step(bci).is_some_and(|step| {
                step.instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*read, *named_value))
            })
        })
    {
        return Ok(None);
    }
    if !matches!((facts.op(primary_store), facts.op(primary_load)),
        (Some(Operation::Store { slot: stored }), Some(Operation::Load { slot: loaded })) if stored == loaded)
        || !saved.instruction.writes().iter().any(|(_, written)| {
            loaded
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
        || !loaded.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(thrown.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(thrown.instruction).len() != 1
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                edge.from() == &body_block
                    && ((handler_ordinal == named.ordinal && edge.to() == &named_block)
                        || (handler_ordinal == any.ordinal && edge.to() == &primary_block))
            }
            CanonicalEdgeKind::Normal => {
                (edge.from() == &body_block && edge.to() == &join)
                    || (edge.from() == &named_block && edge.to() == &join)
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    Ok(Some(Plan {
        shape: Shape::EmptyCatchCallFinally {
            rows: [named.ordinal, any.ordinal],
            cleanup_target: match facts.op(normal) {
                Some(Operation::Invoke(target)) => target.clone(),
                _ => unreachable!(),
            },
            catch_handler: named_block,
            catch_type: named.catch_type_index.unwrap(),
            catch_parameter: match facts.op(named_store) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
            cleanup: [normal, catch_copy, primary_copy].map(|bci| (bci, facts.span_end(bci))),
            transfers: [normal_jump, catch_jump],
        },
        lead: (body, body),
        body: (body, normal),
        owned: vec![body_block, facts.row_handler(named).unwrap(), primary_block],
        join: Some(join),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.order.clone(),
    }))
}

/// The declarations whose `throws` clause this certificate reads for a catch's reachability,
/// transcribed with `javap -v` from Corretto 1.8.0_432's `rt.jar`: `OutputStream.close()` and
/// `FileOutputStream.close()` each carry `throws java.io.IOException` in its `Exceptions`
/// attribute, and `File.delete()` carries none. A row is the class the generated source
/// declares for a call's receiver, the member and its descriptor, and the checked exception
/// that declaration states. These two are the receiver declarations the shape's evidence
/// exercises — a parameter of the base class, and a stream the lead constructs — so the set
/// stays closed until another declaration is admitted with its own recompilation evidence.
const CLOSE_CONTRACTS: &[(&[u8], &str, &str, &[u8])] = &[
    (
        b"java/io/OutputStream",
        "close",
        "()V",
        b"java/io/IOException",
    ),
    (
        b"java/io/FileOutputStream",
        "close",
        "()V",
        b"java/io/IOException",
    ),
];

/// The nested cleanup `finally`: javac's four-row lowering of
/// `try { body } finally { try { cleanup } catch (T e) { } }`. The outer `finally` copies its
/// block onto the normal path and into a catch-all handler that rethrows, and the inner `try`
/// copies its own row beside each copy — so the table holds two typed rows with one catch
/// identity, the outer catch-all over the body and the normal copy, and a catch-all over the
/// handler's own binding store.
///
/// No coordinate is read. The rows are identified by their ranges and handlers; the two copies
/// are proved one statement sequence through their operations, stack producers and SSA values
/// ([`nested_cleanup_copies`]); each named handler binds its exception and does nothing; the
/// catch-all rethrows the value it bound; and every instruction, effect, throw site and edge of
/// the method is censused against the four rows before a copy is folded away.
pub(super) fn prove_nested_cleanup_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
    pool: &[CpEntryFacts],
) -> Result<Option<Plan>, StopReason> {
    let [first, second, third, fourth] = facts.handlers else {
        return Ok(None);
    };
    // The row roles are read first and cost nothing: a four-row method that is not this shape
    // is refused before a single fact is charged, and every instruction read below is charged
    // where it is read.
    let typed = [first, second, third, fourth]
        .into_iter()
        .filter(|row| row.catch_type_index.is_some())
        .collect::<Vec<_>>();
    let catches = [first, second, third, fourth]
        .into_iter()
        .filter(|row| row.catch_type_index.is_none())
        .collect::<Vec<_>>();
    let [named_a, named_b] = typed.as_slice() else {
        return Ok(None);
    };
    let [any_a, any_b] = catches.as_slice() else {
        return Ok(None);
    };
    // The two catch-all rows: one protects the body and the normal copy and ends before its
    // handler; the other starts at that same handler and protects only its binding store.
    let (body_row, self_row) = match (
        any_a.start_bci == any_a.handler_bci,
        any_b.start_bci == any_b.handler_bci,
    ) {
        (false, true) => (*any_a, *any_b),
        (true, false) => (*any_b, *any_a),
        _ => return Ok(None),
    };
    let (Some(outer_handler), Some(self_handler)) =
        (facts.row_handler(body_row), facts.row_handler(self_row))
    else {
        return Ok(None);
    };
    if outer_handler != self_handler
        || outer_handler.bci() != body_row.handler_bci
        || current.bci() > body_row.start_bci
        || body_row.start_bci >= body_row.end_bci
        || body_row.end_bci >= body_row.handler_bci
    {
        return Ok(None);
    }
    // The two typed rows name one class, and the normal copy's row begins exactly where the
    // body's row ends.
    if named_a.catch_type_index != named_b.catch_type_index {
        return Ok(None);
    }
    let Some(catch_type) = named_a.catch_type_index else {
        return Ok(None);
    };
    let (normal_row, exceptional_row) =
        if named_a.start_bci == body_row.end_bci && named_b.start_bci != body_row.end_bci {
            (*named_a, *named_b)
        } else if named_b.start_bci == body_row.end_bci && named_a.start_bci != body_row.end_bci {
            (*named_b, *named_a)
        } else {
            return Ok(None);
        };
    let (Some(normal_handler), Some(exceptional_handler)) = (
        facts.row_handler(normal_row),
        facts.row_handler(exceptional_row),
    ) else {
        return Ok(None);
    };
    if normal_handler == exceptional_handler
        || normal_handler == outer_handler
        || exceptional_handler == outer_handler
        || normal_handler.bci() != normal_row.handler_bci
        || exceptional_handler.bci() != exceptional_row.handler_bci
    {
        return Ok(None);
    }
    // The outer handler: its binding store, the exceptional copy, and one transfer to the rethrow
    // of the value it bound. The block is bounded before it is read, and each instruction is
    // charged as it is.
    let [binding, outer_rest @ ..] = facts.in_block(&outer_handler) else {
        return Ok(None);
    };
    if outer_rest.len() > 33 {
        return Ok(None);
    }
    for step in facts.in_block(&outer_handler) {
        facts.charge(step.bci())?;
    }
    let binding_bci = binding.bci();
    let Some(binding_end) = facts.next_bci(binding_bci) else {
        return Ok(None);
    };
    if !matches!(facts.op(binding_bci), Some(Operation::Store { .. }))
        || !handler_binding(facts, binding_bci)
        || self_row.start_bci != binding_bci
        || self_row.end_bci != binding_end
    {
        return Ok(None);
    }
    let Some((outer_transfer, exceptional_copy_steps)) = outer_rest.split_last() else {
        return Ok(None);
    };
    if facts.op(outer_transfer.bci()) != Some(&Operation::Transfer)
        || exceptional_copy_steps.is_empty()
        || exceptional_row.start_bci != binding_end
        || exceptional_row.end_bci != outer_transfer.bci()
    {
        return Ok(None);
    }
    let successors = facts.view.successor_ids(&outer_handler);
    let [rethrow_block] = successors.as_slice() else {
        return Ok(None);
    };
    let [rethrow_load, rethrow_throw] = facts.in_block(rethrow_block) else {
        return Ok(None);
    };
    facts.charge(rethrow_load.bci())?;
    facts.charge(rethrow_throw.bci())?;
    if !caught_value_rethrown(facts, binding_bci, rethrow_load.bci(), rethrow_throw.bci())
        || !facts.view.successor_ids(rethrow_block).is_empty()
    {
        return Ok(None);
    }
    // The lead, the body and the normal copy share this block, which ends in one transfer to
    // the statement's continuation. Only the copy and the transfer are read here — the lead and
    // the body are the builder's ranges — and they are bounded before they are charged.
    let steps = facts.in_block(current);
    let body_at = steps.partition_point(|step| step.bci() < body_row.start_bci);
    let copy_at = steps.partition_point(|step| step.bci() < normal_row.start_bci);
    let after_copy = steps.partition_point(|step| step.bci() < normal_row.end_bci);
    let Some(transfer) = steps.get(after_copy) else {
        return Ok(None);
    };
    if after_copy - copy_at > 32 {
        return Ok(None);
    }
    for step in &steps[copy_at..=after_copy] {
        facts.charge(step.bci())?;
    }
    if steps.get(body_at).map(|step| step.bci()) != Some(body_row.start_bci)
        || steps.get(copy_at).map(|step| step.bci()) != Some(normal_row.start_bci)
        || after_copy == copy_at
        || after_copy + 1 != steps.len()
        || facts.op(transfer.bci()) != Some(&Operation::Transfer)
    {
        return Ok(None);
    }
    let successors = facts.view.successor_ids(current);
    let [join] = successors.as_slice() else {
        return Ok(None);
    };
    let (Some(catch_parameter), Some(_)) = (
        empty_named_catch(facts, &normal_handler, join)?,
        empty_named_catch(facts, &exceptional_handler, rethrow_block)?,
    ) else {
        return Ok(None);
    };
    let normal_copy: Vec<u32> = steps[copy_at..after_copy]
        .iter()
        .map(|step| step.bci())
        .collect();
    let exceptional_copy: Vec<u32> = exceptional_copy_steps
        .iter()
        .map(|step| step.bci())
        .collect();
    if !nested_cleanup_copies(
        facts,
        &normal_copy,
        &exceptional_copy,
        (current.bci(), body_row.start_bci),
    ) || !catch_reaches(facts, pool, catch_type, &normal_copy)?
    {
        return Ok(None);
    }
    // Every instruction is covered by exactly the rows its range states, the effect analysis
    // hands every throwing instruction exactly those handlers, and the canonical throw sites are
    // precisely the throwing instructions. The effect table is indexed once, each of its entries
    // charged, and the census below reads it by position.
    let protected = [body_row, normal_row, exceptional_row, self_row];
    let covering = |bci: u32| -> Vec<u32> {
        protected
            .iter()
            .filter(|row| row.start_bci <= bci && bci < row.end_bci)
            .map(|row| row.ordinal)
            .collect()
    };
    let effects = facts.ssa.effects().instructions();
    let mut effect_at = BTreeMap::new();
    for (position, effect) in effects.iter().enumerate() {
        facts.charge(effect.bci())?;
        effect_at.insert(effect.bci(), position);
    }
    let mut throwing = BTreeSet::new();
    for bci in facts.order.clone() {
        let expected = covering(bci);
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
        let Some(effect) = effect_at.get(&bci).map(|&position| &effects[position]) else {
            return Ok(None);
        };
        if (effect.may_throw() && effect.handlers() != expected.as_slice())
            || (!effect.may_throw() && !effect.handlers().is_empty())
        {
            return Ok(None);
        }
        if effect.may_throw() {
            throwing.insert(bci);
        }
    }
    let mut sites = BTreeSet::new();
    for site in facts.canonical.throw_sites() {
        facts.charge(site.bci())?;
        let expected = covering(site.bci());
        if site.handlers() != expected.as_slice()
            || facts.block_of(site.bci()) != Some(site.block())
            || !sites.insert(site.bci())
        {
            return Ok(None);
        }
    }
    if sites != throwing {
        return Ok(None);
    }
    // The statement owns its entry block, the three handlers and the rethrow; the four normal
    // transfers out of them are exactly the ones stated, nothing else enters an owned block,
    // and every exception edge is a row's own, from a block it covers to its handler.
    let owned = [
        current.clone(),
        normal_handler.clone(),
        outer_handler.clone(),
        exceptional_handler.clone(),
        rethrow_block.clone(),
    ];
    if owned.iter().collect::<BTreeSet<_>>().len() != owned.len() || owned.contains(join) {
        return Ok(None);
    }
    let mut observed_normal = BTreeSet::new();
    let mut observed_exception = BTreeSet::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        match edge.kind() {
            CanonicalEdgeKind::Normal => {
                if owned.contains(edge.from()) {
                    observed_normal.insert((edge.from().clone(), edge.to().clone()));
                } else if owned.contains(edge.to()) {
                    return Ok(None);
                }
            }
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                observed_exception.insert((
                    edge.from().clone(),
                    handler_ordinal,
                    edge.to().clone(),
                ));
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => return Ok(None),
        }
    }
    let expected_normal = [
        (current.clone(), join.clone()),
        (normal_handler.clone(), join.clone()),
        (outer_handler.clone(), rethrow_block.clone()),
        (exceptional_handler.clone(), rethrow_block.clone()),
    ]
    .into_iter()
    .collect::<BTreeSet<_>>();
    if observed_normal != expected_normal {
        return Ok(None);
    }
    let mut expected_exception = BTreeSet::new();
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for row in protected {
            if !facts
                .in_block(block.id())
                .iter()
                .any(|step| row.start_bci <= step.bci() && step.bci() < row.end_bci)
            {
                continue;
            }
            let Some(handler) = facts.row_handler(row) else {
                return Ok(None);
            };
            expected_exception.insert((block.id().clone(), row.ordinal, handler));
        }
    }
    if observed_exception != expected_exception {
        return Ok(None);
    }
    // Every block of the method is either owned or follows the rethrow, and every instruction of
    // an owned block is one of the statement's own pieces.
    let statement_end = facts.end_of(rethrow_block);
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        if !owned.contains(block.id()) && block.id().bci() < statement_end {
            return Ok(None);
        }
    }
    let pieces = [
        (current.bci(), body_row.start_bci),
        (body_row.start_bci, body_row.end_bci),
        (normal_row.start_bci, normal_row.end_bci),
        (transfer.bci(), facts.span_end(transfer.bci())),
        (normal_handler.bci(), facts.end_of(&normal_handler)),
        (outer_handler.bci(), facts.end_of(&outer_handler)),
        (
            exceptional_handler.bci(),
            facts.end_of(&exceptional_handler),
        ),
        (rethrow_block.bci(), statement_end),
    ];
    for block in &owned {
        facts.charge(block.bci())?;
        if facts.in_block(block).iter().any(|step| {
            !pieces
                .iter()
                .any(|piece| piece.0 <= step.bci() && step.bci() < piece.1)
        }) {
            return Ok(None);
        }
    }
    let mut owned = owned.to_vec();
    owned.sort_by_key(CanonicalBlockId::bci);
    let facts_read = owned
        .iter()
        .flat_map(|block| facts.in_block(block).iter().map(|step| step.bci()))
        .collect();
    Ok(Some(Plan {
        shape: Shape::NestedCleanupFinally {
            rows: [
                normal_row.ordinal,
                body_row.ordinal,
                exceptional_row.ordinal,
                self_row.ordinal,
            ],
            catch_type,
            normal_handler,
            catch_parameter,
            cleanup: (normal_row.start_bci, normal_row.end_bci),
        },
        lead: (current.bci(), body_row.start_bci),
        body: (body_row.start_bci, body_row.end_bci),
        owned,
        join: Some(join.clone()),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    }))
}

/// A named catch that binds its exception and does nothing more: the handler block is the
/// binding store and at most one transfer, nothing reads the bound value, and the block's one
/// normal successor is `next`. The slot the binding fills is the clause's parameter.
fn empty_named_catch(
    facts: &mut Facts<'_>,
    handler: &CanonicalBlockId,
    next: &CanonicalBlockId,
) -> Result<Option<u16>, StopReason> {
    let [binding, rest @ ..] = facts.in_block(handler) else {
        return Ok(None);
    };
    for step in facts.in_block(handler) {
        facts.charge(step.bci())?;
    }
    let Some(Operation::Store { slot }) = facts.op(binding.bci()) else {
        return Ok(None);
    };
    let successors = facts.view.successor_ids(handler);
    let [successor] = successors.as_slice() else {
        return Ok(None);
    };
    if !handler_binding(facts, binding.bci())
        || rest.len() > 1
        || rest
            .iter()
            .any(|step| facts.op(step.bci()) != Some(&Operation::Transfer))
        || successor != next
    {
        return Ok(None);
    }
    let Some((_, bound)) = binding
        .writes()
        .iter()
        .find(|(written, _)| *written == Slot::Local(*slot))
    else {
        return Ok(None);
    };
    Ok(facts
        .ssa
        .value(facts.resolve(*bound))
        .uses()
        .is_empty()
        .then_some(*slot))
}

/// The two cleanup copies of the nested cleanup `finally`, read as one statement sequence. Both
/// copies state the same operation at every position — a constant push, a local read, a field
/// access, an invocation or the `pop` that discards a call's result — every stack operand of an
/// instruction is the value the same earlier instruction of the same copy wrote, and every value
/// a copy produces has its one reader inside the copy: the receiver and arguments of each call,
/// the discarded results and the order of the effects are therefore the same in both. Each local
/// read is, in both copies, one SSA value a store of the lead wrote into that slot or a
/// parameter the entry hands in, so the statement presents one local for both copies' reads.
fn nested_cleanup_copies(
    facts: &Facts<'_>,
    normal: &[u32],
    exceptional: &[u32],
    lead: (u32, u32),
) -> bool {
    let producers = |step: &SsaInstruction, copy: &[u32], index: usize| -> Option<Vec<usize>> {
        stack_operands(step)
            .iter()
            .map(|(_, read)| {
                (0..index).rev().find_map(|earlier| {
                    facts
                        .step(copy[earlier])?
                        .instruction
                        .writes()
                        .iter()
                        .any(|(slot, written)| {
                            matches!(slot, Slot::Stack(_)) && facts.same(*written, *read)
                        })
                        .then_some(earlier)
                })
            })
            .collect()
    };
    if normal.is_empty() || normal.len() > 32 || normal.len() != exceptional.len() {
        return false;
    }
    let mut calls = 0;
    for (index, (normal_bci, exceptional_bci)) in normal.iter().zip(exceptional).enumerate() {
        let (Some(first), Some(second)) = (facts.step(*normal_bci), facts.step(*exceptional_bci))
        else {
            return false;
        };
        let Some(operation) = facts.op(*normal_bci) else {
            return false;
        };
        if facts.op(*exceptional_bci) != Some(operation) {
            return false;
        }
        match operation {
            Operation::Push(_) | Operation::Load { .. } | Operation::Field { .. } => {}
            Operation::Invoke(_) => calls += 1,
            Operation::Other if first.instruction.opcode() == 0x57 => {}
            _ => return false,
        }
        let (Some(first_producers), Some(second_producers)) = (
            producers(first.instruction, normal, index),
            producers(second.instruction, exceptional, index),
        ) else {
            return false;
        };
        if first_producers != second_producers {
            return false;
        }
        if let Operation::Load { slot } = operation {
            let read = |step: Step<'_>| {
                step.instruction
                    .reads()
                    .iter()
                    .find(|(written, _)| *written == Slot::Local(*slot))
                    .map(|(_, value)| *value)
            };
            let (Some(first_value), Some(second_value)) = (read(first), read(second)) else {
                return false;
            };
            if !facts.same(first_value, second_value) {
                return false;
            }
            let lead_store = match facts.ssa.value(facts.resolve(first_value)).def() {
                Definition::Entry { slot: entry, .. } => *entry == Slot::Local(*slot),
                Definition::Instruction { bci, .. } => {
                    lead.0 <= *bci
                        && *bci < lead.1
                        && matches!(facts.op(*bci), Some(Operation::Store { slot: stored }) if *stored == *slot)
                }
                Definition::Phi { .. } | Definition::Caught { .. } => false,
            };
            if !lead_store {
                return false;
            }
        }
    }
    if calls == 0 {
        return false;
    }
    for copy in [normal, exceptional] {
        for bci in copy {
            for (slot, written) in facts
                .step(*bci)
                .into_iter()
                .flat_map(|step| step.instruction.writes())
            {
                if !matches!(slot, Slot::Stack(_)) {
                    continue;
                }
                let uses = facts.ssa.value(facts.resolve(*written)).uses();
                if uses.len() != 1 || uses[0].bci().is_none_or(|site| !copy.contains(&site)) {
                    return false;
                }
            }
        }
    }
    true
}

/// Whether Java lets the source write the `catch` the two typed rows name around the cleanup
/// copies (JLS 11.2.3). `Exception`, `Throwable` and every unchecked class may be caught around
/// any body. A checked class may be caught only when the body can throw it, and the one evidence
/// this certificate holds for that is a call whose receiver the generated source declares at a
/// class of [`CLOSE_CONTRACTS`]: the declaration that call selects states the caught class.
fn catch_reaches(
    facts: &mut Facts<'_>,
    pool: &[CpEntryFacts],
    catch_type: u16,
    copy: &[u32],
) -> Result<bool, StopReason> {
    let Ok(caught) = cp_class_name(pool, catch_type) else {
        return Ok(false);
    };
    let Some(spelled) = crate::names::source_class_name(&caught) else {
        return Ok(false);
    };
    let unchecked =
        matches!(
            spelled.as_str(),
            "java.lang.Exception"
                | "java.lang.Throwable"
                | "java.lang.RuntimeException"
                | "java.lang.Error"
        ) || crate::assignability::java_lang_throwable_widens(
            &spelled,
            "java.lang.RuntimeException",
        ) || crate::assignability::java_lang_throwable_widens(&spelled, "java.lang.Error");
    if unchecked {
        return Ok(true);
    }
    for bci in copy {
        let Some(Operation::Invoke(target)) = facts.op(*bci) else {
            continue;
        };
        let Some(receiver) = facts.step(*bci).and_then(|step| {
            stack_operands(step.instruction)
                .first()
                .map(|(_, value)| *value)
        }) else {
            continue;
        };
        let Some(class) = declared_receiver(facts, receiver)? else {
            continue;
        };
        if CLOSE_CONTRACTS
            .iter()
            .any(|(owner, name, descriptor, declared)| {
                *declared == caught.0.as_slice()
                    && target.name() == *name
                    && target.descriptor() == *descriptor
                    && class == *owner
            })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The class the generated source declares for one call's receiver, when the receiver is a
/// local the method reads back: a parameter's own declared type, or the type of the one value
/// the method stored into that slot — the two locals whose declaration is that one value's own
/// type. The frame pass spells a parameter's type as the descriptor the method declares
/// (`Ljava/io/OutputStream;`) and a stored value's as its class operand's internal name; the
/// class is read from either spelling, and nothing else is normalized. A contract row may name
/// exactly this class, so the member the source resolves is one this class declares itself:
/// never a subclass override's narrower `throws`, and never an inherited declaration this
/// certificate would have to look up. Any other receiver — `this`, a field's value, a call's
/// result, a construction, a slot the method writes more than once — states no declaration
/// here.
fn declared_receiver<'a>(
    facts: &mut Facts<'a>,
    receiver: ValueId,
) -> Result<Option<&'a [u8]>, StopReason> {
    let value = facts.ssa.value(facts.resolve(receiver));
    let jarde_jvm::method_ir::Value::Ref(jarde_jvm::method_ir::RefType::Named { name, .. }) =
        value.ty()
    else {
        return Ok(None);
    };
    let Definition::Instruction { bci: load, .. } = value.def() else {
        return Ok(None);
    };
    let Some(Operation::Load { slot }) = facts.op(*load) else {
        return Ok(None);
    };
    let Some((_, local)) = facts.step(*load).and_then(|step| {
        step.instruction
            .reads()
            .iter()
            .find(|(written, _)| *written == Slot::Local(*slot))
    }) else {
        return Ok(None);
    };
    match facts.ssa.value(facts.resolve(*local)).def() {
        Definition::Entry { .. } => {}
        Definition::Instruction { bci, .. } => {
            if !matches!(facts.op(*bci), Some(Operation::Store { slot: stored }) if *stored == *slot)
            {
                return Ok(None);
            }
            let mut stores = 0;
            for other in facts.order.clone() {
                facts.charge(other)?;
                if matches!(facts.op(other), Some(Operation::Store { slot: stored }) if *stored == *slot)
                {
                    stores += 1;
                }
            }
            if stores != 1 {
                return Ok(None);
            }
        }
        Definition::Phi { .. } | Definition::Caught { .. } => return Ok(None),
    }
    Ok(Some(match name.as_slice() {
        [b'L', class @ .., b';'] => class,
        _ => name.as_slice(),
    }))
}

/// This certificate owns the complete fixed Test17 lowering. Every instruction is assigned
/// once, including the second catch's saved return and its separately protected prefix.
pub(super) fn prove_two_catch_return_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [first, second, any_body, any_second] = facts.handlers else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        first_store,
        first_copy,
        first_jump,
        second_store,
        one,
        save,
        second_copy,
        load,
        early_return,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        zero,
        common_return,
    ] = facts.order.as_slice()
    else {
        return Ok(None);
    };
    let [
        body,
        normal,
        normal_jump,
        first_store,
        first_copy,
        first_jump,
        second_store,
        one,
        save,
        second_copy,
        load,
        early_return,
        primary_store,
        primary_copy,
        primary_load,
        rethrow,
        zero,
        common_return,
    ] = [
        *body,
        *normal,
        *normal_jump,
        *first_store,
        *first_copy,
        *first_jump,
        *second_store,
        *one,
        *save,
        *second_copy,
        *load,
        *early_return,
        *primary_store,
        *primary_copy,
        *primary_load,
        *rethrow,
        *zero,
        *common_return,
    ];
    if body != 0
        || current.bci() != body
        || first.ordinal + 1 != second.ordinal
        || second.ordinal + 1 != any_body.ordinal
        || any_body.ordinal + 1 != any_second.ordinal
        || first.catch_type_index.is_none()
        || second.catch_type_index.is_none()
        || first.catch_type_index == second.catch_type_index
        || any_body.catch_type_index.is_some()
        || any_second.catch_type_index.is_some()
        || (first.start_bci, first.end_bci, first.handler_bci) != (body, normal, first_store)
        || (second.start_bci, second.end_bci, second.handler_bci) != (body, normal, second_store)
        || (any_body.start_bci, any_body.end_bci, any_body.handler_bci)
            != (body, normal, primary_store)
        || (
            any_second.start_bci,
            any_second.end_bci,
            any_second.handler_bci,
        ) != (second_store, second_copy, primary_store)
        || !matches!(facts.op(body), Some(Operation::Invoke(call)) if call.kind() == InvokeKind::Static && call.descriptor() == "()V")
        || !matches!(facts.op(normal), Some(Operation::Invoke(call)) if call.kind() == InvokeKind::Static && call.descriptor() == "()V")
        || ![first_copy, second_copy, primary_copy]
            .into_iter()
            .all(|at| facts.op(at) == facts.op(normal))
        || ![body, normal, first_copy, second_copy, primary_copy]
            .into_iter()
            .all(|at| {
                facts.step(at).is_some_and(|step| {
                    stack_operands(step.instruction).is_empty()
                        && step
                            .instruction
                            .writes()
                            .iter()
                            .all(|(slot, _)| !matches!(slot, Slot::Stack(_)))
                })
            })
        || facts.op(normal_jump) != Some(&Operation::Transfer)
        || facts.op(first_jump) != Some(&Operation::Transfer)
        || ![first_store, second_store, save, primary_store]
            .into_iter()
            .all(|at| matches!(facts.op(at), Some(Operation::Store { .. })))
        || ![load, primary_load]
            .into_iter()
            .all(|at| matches!(facts.op(at), Some(Operation::Load { .. })))
        || facts.op(early_return) != Some(&Operation::Return)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.op(common_return) != Some(&Operation::Return)
        || facts
            .step(one)
            .is_none_or(|step| step.instruction.opcode() != 0x04)
        || facts
            .step(zero)
            .is_none_or(|step| step.instruction.opcode() != 0x03)
        || !handler_binding(facts, first_store)
        || !handler_binding(facts, second_store)
        || !handler_binding(facts, primary_store)
    {
        return Ok(None);
    }

    for bci in facts.order.clone() {
        facts.charge(bci)?;
        let expected = if bci == body {
            &[first.ordinal, second.ordinal, any_body.ordinal][..]
        } else if (second_store..second_copy).contains(&bci) {
            &[any_second.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
    }
    let (Some(body_block), Some(first_block), Some(second_block), Some(primary_block), Some(join)) = (
        facts.block_at(body),
        facts.row_handler(first),
        facts.row_handler(second),
        facts.row_handler(any_body),
        facts.block_at(zero),
    ) else {
        return Ok(None);
    };
    if body_block != *current
        || facts.row_handler(any_second) != Some(primary_block.clone())
        || [
            (&body_block, &[body, normal, normal_jump][..]),
            (&first_block, &[first_store, first_copy, first_jump]),
            (
                &second_block,
                &[second_store, one, save, second_copy, load, early_return],
            ),
            (
                &primary_block,
                &[primary_store, primary_copy, primary_load, rethrow],
            ),
            (&join, &[zero, common_return]),
        ]
        .iter()
        .any(|(block, expected)| {
            facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .collect::<Vec<_>>()
                != *expected
        })
        || facts.canonical.blocks().len() != 5
        || facts.view.successor_ids(&body_block) != [join.clone()]
        || facts.view.successor_ids(&first_block) != [join.clone()]
        || !facts.view.successor_ids(&second_block).is_empty()
        || !facts.view.successor_ids(&primary_block).is_empty()
        || !facts.view.successor_ids(&join).is_empty()
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                (edge.from() == &body_block
                    && ((handler_ordinal == first.ordinal && edge.to() == &first_block)
                        || (handler_ordinal == second.ordinal && edge.to() == &second_block)
                        || (handler_ordinal == any_body.ordinal && edge.to() == &primary_block)))
                    || (edge.from() == &second_block
                        && handler_ordinal == any_second.ordinal
                        && edge.to() == &primary_block)
            }
            CanonicalEdgeKind::Normal => {
                (edge.from() == &body_block || edge.from() == &first_block) && edge.to() == &join
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    // Each named parameter is only a header binding. The saved constant and original
    // Throwable must reach their respective terminal instructions through the same SSA value.
    for store in [first_store, second_store] {
        let Some(step) = facts.step(store) else {
            return Ok(None);
        };
        let Some((_, value)) = step
            .instruction
            .writes()
            .iter()
            .find(|(slot, _)| matches!(slot, Slot::Local(_)))
        else {
            return Ok(None);
        };
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if bci != store
                && facts.step(bci).is_some_and(|step| {
                    step.instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*read, *value))
                })
            {
                return Ok(None);
            }
        }
    }
    let (Some(pushed), Some(saved_return), Some(reloaded_return), Some(returned)) = (
        facts.step(one),
        facts.step(save),
        facts.step(load),
        facts.step(early_return),
    ) else {
        return Ok(None);
    };
    if !matches!((facts.op(save), facts.op(load)),
        (Some(Operation::Store { slot: a }), Some(Operation::Load { slot: b })) if a == b)
        || !pushed.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(saved_return.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
        || !saved_return
            .instruction
            .writes()
            .iter()
            .any(|(slot, value)| {
                matches!(slot, Slot::Local(_))
                    && reloaded_return
                        .instruction
                        .reads()
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
            })
        || !reloaded_return
            .instruction
            .writes()
            .iter()
            .any(|(slot, value)| {
                matches!(slot, Slot::Stack(_))
                    && stack_operands(returned.instruction)
                        .iter()
                        .any(|(_, read)| facts.same(*value, *read))
            })
        || stack_operands(returned.instruction).len() != 1
    {
        return Ok(None);
    }
    let (Some(saved), Some(reloaded), Some(thrown)) = (
        facts.step(primary_store),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    if !matches!((facts.op(primary_store), facts.op(primary_load)),
        (Some(Operation::Store { slot: a }), Some(Operation::Load { slot: b })) if a == b)
        || !saved.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Local(_))
                && reloaded
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
        || !reloaded.instruction.writes().iter().any(|(slot, value)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(thrown.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*value, *read))
        })
        || stack_operands(thrown.instruction).len() != 1
        || !facts.step(zero).is_some_and(|step| {
            step.instruction.writes().iter().any(|(slot, value)| {
                matches!(slot, Slot::Stack(_))
                    && facts.step(common_return).is_some_and(|ret| {
                        stack_operands(ret.instruction)
                            .iter()
                            .any(|(_, read)| facts.same(*value, *read))
                    })
            })
        })
    {
        return Ok(None);
    }
    let catches = [
        (
            first_block.clone(),
            first.catch_type_index.unwrap(),
            match facts.op(first_store) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
        ),
        (
            second_block.clone(),
            second.catch_type_index.unwrap(),
            match facts.op(second_store) {
                Some(Operation::Store { slot }) => *slot,
                _ => unreachable!(),
            },
        ),
    ];
    Ok(Some(Plan {
        shape: Shape::TwoCatchReturnFinally {
            rows: [
                first.ordinal,
                second.ordinal,
                any_body.ordinal,
                any_second.ordinal,
            ],
            catches,
            cleanup: [normal, first_copy, second_copy, primary_copy]
                .map(|bci| (bci, facts.span_end(bci))),
            saved_return: (save, early_return),
        },
        lead: (body, body),
        body: (body, normal),
        owned: vec![body_block, first_block, second_block, primary_block],
        join: Some(join),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.order.clone(),
    }))
}

/// Javac's outer finally around an inner named catch has one normal copy after the entire
/// protected range and one handler copy. This certificate is separate from saved returns and
/// from the three-row shared-join layout: both rows, both copies, and the one continuation close
/// together before a region may claim any block.
pub(super) fn prove_nested_join_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [named, outer] = facts.handlers else {
        return Ok(None);
    };
    let start = current.bci();
    if named.ordinal + 1 != outer.ordinal
        || named.catch_type_index.is_none()
        || outer.catch_type_index.is_some()
        || named.start_bci != start
        || outer.start_bci != start
        || !(start < named.end_bci
            && named.end_bci < named.handler_bci
            && named.handler_bci < outer.end_bci
            && outer.end_bci < outer.handler_bci)
        || !facts
            .in_block(current)
            .iter()
            .any(|step| step.bci() == start)
    {
        return Ok(None);
    }
    let normal_start = outer.end_bci;
    let handler = outer.handler_bci;
    let Some(handler_start) = facts.next_bci(handler) else {
        return Ok(None);
    };
    let (
        Some((normal_pop, normal_field, normal_constant, normal_invoke)),
        Some((handler_pop, handler_field, handler_constant, handler_invoke)),
    ) = (
        append_cleanup(facts, normal_start)?,
        append_cleanup(facts, handler_start)?,
    )
    else {
        return Ok(None);
    };
    if (normal_field, normal_constant, normal_invoke)
        != (handler_field, handler_constant, handler_invoke)
    {
        return Ok(None);
    }
    let (Some(transfer), Some(primary_load)) =
        (facts.next_bci(normal_pop), facts.next_bci(handler_pop))
    else {
        return Ok(None);
    };
    let Some(rethrow) = facts.next_bci(primary_load) else {
        return Ok(None);
    };
    let handler_end = facts.span_end(rethrow);
    if facts.op(transfer) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !matches!(facts.op(handler), Some(Operation::Store { .. }))
        || !matches!(facts.op(primary_load), Some(Operation::Load { .. }))
        || !handler_binding(facts, handler)
        || !handler_binding(facts, named.handler_bci)
        || facts.next_bci(transfer) != Some(handler)
    {
        return Ok(None);
    }
    let (Some(named_block), Some(handler_block), Some(normal_block)) = (
        facts.row_handler(named),
        facts.row_handler(outer),
        facts.block_of(normal_start).cloned(),
    ) else {
        return Ok(None);
    };
    if named_block.bci() != named.handler_bci
        || handler_block.bci() != handler
        || facts
            .bcis((normal_start, facts.span_end(transfer)))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&normal_block))
        || facts
            .bcis((handler, handler_end))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler_block))
        || !facts.view.successor_ids(&handler_block).is_empty()
    {
        return Ok(None);
    }
    let Some(catch_start) = facts.next_bci(named.handler_bci) else {
        return Ok(None);
    };
    let Some((catch_pop, _, _, _)) = append_cleanup(facts, catch_start)? else {
        return Ok(None);
    };
    let Some(catch_successor) = facts
        .next_bci(catch_pop)
        .and_then(|bci| facts.block_of(bci))
    else {
        return Ok(None);
    };
    if facts.in_block(&named_block).last().map(SsaInstruction::bci) != Some(catch_pop)
        || facts.block_of(catch_pop) != Some(&named_block)
        || facts.view.successor_ids(&named_block) != [catch_successor.clone()]
        || (catch_successor != &normal_block
            && !facts
                .blocks_in((start, outer.end_bci))
                .contains(catch_successor))
    {
        return Ok(None);
    }
    let normal_successors = facts.view.successor_ids(&normal_block);
    let Some(normal_node) = facts.view.index_of(&normal_block) else {
        return Ok(None);
    };
    let continuation = handler_end;
    let join = match normal_successors.as_slice() {
        [join]
            if join.bci() == continuation
                && facts.block_at(continuation).as_ref() == Some(join)
                && facts
                    .view
                    .index_of(join)
                    .is_some_and(|node| facts.view.predecessors(node) == [normal_node])
                && matches!(facts.in_block(join), [only]
                if facts.op(only.bci()) == Some(&Operation::Return) && only.reads().is_empty()) =>
        {
            Some(join.clone())
        }
        [] if facts.block_of(continuation) == Some(&normal_block)
            && facts.in_block(&normal_block).last().is_some_and(|last| {
                last.bci() == continuation
                    && facts.op(continuation) == Some(&Operation::Return)
                    && last.reads().is_empty()
            }) =>
        {
            None
        }
        _ => return Ok(None),
    };
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(handler),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    if !matches!((facts.op(handler), facts.op(primary_load)),
        (Some(Operation::Store { slot: stored }), Some(Operation::Load { slot: loaded })) if stored == loaded)
        || !store.instruction.writes().iter().any(|(_, written)| {
            load.instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
        || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(throw.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(throw.instruction).len() != 1
    {
        return Ok(None);
    }
    for bci in facts.bcis((start, handler_end)) {
        facts.charge(bci)?;
        let expected = if bci < named.end_bci {
            &[named.ordinal, outer.ordinal][..]
        } else if bci < outer.end_bci {
            &[outer.ordinal][..]
        } else {
            &[][..]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (bci < outer.end_bci && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }
    let protected = facts.blocks_in((start, outer.end_bci));
    let inner = facts.blocks_in((start, named.end_bci));
    if facts.view.predecessors(normal_node).len() != 2
        || facts
            .view
            .predecessors(normal_node)
            .iter()
            .any(|predecessor| {
                facts
                    .view
                    .id_of(*predecessor)
                    .is_none_or(|block| !protected.contains(block))
            })
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.to() == &named_block => {
                handler_ordinal == named.ordinal && inner.contains(edge.from())
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.to() == &handler_block => {
                handler_ordinal == outer.ordinal && protected.contains(edge.from())
            }
            CanonicalEdgeKind::Exception { .. } => {
                !protected.contains(edge.from()) && edge.from() != &handler_block
            }
            CanonicalEdgeKind::Normal if edge.from() == &normal_block => {
                join.as_ref() == Some(edge.to())
            }
            CanonicalEdgeKind::Normal if protected.contains(edge.from()) => {
                protected.contains(edge.to()) || edge.to() == &normal_block
            }
            CanonicalEdgeKind::Normal => {
                edge.to() != &normal_block
                    && edge.to() != &handler_block
                    && edge.to() != &named_block
            }
            CanonicalEdgeKind::Call { .. } => false,
            CanonicalEdgeKind::Return { .. } => {
                !protected.contains(edge.from()) && edge.from() != &handler_block
            }
        };
        if !valid {
            return Ok(None);
        }
    }
    let owned = facts.blocks_in((start, handler_end));
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (normal_start, facts.span_end(normal_pop)),
            completion: FinallyCompletion::Joined {
                transfer,
                continuation,
                catch_pop,
                named_row: named.ordinal,
            },
            row_ordinal: outer.ordinal,
            structured: true,
        },
        lead: (start, start),
        body: (start, outer.end_bci),
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.bcis((start, handler_end)),
    }))
}

/// The Test7 cleanup is one instance-int increment through the method-entry receiver: each of the
/// three copies loads slot 0, dups it, reads the same instance `int` field, pushes one
/// `Int(n)` — any constant the decode normalized, not just `1` — adds it with `iadd` and writes
/// the field back. The three copies must share the field and the increment: a copy whose `n`
/// differs from its siblings refuses. Each stack edge is checked independently, including both
/// copies made by `dup`.
fn entry_field_increment_cleanup(
    facts: &mut Facts<'_>,
    starts: [u32; 3],
) -> Result<Option<[(u32, u32); 3]>, StopReason> {
    /// One stack edge of the cleanup: the value one instruction produces, the one instruction
    /// that must consume it, and what the census observed. `uses == 1` beside `consumer_uses`
    /// states the value's only stack consumption happens on this edge.
    struct ConsumedOnce {
        produced: ValueId,
        consumer: u32,
        uses: usize,
        consumer_uses: bool,
    }
    let mut copies = [(0, 0); 3];
    let mut field = None;
    let mut increment = None;
    let mut edges = Vec::<ConsumedOnce>::new();
    for (index, start) in starts.into_iter().enumerate() {
        let mut cursor = start;
        let mut tail = [0; 5];
        for next in &mut tail {
            let Some(bci) = facts.next_bci(cursor) else {
                return Ok(None);
            };
            *next = bci;
            cursor = bci;
        }
        let [dup, read, one, add, write] = tail;
        for bci in [start, dup, read, one, add, write] {
            facts.charge(bci)?;
        }
        let Some(Operation::Field {
            access: crate::facts::FieldAccess::Read,
            is_static: false,
            descriptor,
            ..
        }) = facts.op(read)
        else {
            return Ok(None);
        };
        let read_field = facts.op(read).cloned().unwrap();
        let matching_write = match &read_field {
            Operation::Field {
                owner,
                name,
                descriptor,
                ..
            } => {
                Some(&Operation::Field {
                    access: crate::facts::FieldAccess::Write,
                    is_static: false,
                    owner: owner.clone(),
                    name: name.clone(),
                    descriptor: descriptor.clone(),
                }) == facts.op(write)
            }
            _ => false,
        };
        let Some(Operation::Push(crate::facts::ConstantValue::Int(value))) = facts.op(one) else {
            return Ok(None);
        };
        // The receiver loads from slot 0, which JVMS 4.10.1.9 gives an instance method's
        // receiver. A static method's first parameter occupies the same slot and states the same
        // `Entry { Local(0) }` definition, so this is not yet a proof of `this`: the boundary
        // stays open until a `has_receiver` bit exists to tighten it.
        if descriptor.0.as_slice() != b"I"
            || field.as_ref().is_some_and(|prior| prior != &read_field)
            || increment.is_some_and(|prior| prior != *value)
            || !matching_write
            || facts.op(start) != Some(&Operation::Load { slot: 0 })
            || facts.op(dup) != Some(&Operation::Duplicate)
            || facts.op(add)
                != Some(&Operation::Arithmetic {
                    op: crate::facts::ArithmeticOp::Add,
                })
            || facts
                .step(add)
                .is_none_or(|step| step.instruction.opcode() != 0x60)
        {
            return Ok(None);
        }
        field = Some(read_field);
        increment = Some(*value);
        let (
            Some(receiver),
            Some(duplicated),
            Some(read_step),
            Some(one_step),
            Some(add_step),
            Some(write_step),
        ) = (
            facts.step(start),
            facts.step(dup),
            facts.step(read),
            facts.step(one),
            facts.step(add),
            facts.step(write),
        )
        else {
            return Ok(None);
        };
        let (receiver, duplicated, read_step, one_step, add_step, write_step) = (
            receiver.instruction,
            duplicated.instruction,
            read_step.instruction,
            one_step.instruction,
            add_step.instruction,
            write_step.instruction,
        );
        let stack_writes = |step: &SsaInstruction| -> Vec<ValueId> {
            step.writes()
                .iter()
                .filter_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
                .collect()
        };
        let receiver_values = stack_writes(receiver);
        let duplicates = stack_writes(duplicated);
        let reads = stack_writes(read_step);
        let constants = stack_writes(one_step);
        let added = stack_writes(add_step);
        if receiver.reads().len() != 1
            || !matches!(
                facts.ssa.value(facts.resolve(receiver.reads()[0].1)).def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            )
            || receiver_values.len() != 1
            || duplicates.len() != 2
            || facts.same(duplicates[0], duplicates[1])
            || reads.len() != 1
            || constants.len() != 1
            || added.len() != 1
            || stack_operands(duplicated).len() != 1
            || !facts.same(stack_operands(duplicated)[0].1, receiver_values[0])
            || stack_operands(read_step).len() != 1
            || duplicates
                .iter()
                .filter(|value| facts.same(**value, stack_operands(read_step)[0].1))
                .count()
                != 1
            || stack_operands(add_step).len() != 2
            || !stack_operands(add_step)
                .iter()
                .any(|(_, value)| facts.same(*value, reads[0]))
            || !stack_operands(add_step)
                .iter()
                .any(|(_, value)| facts.same(*value, constants[0]))
            || stack_operands(write_step).len() != 2
            || !stack_operands(write_step)
                .iter()
                .any(|(_, value)| facts.same(*value, added[0]))
            || duplicates
                .iter()
                .filter(|value| {
                    stack_operands(write_step)
                        .iter()
                        .any(|(_, used)| facts.same(**value, *used))
                })
                .count()
                != 1
            || stack_operands(write_step)
                .iter()
                .any(|(_, used)| facts.same(*used, stack_operands(read_step)[0].1))
        {
            return Ok(None);
        }
        let read_operand = stack_operands(read_step)[0].1;
        let edge = |produced: ValueId, consumer: u32| ConsumedOnce {
            produced,
            consumer,
            uses: 0,
            consumer_uses: false,
        };
        edges.extend([
            edge(receiver_values[0], dup),
            edge(
                duplicates[0],
                if facts.same(duplicates[0], read_operand) {
                    read
                } else {
                    write
                },
            ),
            edge(
                duplicates[1],
                if facts.same(duplicates[1], read_operand) {
                    read
                } else {
                    write
                },
            ),
            edge(reads[0], add),
            edge(constants[0], add),
            edge(added[0], write),
        ]);
        copies[index] = (start, write);
    }
    // One census over the whole body for every edge at once, charged once per instruction; the
    // view queries here do not bookkeep. Each produced value is consumed exactly once, and by
    // the instruction its own edge names.
    for position in 0..facts.order.len() {
        let bci = facts.order[position];
        facts.charge(bci)?;
        let Some(step) = facts.step(bci) else {
            continue;
        };
        let operands = stack_operands(step.instruction);
        if operands.is_empty() {
            continue;
        }
        for edge in &mut edges {
            let used = operands
                .iter()
                .filter(|(_, value)| facts.same(edge.produced, *value))
                .count();
            if used > 0 {
                edge.uses += used;
                edge.consumer_uses |= bci == edge.consumer;
            }
        }
    }
    if edges
        .iter()
        .any(|edge| edge.uses != 1 || !edge.consumer_uses)
    {
        return Ok(None);
    }
    Ok(Some(copies))
}

/// The joined value: each arm's last instruction is the one store of the slot its arms share,
/// the catch's first instruction being the binding store of a slot of its own. Each arm stores a
/// value the arm itself produced, and the two stored values differ. The join block is that
/// slot's load and the return, the load reading a phi whose value inputs are exactly the two
/// stored values — the statement's own two writes merged, whatever instruction computed each
/// arm's copy and whatever slot holds it. The binding's own proof and the slot's absence from
/// the rest of the statement stay with the caller.
fn shared_joined_boolean_value(
    facts: &mut Facts<'_>,
    named: &ExceptionHandlerFact,
    catch_any: &ExceptionHandlerFact,
    join: &CanonicalBlockId,
) -> Result<Option<[u32; 2]>, StopReason> {
    let body = facts.bcis((named.start_bci, named.end_bci));
    let catch = facts.bcis((named.handler_bci, catch_any.end_bci));
    let (Some(&first_save), Some(&binding), Some(&second_save)) =
        (body.last(), catch.first(), catch.last())
    else {
        return Ok(None);
    };
    let (
        Some(Operation::Store { slot: joined_slot }),
        Some(Operation::Store { slot: bound_slot }),
        Some(Operation::Store { slot: saved_slot }),
    ) = (
        facts.op(first_save),
        facts.op(binding),
        facts.op(second_save),
    )
    else {
        return Ok(None);
    };
    let joined_slot = *joined_slot;
    // Each arm stores the joined slot exactly once, as its own last instruction, and the binding
    // store takes a slot of its own — the merge is of two writes of one variable.
    let arm_stores = |bcis: &[u32]| {
        bcis.iter()
            .copied()
            .filter(|bci| {
                matches!(facts.op(*bci), Some(Operation::Store { slot }) if *slot == joined_slot)
            })
            .count()
    };
    if joined_slot == *bound_slot
        || *saved_slot != joined_slot
        || arm_stores(&body) != 1
        || arm_stores(&catch) != 1
    {
        return Ok(None);
    }
    let join_steps = facts.in_block(join);
    let [reload, returned] = join_steps else {
        return Ok(None);
    };
    let (reload, returned) = (reload.bci(), returned.bci());
    // The join block lies past the caller's instruction census, which ends at the rethrow: its
    // two instructions bill here, once each, where this certificate reads them.
    facts.charge(reload)?;
    facts.charge(returned)?;
    if facts.op(reload) != Some(&Operation::Load { slot: joined_slot })
        || facts.op(returned) != Some(&Operation::Return)
    {
        return Ok(None);
    }
    let (Some(first_step), Some(second_step), Some(reload_step), Some(return_step)) = (
        facts.step(first_save),
        facts.step(second_save),
        facts.step(reload),
        facts.step(returned),
    ) else {
        return Ok(None);
    };
    let (first_step, second_step, reload_step, return_step) = (
        first_step.instruction,
        second_step.instruction,
        reload_step.instruction,
        return_step.instruction,
    );
    let stored = |step: &SsaInstruction| {
        step.writes()
            .iter()
            .find_map(|(slot, value)| (*slot == Slot::Local(joined_slot)).then_some(*value))
    };
    let (Some(first_value), Some(second_value)) = (stored(first_step), stored(second_step)) else {
        return Ok(None);
    };
    // Each arm stores what the arm itself produced: the try's store reads a value some
    // instruction of its own range defined, the catch's one a value defined after the binding
    // store, inside the catch's range — not a value reaching in from elsewhere.
    let first_operands = stack_operands(first_step);
    let [(_, first_read)] = first_operands.as_slice() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: first_producer,
        ..
    } = facts.ssa.value(facts.resolve(*first_read)).def()
    else {
        return Ok(None);
    };
    let second_operands = stack_operands(second_step);
    let [(_, second_read)] = second_operands.as_slice() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: second_producer,
        ..
    } = facts.ssa.value(facts.resolve(*second_read)).def()
    else {
        return Ok(None);
    };
    if !(named.start_bci <= *first_producer && *first_producer < named.end_bci)
        || !(named.handler_bci < *second_producer && *second_producer < catch_any.end_bci)
    {
        return Ok(None);
    }
    let Some(phi) = facts
        .ssa
        .phis()
        .iter()
        .find(|phi| phi.block() == join && phi.slot() == Slot::Local(joined_slot))
    else {
        return Ok(None);
    };
    // The phi's value inputs — the merge's own content, not its physical entry count — are
    // exactly the two arms' stored values: one value arriving along both predecessors is one set
    // entry, and an input naming the phi itself adds no value of its own.
    let inputs = phi
        .inputs()
        .iter()
        .filter_map(|input| match input {
            PhiInput::Value(value) => Some(facts.resolve(*value)),
            PhiInput::Itself => None,
        })
        .collect::<BTreeSet<_>>();
    let written = BTreeSet::from([facts.resolve(first_value), facts.resolve(second_value)]);
    let reload_writes: Vec<_> = reload_step
        .writes()
        .iter()
        .filter_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
        .collect();
    let [reload_value] = reload_writes.as_slice() else {
        return Ok(None);
    };
    if facts.same(first_value, second_value)
        || inputs != written
        || reload_step.reads().len() != 1
        || !facts.same(reload_step.reads()[0].1, phi.value())
        || stack_operands(return_step).len() != 1
        || !facts.same(stack_operands(return_step)[0].1, *reload_value)
    {
        return Ok(None);
    }
    Ok(Some([first_save, second_save]))
}

/// Bounded straight-line cleanup isomorphism proof for `SharedFinally`.
///
/// Extracts the three straight-line cleanup instruction runs inside `normal_block`, `catch_block`,
/// and `handler_block` (ending immediately before the two normal transfers and the handler's
/// `load primary; athrow`), and proves that all three runs execute the exact same sequence of
/// straight-line operations over isomorphic stack dataflow with net stack delta 0 and SSA-invariant
/// pre-try local reads (or intra-copy temporary locals). Never admits reads or writes of the catch
/// parameter or the catch-all handler's primary exception slot.
fn straight_line_isomorphic_cleanup(
    facts: &mut Facts<'_>,
    starts: [u32; 3],
    try_start: u32,
    catch_parameter: u16,
    handler_bci: u32,
    primary_slot: u16,
) -> Result<Option<[(u32, u32); 3]>, StopReason> {
    const MAX_CLEANUP_STEPS: usize = 64;

    let [first, second, third] = starts;
    let (Some(normal_block), Some(catch_block), Some(handler_block)) = (
        facts.block_of(first).cloned(),
        facts.block_of(second).cloned(),
        facts.block_at(handler_bci),
    ) else {
        return Ok(None);
    };

    let normal_tail: Vec<u32> = facts
        .in_block(&normal_block)
        .iter()
        .map(|step| step.bci())
        .filter(|bci| *bci >= first)
        .collect();
    let catch_tail: Vec<u32> = facts
        .in_block(&catch_block)
        .iter()
        .map(|step| step.bci())
        .filter(|bci| *bci >= second)
        .collect();
    let handler_tail: Vec<u32> = facts
        .in_block(&handler_block)
        .iter()
        .map(|step| step.bci())
        .filter(|bci| *bci >= third)
        .collect();

    // Normal/catch tails must end in `Transfer`; handler tail must end in `Load primary; Throw`.
    let (Some(&first_transfer), Some(&second_transfer)) = (normal_tail.last(), catch_tail.last())
    else {
        return Ok(None);
    };
    if normal_tail.len() < 2
        || catch_tail.len() < 2
        || handler_tail.len() < 3
        || facts.op(first_transfer) != Some(&Operation::Transfer)
        || facts.op(second_transfer) != Some(&Operation::Transfer)
    {
        return Ok(None);
    }
    let primary_load = handler_tail[handler_tail.len() - 2];
    let rethrow = handler_tail[handler_tail.len() - 1];
    if facts.op(primary_load) != Some(&Operation::Load { slot: primary_slot })
        || facts.op(rethrow) != Some(&Operation::Throw)
    {
        return Ok(None);
    }

    let seqs = [
        &normal_tail[..normal_tail.len() - 1],
        &catch_tail[..catch_tail.len() - 1],
        &handler_tail[..handler_tail.len() - 2],
    ];
    let len = seqs[0].len();
    if len == 0 || len > MAX_CLEANUP_STEPS || seqs[1].len() != len || seqs[2].len() != len {
        return Ok(None);
    }

    let is_pre_try_def = |def: &Definition| -> bool {
        match def {
            Definition::Entry { .. } => true,
            Definition::Instruction { bci, .. } => *bci < try_start,
            Definition::Phi { block, .. } => block.bci() < try_start,
            Definition::Caught { .. } => false,
        }
    };

    let mut stack_producers: [BTreeMap<ValueId, (usize, usize)>; 3] = Default::default();
    let mut live_stack: [BTreeMap<u32, (usize, usize)>; 3] = Default::default();
    let mut local_writers: [BTreeMap<u16, (usize, ValueId)>; 3] = Default::default();

    let [seq0, seq1, seq2] = &seqs;
    for (step_idx, ((&bci0, &bci1), &bci2)) in seq0
        .iter()
        .zip(seq1.iter())
        .zip(seq2.iter())
        .enumerate()
        .take(len)
    {
        let bcis = [bci0, bci1, bci2];
        for bci in bcis {
            facts.charge(bci)?;
        }
        let (Some(op0), Some(op1), Some(op2)) =
            (facts.op(bcis[0]), facts.op(bcis[1]), facts.op(bcis[2]))
        else {
            return Ok(None);
        };
        if op0 != op1 || op1 != op2 {
            return Ok(None);
        }
        let (Some(s0), Some(s1), Some(s2)) = (
            facts.step(bcis[0]),
            facts.step(bcis[1]),
            facts.step(bcis[2]),
        ) else {
            return Ok(None);
        };
        let steps = [s0.instruction, s1.instruction, s2.instruction];
        match op0 {
            Operation::Comparison { .. }
            | Operation::Switch { .. }
            | Operation::Transfer
            | Operation::Monitor { .. }
            | Operation::Throw
            | Operation::Return => return Ok(None),
            Operation::Other => {
                let opcode = steps[0].opcode();
                if !matches!(opcode, 0x57 | 0x58)
                    || steps[1].opcode() != opcode
                    || steps[2].opcode() != opcode
                {
                    return Ok(None);
                }
            }
            _ => {}
        }

        // Verify local reads across all three copies: either written by the same intra-copy step,
        // or resolved to the exact same pre-try SSA value (never catch_parameter / primary_slot).
        let local_reads: [Vec<(u16, ValueId)>; 3] = std::array::from_fn(|c| {
            let mut reads: Vec<(u16, ValueId)> = steps[c]
                .reads()
                .iter()
                .filter_map(|(slot, value)| match slot {
                    Slot::Local(slot) => Some((*slot, *value)),
                    Slot::Stack(_) => None,
                })
                .collect();
            reads.sort_by_key(|(slot, _)| *slot);
            reads
        });
        if local_reads[0].len() != local_reads[1].len()
            || local_reads[1].len() != local_reads[2].len()
        {
            return Ok(None);
        }
        for ((&(slot0, val0), &(slot1, val1)), &(slot2, val2)) in local_reads[0]
            .iter()
            .zip(local_reads[1].iter())
            .zip(local_reads[2].iter())
        {
            if slot0 != slot1 || slot1 != slot2 || slot0 == catch_parameter || slot0 == primary_slot
            {
                return Ok(None);
            }
            match (
                local_writers[0].get(&slot0),
                local_writers[1].get(&slot0),
                local_writers[2].get(&slot0),
            ) {
                (Some(&(w0, wv0)), Some(&(w1, wv1)), Some(&(w2, wv2))) => {
                    if w0 != w1
                        || w1 != w2
                        || !facts.same(val0, wv0)
                        || !facts.same(val1, wv1)
                        || !facts.same(val2, wv2)
                    {
                        return Ok(None);
                    }
                }
                (None, None, None) => {
                    if !facts.same(val0, val1) || !facts.same(val1, val2) {
                        return Ok(None);
                    }
                    let def = facts.ssa.value(facts.resolve(val0)).def();
                    if !is_pre_try_def(def) {
                        return Ok(None);
                    }
                }
                _ => return Ok(None),
            }
        }

        // Verify stack operands are isomorphic and originate strictly within each copy.
        let s_reads: [Vec<(Slot, ValueId)>; 3] = std::array::from_fn(|c| stack_operands(steps[c]));
        if s_reads[0].len() != s_reads[1].len() || s_reads[1].len() != s_reads[2].len() {
            return Ok(None);
        }
        for ((&(slot0, val0), &(slot1, val1)), &(slot2, val2)) in s_reads[0]
            .iter()
            .zip(s_reads[1].iter())
            .zip(s_reads[2].iter())
        {
            let Slot::Stack(depth) = slot0 else {
                return Ok(None);
            };
            if slot1 != Slot::Stack(depth) || slot2 != Slot::Stack(depth) {
                return Ok(None);
            }
            let origins = [
                stack_producers[0].get(&facts.resolve(val0)).copied(),
                stack_producers[1].get(&facts.resolve(val1)).copied(),
                stack_producers[2].get(&facts.resolve(val2)).copied(),
            ];
            let live_origins = [
                live_stack[0].remove(&depth),
                live_stack[1].remove(&depth),
                live_stack[2].remove(&depth),
            ];
            let [Some(o0), Some(o1), Some(o2)] = origins else {
                return Ok(None);
            };
            if o0 != o1
                || o1 != o2
                || live_origins[0] != Some(o0)
                || live_origins[1] != Some(o1)
                || live_origins[2] != Some(o2)
            {
                return Ok(None);
            }
        }

        // Record stack writes and local writes across all three copies.
        let is_ctor_init = matches!(
            op0,
            Operation::Invoke(target)
                if target.kind() == InvokeKind::Special && target.name() == "<init>"
        );
        let s_writes: [Vec<(u32, ValueId)>; 3] = std::array::from_fn(|c| {
            let mut writes: Vec<(u32, ValueId)> = steps[c]
                .writes()
                .iter()
                .filter_map(|(slot, value)| match slot {
                    Slot::Stack(depth) => Some((*depth, *value)),
                    Slot::Local(_) => None,
                })
                .collect();
            writes.sort_by_key(|(depth, _)| *depth);
            writes
        });
        if s_writes[0].len() != s_writes[1].len() || s_writes[1].len() != s_writes[2].len() {
            return Ok(None);
        }
        for (ord, ((&(depth0, wv0), &(depth1, wv1)), &(depth2, wv2))) in s_writes[0]
            .iter()
            .zip(s_writes[1].iter())
            .zip(s_writes[2].iter())
            .enumerate()
        {
            if depth1 != depth0 || depth2 != depth0 {
                return Ok(None);
            }
            for (c, wv) in [wv0, wv1, wv2].into_iter().enumerate() {
                let resolved = facts.resolve(wv);
                stack_producers[c].insert(resolved, (step_idx, ord));
                if live_stack[c].insert(depth0, (step_idx, ord)).is_some() && !is_ctor_init {
                    return Ok(None);
                }
            }
        }

        let local_writes: [Vec<(u16, ValueId)>; 3] = std::array::from_fn(|c| {
            let mut writes: Vec<(u16, ValueId)> = steps[c]
                .writes()
                .iter()
                .filter_map(|(slot, value)| match slot {
                    Slot::Local(slot) => Some((*slot, *value)),
                    Slot::Stack(_) => None,
                })
                .collect();
            writes.sort_by_key(|(slot, _)| *slot);
            writes
        });
        if local_writes[0].len() != local_writes[1].len()
            || local_writes[1].len() != local_writes[2].len()
        {
            return Ok(None);
        }
        for ((&(slot0, wv0), &(slot1, wv1)), &(slot2, wv2)) in local_writes[0]
            .iter()
            .zip(local_writes[1].iter())
            .zip(local_writes[2].iter())
        {
            if slot1 != slot0 || slot2 != slot0 || slot0 == catch_parameter || slot0 == primary_slot
            {
                return Ok(None);
            }
            for (c, wv) in [wv0, wv1, wv2].into_iter().enumerate() {
                local_writers[c].insert(slot0, (step_idx, wv));
            }
        }
    }

    if live_stack.iter().any(|stack| !stack.is_empty()) {
        return Ok(None);
    }

    Ok(Some([
        (first, *seqs[0].last().unwrap()),
        (second, *seqs[1].last().unwrap()),
        (third, *seqs[2].last().unwrap()),
    ]))
}

/// Pairwise straight-line cleanup isomorphism proof between one exit copy (`copy_bcis`) and the
/// exceptional `finally` handler cleanup (`handler_bcis`).
///
/// Proves that both runs execute the exact same sequence of straight-line operations over
/// isomorphic intra-copy stack dataflow with net stack delta 0. Local reads must either consume an
/// earlier write from the same intra-copy step, read an identical SSA value defined before
/// `try_start`, or (for an outer local mutated inside the `try`/`catch`) read a local slot that is
/// already defined before `try_start` and never holds a caught exception. Never admits reads or
/// writes of `catch_parameter`, `primary_slot`, or any saved-return temporary slot.
#[allow(clippy::too_many_arguments)]
fn cleanup_copy_matches_handler(
    facts: &mut Facts<'_>,
    copy_bcis: &[u32],
    handler_bcis: &[u32],
    try_start: u32,
    catch_parameter: u16,
    primary_slot: u16,
    forbidden_slot: Option<u16>,
    pre_try_defined: &BTreeSet<u16>,
    mutated_in_construct: &BTreeSet<u16>,
) -> Result<bool, StopReason> {
    const MAX_CLEANUP_STEPS: usize = 64;

    let len = handler_bcis.len();
    if len == 0 || len > MAX_CLEANUP_STEPS || copy_bcis.len() != len {
        return Ok(false);
    }
    let is_pre_try_def = |def: &Definition| -> bool {
        match def {
            Definition::Entry { .. } => true,
            Definition::Instruction { bci, .. } => *bci < try_start,
            Definition::Phi { block, .. } => block.bci() < try_start,
            Definition::Caught { .. } => false,
        }
    };
    let is_forbidden = |slot: u16| -> bool {
        slot == catch_parameter || slot == primary_slot || forbidden_slot == Some(slot)
    };

    let mut stack_producers: [BTreeMap<ValueId, (usize, usize)>; 2] = Default::default();
    let mut live_stack: [BTreeMap<u32, (usize, usize)>; 2] = Default::default();
    let mut local_writers: [BTreeMap<u16, (usize, ValueId)>; 2] = Default::default();

    for (step_idx, (&bci0, &bci1)) in copy_bcis.iter().zip(handler_bcis.iter()).enumerate() {
        facts.charge(bci0)?;
        facts.charge(bci1)?;
        let (Some(op0), Some(op1)) = (facts.op(bci0), facts.op(bci1)) else {
            return Ok(false);
        };
        if op0 != op1 {
            return Ok(false);
        }
        let (Some(s0), Some(s1)) = (facts.step(bci0), facts.step(bci1)) else {
            return Ok(false);
        };
        let steps = [s0.instruction, s1.instruction];
        match op0 {
            Operation::Comparison { .. }
            | Operation::Switch { .. }
            | Operation::Transfer
            | Operation::Monitor { .. }
            | Operation::Throw
            | Operation::Return => return Ok(false),
            Operation::Other => {
                let opcode = steps[0].opcode();
                if !matches!(opcode, 0x57 | 0x58) || steps[1].opcode() != opcode {
                    return Ok(false);
                }
            }
            _ => {}
        }

        // Local reads: identical slot; either written by the same intra-copy step, or an invariant
        // pre-try value, or an outer local defined before `try_start` and mutated inside `try`/`catch`.
        let local_reads: [Vec<(u16, ValueId)>; 2] = std::array::from_fn(|c| {
            let mut reads: Vec<(u16, ValueId)> = steps[c]
                .reads()
                .iter()
                .filter_map(|(slot, value)| match slot {
                    Slot::Local(slot) => Some((*slot, *value)),
                    Slot::Stack(_) => None,
                })
                .collect();
            reads.sort_by_key(|(slot, _)| *slot);
            reads
        });
        if local_reads[0].len() != local_reads[1].len() {
            return Ok(false);
        }
        for (&(slot0, val0), &(slot1, val1)) in local_reads[0].iter().zip(local_reads[1].iter()) {
            if slot0 != slot1
                || is_forbidden(slot0)
                || facts.ssa.value(val0).ty() != facts.ssa.value(val1).ty()
            {
                return Ok(false);
            }
            match (local_writers[0].get(&slot0), local_writers[1].get(&slot0)) {
                (Some(&(w0, wv0)), Some(&(w1, wv1))) => {
                    if w0 != w1 || !facts.same(val0, wv0) || !facts.same(val1, wv1) {
                        return Ok(false);
                    }
                }
                (None, None) => {
                    let def0 = facts.ssa.value(facts.resolve(val0)).def();
                    let def1 = facts.ssa.value(facts.resolve(val1)).def();
                    if matches!(def0, Definition::Caught { .. })
                        || matches!(def1, Definition::Caught { .. })
                    {
                        return Ok(false);
                    }
                    if mutated_in_construct.contains(&slot0) {
                        if !pre_try_defined.contains(&slot0) {
                            return Ok(false);
                        }
                    } else if !facts.same(val0, val1) || !is_pre_try_def(def1) {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
        }

        // Stack operands: exact depth and intra-copy producer isomorphism.
        let s_reads: [Vec<(Slot, ValueId)>; 2] = std::array::from_fn(|c| stack_operands(steps[c]));
        if s_reads[0].len() != s_reads[1].len() {
            return Ok(false);
        }
        for (&(slot0, val0), &(slot1, val1)) in s_reads[0].iter().zip(s_reads[1].iter()) {
            let Slot::Stack(depth) = slot0 else {
                return Ok(false);
            };
            if slot1 != Slot::Stack(depth)
                || facts.ssa.value(val0).ty() != facts.ssa.value(val1).ty()
            {
                return Ok(false);
            }
            let origins = [
                stack_producers[0].get(&facts.resolve(val0)).copied(),
                stack_producers[1].get(&facts.resolve(val1)).copied(),
            ];
            let live_origins = [live_stack[0].remove(&depth), live_stack[1].remove(&depth)];
            let [Some(o0), Some(o1)] = origins else {
                return Ok(false);
            };
            if o0 != o1 || live_origins[0] != Some(o0) || live_origins[1] != Some(o1) {
                return Ok(false);
            }
        }

        let is_ctor_init = matches!(
            op0,
            Operation::Invoke(target)
                if target.kind() == InvokeKind::Special && target.name() == "<init>"
        );
        let s_writes: [Vec<(u32, ValueId)>; 2] = std::array::from_fn(|c| {
            let mut writes: Vec<(u32, ValueId)> = steps[c]
                .writes()
                .iter()
                .filter_map(|(slot, value)| match slot {
                    Slot::Stack(depth) => Some((*depth, *value)),
                    Slot::Local(_) => None,
                })
                .collect();
            writes.sort_by_key(|(depth, _)| *depth);
            writes
        });
        if s_writes[0].len() != s_writes[1].len() {
            return Ok(false);
        }
        for (ord, (&(depth0, wv0), &(depth1, wv1))) in
            s_writes[0].iter().zip(s_writes[1].iter()).enumerate()
        {
            if depth1 != depth0 || facts.ssa.value(wv0).ty() != facts.ssa.value(wv1).ty() {
                return Ok(false);
            }
            for (c, wv) in [wv0, wv1].into_iter().enumerate() {
                let resolved = facts.resolve(wv);
                stack_producers[c].insert(resolved, (step_idx, ord));
                if live_stack[c].insert(depth0, (step_idx, ord)).is_some() && !is_ctor_init {
                    return Ok(false);
                }
            }
        }

        let local_writes: [Vec<(u16, ValueId)>; 2] = std::array::from_fn(|c| {
            let mut writes: Vec<(u16, ValueId)> = steps[c]
                .writes()
                .iter()
                .filter_map(|(slot, value)| match slot {
                    Slot::Local(slot) => Some((*slot, *value)),
                    Slot::Stack(_) => None,
                })
                .collect();
            writes.sort_by_key(|(slot, _)| *slot);
            writes
        });
        if local_writes[0].len() != local_writes[1].len() {
            return Ok(false);
        }
        for (&(slot0, wv0), &(slot1, wv1)) in local_writes[0].iter().zip(local_writes[1].iter()) {
            if slot1 != slot0
                || is_forbidden(slot0)
                || facts.ssa.value(wv0).ty() != facts.ssa.value(wv1).ty()
            {
                return Ok(false);
            }
            for (c, wv) in [wv0, wv1].into_iter().enumerate() {
                local_writers[c].insert(slot0, (step_idx, wv));
            }
        }
    }

    Ok(live_stack.iter().all(|stack| stack.is_empty()))
}

/// Prove a fragmented `try/catch/finally` (`m >= 1` disjoint protected `try` segments and `p >= 1`
/// disjoint protected `catch` segments) whose every normal exit leaving `try` or `catch` executes
/// an unprotected, strictly isomorphic copy of the `finally` cleanup before transferring to the
/// construct's normal join, an enclosing loop's `continue`/`break` target, or a proved return.
pub(super) fn prove_fragmented_shared_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    if facts.handlers.len() < 3
        || facts
            .handlers
            .windows(2)
            .any(|pair| pair[0].ordinal + 1 != pair[1].ordinal)
    {
        return Ok(None);
    }
    let start = current.bci();
    let current_bcis: Vec<u32> = facts.in_block(current).iter().map(|s| s.bci()).collect();
    let Some(first_named) = facts
        .handlers
        .iter()
        .find(|row| row.catch_type_index.is_some() && current_bcis.contains(&row.start_bci))
    else {
        return Ok(None);
    };
    let try_start = first_named.start_bci;
    let catch_handler_bci = first_named.handler_bci;
    if !(start <= try_start
        && try_start < first_named.end_bci
        && first_named.end_bci <= catch_handler_bci)
    {
        return Ok(None);
    }
    let Some(first_try_any) = facts.handlers.iter().find(|row| {
        row.catch_type_index.is_none()
            && (row.start_bci, row.end_bci) == (first_named.start_bci, first_named.end_bci)
            && row.ordinal > first_named.ordinal
            && row.handler_bci > catch_handler_bci
    }) else {
        return Ok(None);
    };
    let finally_handler_bci = first_try_any.handler_bci;

    let (Some(named_block), Some(handler_block)) = (
        facts.block_at(catch_handler_bci),
        facts.block_at(finally_handler_bci),
    ) else {
        return Ok(None);
    };
    let (
        Some(Operation::Store {
            slot: catch_parameter,
        }),
        Some(Operation::Store { slot: primary_slot }),
    ) = (facts.op(catch_handler_bci), facts.op(finally_handler_bci))
    else {
        return Ok(None);
    };
    let catch_parameter = *catch_parameter;
    let primary_slot = *primary_slot;
    if !handler_binding(facts, catch_handler_bci) || !handler_binding(facts, finally_handler_bci) {
        return Ok(None);
    }

    // Validate the exceptional `finally` handler block:
    // `astore primary_slot; <cleanup>; aload primary_slot; athrow`.
    let handler_tail: Vec<u32> = facts
        .in_block(&handler_block)
        .iter()
        .map(|step| step.bci())
        .collect();
    if handler_tail.len() < 4
        || handler_tail[0] != finally_handler_bci
        || !facts.view.successor_ids(&handler_block).is_empty()
    {
        return Ok(None);
    }
    let primary_load = handler_tail[handler_tail.len() - 2];
    let rethrow = handler_tail[handler_tail.len() - 1];
    if facts.op(primary_load) != Some(&Operation::Load { slot: primary_slot })
        || facts.op(rethrow) != Some(&Operation::Throw)
    {
        return Ok(None);
    }
    let handler_end = facts.span_end(rethrow);
    let handler_cleanup_bcis = &handler_tail[1..handler_tail.len() - 2];
    let (Some(store_step), Some(load_step), Some(throw_step)) = (
        facts.step(finally_handler_bci),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    if !store_step.instruction.writes().iter().any(|(_, written)| {
        load_step
            .instruction
            .reads()
            .iter()
            .any(|(_, read)| facts.same(*written, *read))
    }) || !load_step
        .instruction
        .writes()
        .iter()
        .any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(throw_step.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(throw_step.instruction).len() != 1
    {
        return Ok(None);
    }

    // Partition exception-table rows touching `[start, handler_end)` or targeting our two handlers.
    let mut named_by_segment: BTreeMap<(u32, u32), Vec<&ExceptionHandlerFact>> = BTreeMap::new();
    let mut try_any_by_segment: BTreeMap<(u32, u32), &ExceptionHandlerFact> = BTreeMap::new();
    let mut catch_any_by_segment: BTreeMap<(u32, u32), &ExceptionHandlerFact> = BTreeMap::new();
    let mut binding_row: Option<&ExceptionHandlerFact> = None;

    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        let overlaps_span = row.start_bci < handler_end && row.end_bci > start;
        let targets_ours =
            row.handler_bci == catch_handler_bci || row.handler_bci == finally_handler_bci;
        let handler_inside = start <= row.handler_bci && row.handler_bci < handler_end;
        if !overlaps_span && !targets_ours && !handler_inside {
            continue;
        }
        if row.start_bci >= row.end_bci {
            return Ok(None);
        }
        if let Some(_ty) = row.catch_type_index {
            if row.handler_bci != catch_handler_bci
                || row.start_bci < try_start
                || row.end_bci > catch_handler_bci
                || facts.row_handler(row).as_ref() != Some(&named_block)
            {
                return Ok(None);
            }
            named_by_segment
                .entry((row.start_bci, row.end_bci))
                .or_default()
                .push(row);
        } else {
            if row.handler_bci != finally_handler_bci
                || facts.row_handler(row).as_ref() != Some(&handler_block)
            {
                return Ok(None);
            }
            if row.start_bci == finally_handler_bci {
                if binding_row.is_some()
                    || facts.next_bci(row.start_bci) != Some(row.end_bci)
                    || !matches!(facts.op(row.start_bci), Some(Operation::Store { .. }))
                {
                    return Ok(None);
                }
                binding_row = Some(row);
            } else if row.start_bci >= catch_handler_bci && row.end_bci <= finally_handler_bci {
                if catch_any_by_segment
                    .insert((row.start_bci, row.end_bci), row)
                    .is_some()
                {
                    return Ok(None);
                }
            } else if row.start_bci >= try_start && row.end_bci <= catch_handler_bci {
                if try_any_by_segment
                    .insert((row.start_bci, row.end_bci), row)
                    .is_some()
                {
                    return Ok(None);
                }
            } else {
                return Ok(None);
            }
        }
    }

    // Validate try segments S_1..S_m and exact matching named-catch tuple + try_any row per segment.
    if named_by_segment.is_empty()
        || named_by_segment.len() != try_any_by_segment.len()
        || catch_any_by_segment.is_empty()
    {
        return Ok(None);
    }
    let try_segments: Vec<(u32, u32)> = named_by_segment.keys().copied().collect();
    if try_segments[0].0 != try_start
        || try_segments.windows(2).any(|pair| pair[0].1 >= pair[1].0)
        || try_segments.last().unwrap().1 > catch_handler_bci
    {
        return Ok(None);
    }
    let catch_segments: Vec<(u32, u32)> = catch_any_by_segment.keys().copied().collect();
    if catch_segments[0].0 != catch_handler_bci
        || catch_segments.windows(2).any(|pair| pair[0].1 >= pair[1].0)
        || catch_segments.last().unwrap().1 > finally_handler_bci
    {
        return Ok(None);
    }

    let mut catch_types: Vec<u16> = Vec::new();
    let mut try_rows: Vec<(u32, (u32, u32))> = Vec::new();
    let mut all_named_ordinals: Vec<u32> = Vec::new();
    let mut expected_try_by_seg: Vec<((u32, u32), Vec<u32>)> =
        Vec::with_capacity(try_segments.len());

    for (seg_idx, &seg) in try_segments.iter().enumerate() {
        let Some(try_any) = try_any_by_segment.get(&seg).copied() else {
            return Ok(None);
        };
        let named = &named_by_segment[&seg];
        if named.is_empty() {
            return Ok(None);
        }
        let mut seg_types = Vec::with_capacity(named.len());
        let mut seg_ordinals = Vec::with_capacity(named.len() + 1);
        for row in named {
            let Some(ty) = row.catch_type_index else {
                return Ok(None);
            };
            if seg_types.contains(&ty) || row.ordinal >= try_any.ordinal {
                return Ok(None);
            }
            seg_types.push(ty);
            seg_ordinals.push(row.ordinal);
            try_rows.push((row.ordinal, seg));
            all_named_ordinals.push(row.ordinal);
        }
        if seg_idx == 0 {
            catch_types = seg_types;
        } else if seg_types != catch_types {
            return Ok(None);
        }
        seg_ordinals.push(try_any.ordinal);
        try_rows.push((try_any.ordinal, seg));
        expected_try_by_seg.push((seg, seg_ordinals));
    }

    let catch_rows: Vec<(u32, (u32, u32))> = catch_segments
        .iter()
        .map(|&seg| (catch_any_by_segment[&seg].ordinal, seg))
        .collect();

    if let Some(binding) = binding_row {
        let has_self_edge = facts.canonical.edges().iter().any(|edge| {
            edge.from() == &handler_block
                && edge.to() == &handler_block
                && matches!(
                    edge.kind(),
                    CanonicalEdgeKind::Exception { handler_ordinal }
                        if handler_ordinal == binding.ordinal
                )
        });
        if !has_self_edge {
            return Ok(None);
        }
    }

    // Collect pre-try defined locals and locals mutated anywhere inside `[try_start, handler_end)`.
    let mut pre_try_defined: BTreeSet<u16> = BTreeSet::new();
    if let Some(entry_block) = facts.ssa.block(current) {
        for (slot, _) in entry_block.entry() {
            if let Slot::Local(local) = slot {
                pre_try_defined.insert(*local);
            }
        }
        for step in entry_block.instructions() {
            if step.bci() < try_start {
                for (slot, _) in step.writes() {
                    if let Slot::Local(local) = slot {
                        pre_try_defined.insert(*local);
                    }
                }
            }
        }
    }
    let mut mutated_in_construct: BTreeSet<u16> = BTreeSet::new();
    let all_bcis = facts.bcis((start, handler_end));
    for &bci in &all_bcis {
        facts.charge(bci)?;
        if bci >= try_start
            && let Some(step) = facts.step(bci)
        {
            for (slot, _) in step.instruction.writes() {
                if let Slot::Local(local) = slot {
                    mutated_in_construct.insert(*local);
                }
            }
        }
        let expected: &[u32] = if let Some((_, ordinals)) = expected_try_by_seg
            .iter()
            .find(|((s, e), _)| *s <= bci && bci < *e)
        {
            ordinals.as_slice()
        } else if let Some((_, row)) = catch_any_by_segment
            .iter()
            .find(|((s, e), _)| *s <= bci && bci < *e)
        {
            std::slice::from_ref(&row.ordinal)
        } else if let Some(row) = binding_row.filter(|_| bci == finally_handler_bci) {
            std::slice::from_ref(&row.ordinal)
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (!expected.is_empty() && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }

    // Parse and verify EVERY unprotected gap and tail inside `try` and `catch` into strict
    // isomorphic `finally` cleanup exit stubs.
    let mut parse_unprotected_spans = |segments: &[(u32, u32)],
                                       region_end: u32,
                                       out: &mut Vec<SharedFinallyExitStub>|
     -> Result<bool, StopReason> {
        let mut spans: Vec<(u32, u32, (u32, u32))> = Vec::new();
        for pair in segments.windows(2) {
            spans.push((pair[0].1, pair[1].0, pair[0]));
        }
        if let Some(&last_seg) = segments.last()
            && last_seg.1 < region_end
        {
            spans.push((last_seg.1, region_end, last_seg));
        }
        for (u_start, u_end, prev_seg) in spans {
            let mut cursor = u_start;
            while cursor < u_end {
                facts.charge(cursor)?;
                let Some(stub_block) = facts.block_of(cursor).cloned() else {
                    return Ok(false);
                };
                let block_end = facts.end_of(&stub_block);
                if block_end <= cursor || block_end > u_end {
                    return Ok(false);
                }
                let standalone = stub_block.bci() == cursor;
                if !standalone && (cursor != u_start || stub_block.bci() < prev_seg.0) {
                    return Ok(false);
                }
                let block_bcis: Vec<u32> = facts
                    .in_block(&stub_block)
                    .iter()
                    .map(|step| step.bci())
                    .collect();
                let tail_bcis: Vec<u32> = block_bcis
                    .iter()
                    .copied()
                    .filter(|bci| *bci >= cursor)
                    .collect();
                if tail_bcis.is_empty() {
                    return Ok(false);
                }
                let succs = facts.view.successor_ids(&stub_block);
                let cleanup_len = handler_cleanup_bcis.len();
                if tail_bcis.len() == cleanup_len + 1
                    && facts.op(*tail_bcis.last().unwrap()) == Some(&Operation::Transfer)
                    && facts
                        .step(*tail_bcis.last().unwrap())
                        .is_some_and(|step| matches!(step.instruction.opcode(), 0xa7 | 0xc8))
                    && succs.len() == 1
                {
                    let transfer_bci = *tail_bcis.last().unwrap();
                    let cleanup_bcis = &tail_bcis[..cleanup_len];
                    if !cleanup_copy_matches_handler(
                        facts,
                        cleanup_bcis,
                        handler_cleanup_bcis,
                        try_start,
                        catch_parameter,
                        primary_slot,
                        None,
                        &pre_try_defined,
                        &mutated_in_construct,
                    )? {
                        return Ok(false);
                    }
                    out.push(SharedFinallyExitStub {
                        block: stub_block,
                        cleanup_span: (cursor, facts.span_end(*cleanup_bcis.last().unwrap())),
                        transfer_bci,
                        target: Some(succs[0].clone()),
                        standalone,
                        saved_return: None,
                    });
                } else if tail_bcis.len() == cleanup_len + 1
                    && succs.is_empty()
                    && facts.op(*tail_bcis.last().unwrap()) == Some(&Operation::Return)
                    && facts
                        .step(*tail_bcis.last().unwrap())
                        .is_some_and(|step| step.instruction.opcode() == 0xb1)
                {
                    let return_bci = *tail_bcis.last().unwrap();
                    let cleanup_bcis = &tail_bcis[..cleanup_len];
                    if !cleanup_copy_matches_handler(
                        facts,
                        cleanup_bcis,
                        handler_cleanup_bcis,
                        try_start,
                        catch_parameter,
                        primary_slot,
                        None,
                        &pre_try_defined,
                        &mutated_in_construct,
                    )? {
                        return Ok(false);
                    }
                    out.push(SharedFinallyExitStub {
                        block: stub_block,
                        cleanup_span: (cursor, facts.span_end(*cleanup_bcis.last().unwrap())),
                        transfer_bci: return_bci,
                        target: None,
                        standalone,
                        saved_return: None,
                    });
                } else if tail_bcis.len() == cleanup_len + 2
                    && succs.is_empty()
                    && !standalone
                    && let Some(Operation::Load { slot: save_slot }) =
                        facts.op(tail_bcis[cleanup_len])
                    && facts.op(tail_bcis[cleanup_len + 1]) == Some(&Operation::Return)
                {
                    let save_slot = *save_slot;
                    let load_bci = tail_bcis[cleanup_len];
                    let return_bci = tail_bcis[cleanup_len + 1];
                    if save_slot == catch_parameter || save_slot == primary_slot {
                        return Ok(false);
                    }
                    let Some(&save_bci) = block_bcis.iter().rev().find(|bci| **bci < cursor) else {
                        return Ok(false);
                    };
                    if facts.op(save_bci) != Some(&Operation::Store { slot: save_slot }) {
                        return Ok(false);
                    }
                    let (Some(save_step), Some(load_step), Some(ret_step)) = (
                        facts.step(save_bci),
                        facts.step(load_bci),
                        facts.step(return_bci),
                    ) else {
                        return Ok(false);
                    };
                    let save_flows_to_load =
                        save_step
                            .instruction
                            .writes()
                            .iter()
                            .any(|(slot, written)| {
                                *slot == Slot::Local(save_slot)
                                    && load_step.instruction.reads().iter().any(|(rslot, read)| {
                                        *rslot == Slot::Local(save_slot)
                                            && facts.same(*written, *read)
                                    })
                            });
                    let load_flows_to_ret = stack_operands(ret_step.instruction).len() == 1
                        && load_step
                            .instruction
                            .writes()
                            .iter()
                            .any(|(slot, written)| {
                                matches!(slot, Slot::Stack(_))
                                    && stack_operands(ret_step.instruction)
                                        .iter()
                                        .any(|(_, read)| facts.same(*written, *read))
                            });
                    if !save_flows_to_load || !load_flows_to_ret {
                        return Ok(false);
                    }
                    let cleanup_bcis = &tail_bcis[..cleanup_len];
                    if !cleanup_copy_matches_handler(
                        facts,
                        cleanup_bcis,
                        handler_cleanup_bcis,
                        try_start,
                        catch_parameter,
                        primary_slot,
                        Some(save_slot),
                        &pre_try_defined,
                        &mutated_in_construct,
                    )? {
                        return Ok(false);
                    }
                    out.push(SharedFinallyExitStub {
                        block: stub_block,
                        cleanup_span: (cursor, facts.span_end(*cleanup_bcis.last().unwrap())),
                        transfer_bci: return_bci,
                        target: None,
                        standalone: false,
                        saved_return: Some((save_bci, return_bci)),
                    });
                } else {
                    return Ok(false);
                }
                cursor = block_end;
            }
            if cursor != u_end {
                return Ok(false);
            }
        }
        Ok(true)
    };

    let mut try_stubs: Vec<SharedFinallyExitStub> = Vec::new();
    let mut catch_stubs: Vec<SharedFinallyExitStub> = Vec::new();
    if !parse_unprotected_spans(&try_segments, catch_handler_bci, &mut try_stubs)?
        || !parse_unprotected_spans(&catch_segments, finally_handler_bci, &mut catch_stubs)?
    {
        return Ok(None);
    }
    if try_stubs.is_empty() && catch_stubs.is_empty() {
        return Ok(None);
    }

    let owned = facts.blocks_in((start, handler_end));
    let owned_set: BTreeSet<CanonicalBlockId> = owned.iter().cloned().collect();
    let Some(current_node) = facts.view.index_of(current) else {
        return Ok(None);
    };
    let enclosing_loops: Vec<usize> = (0..facts.view.len())
        .filter(|&header| {
            facts
                .view
                .loop_entered_at(header)
                .is_some_and(|natural| natural.blocks().contains(&current_node))
        })
        .collect();
    let after_handler = facts.block_at(handler_end);
    let plan_join = after_handler.as_ref().and_then(|after| {
        let after_node = facts.view.index_of(after)?;
        let inside_enclosing_loops = enclosing_loops.iter().all(|&header| {
            facts
                .view
                .loop_entered_at(header)
                .is_some_and(|natural| natural.blocks().contains(&after_node))
        });
        (inside_enclosing_loops
            && try_stubs
                .iter()
                .chain(catch_stubs.iter())
                .any(|stub| stub.target.as_ref() == Some(after)))
        .then(|| after.clone())
    });

    // Every transfer stub target must lie strictly outside `owned`, and must be either the
    // construct's normal join (`after_handler`) or an enclosing loop's header/latch/exit.
    for stub in try_stubs.iter().chain(catch_stubs.iter()) {
        if let Some(target) = stub.target.as_ref() {
            if owned_set.contains(target) {
                return Ok(None);
            }
            let is_join = plan_join.as_ref() == Some(target);
            if !is_join {
                let Some(target_node) = facts.view.index_of(target) else {
                    return Ok(None);
                };
                let valid_loop_dest = enclosing_loops.iter().any(|&header| {
                    facts.view.loop_entered_at(header).is_some_and(|natural| {
                        target_node == header
                            || natural.latches().contains(&target_node)
                            || !natural.blocks().contains(&target_node)
                    })
                });
                if !valid_loop_dest {
                    return Ok(None);
                }
            }
        }
    }

    // Build exact block partitions and verify canonical edge closure (zero bypasses, zero jumps
    // into protected interiors, zero unaccounted exception edges).
    let try_protected: BTreeSet<CanonicalBlockId> = try_segments
        .iter()
        .flat_map(|&seg| facts.blocks_in(seg))
        .collect();
    let catch_protected: BTreeSet<CanonicalBlockId> = catch_segments
        .iter()
        .flat_map(|&seg| facts.blocks_in(seg))
        .collect();
    let try_standalone: BTreeSet<CanonicalBlockId> = try_stubs
        .iter()
        .filter(|stub| stub.standalone)
        .map(|stub| stub.block.clone())
        .collect();
    let catch_standalone: BTreeSet<CanonicalBlockId> = catch_stubs
        .iter()
        .filter(|stub| stub.standalone)
        .map(|stub| stub.block.clone())
        .collect();
    if !try_protected.contains(current)
        || !catch_protected.contains(&named_block)
        || !try_protected.is_disjoint(&catch_protected)
        || try_protected.contains(&handler_block)
        || catch_protected.contains(&handler_block)
        || try_standalone.contains(&handler_block)
        || catch_standalone.contains(&handler_block)
        || !try_standalone.is_disjoint(&try_protected)
        || !catch_standalone.is_disjoint(&catch_protected)
    {
        return Ok(None);
    }
    for block in &owned {
        if !try_protected.contains(block)
            && !try_standalone.contains(block)
            && !catch_protected.contains(block)
            && !catch_standalone.contains(block)
            && block != &handler_block
        {
            return Ok(None);
        }
    }
    let (Some(named_node), Some(handler_node)) = (
        facts.view.index_of(&named_block),
        facts.view.index_of(&handler_block),
    ) else {
        return Ok(None);
    };
    if !facts.view.predecessors(named_node).is_empty()
        || !facts.view.predecessors(handler_node).is_empty()
    {
        return Ok(None);
    }

    let mut stub_by_block: BTreeMap<&CanonicalBlockId, &SharedFinallyExitStub> = BTreeMap::new();
    for stub in try_stubs.iter().chain(catch_stubs.iter()) {
        if stub_by_block.insert(&stub.block, stub).is_some() {
            return Ok(None);
        }
    }

    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let from_try = try_protected.contains(edge.from());
        let from_catch = catch_protected.contains(edge.from());
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } if from_try => {
                let matching_seg = try_rows.iter().any(|&(ordinal, seg)| {
                    ordinal == handler_ordinal
                        && facts
                            .in_block(edge.from())
                            .iter()
                            .any(|step| seg.0 <= step.bci() && step.bci() < seg.1)
                });
                matching_seg
                    && ((all_named_ordinals.contains(&handler_ordinal)
                        && edge.to() == &named_block)
                        || (try_any_by_segment
                            .values()
                            .any(|row| row.ordinal == handler_ordinal)
                            && edge.to() == &handler_block))
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if from_catch => {
                let matching_seg = catch_rows.iter().any(|&(ordinal, seg)| {
                    ordinal == handler_ordinal
                        && facts
                            .in_block(edge.from())
                            .iter()
                            .any(|step| seg.0 <= step.bci() && step.bci() < seg.1)
                });
                matching_seg && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.from() == &handler_block => {
                binding_row.is_some_and(|row| row.ordinal == handler_ordinal)
                    && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { .. } => {
                !owned_set.contains(edge.from())
                    && edge.to() != &named_block
                    && edge.to() != &handler_block
            }
            CanonicalEdgeKind::Normal => {
                if let Some(stub) = stub_by_block.get(edge.from()) {
                    stub.target.as_ref() == Some(edge.to())
                } else if from_try {
                    try_protected.contains(edge.to()) || try_standalone.contains(edge.to())
                } else if from_catch {
                    catch_protected.contains(edge.to()) || catch_standalone.contains(edge.to())
                } else if edge.from() == &handler_block {
                    false
                } else {
                    !owned_set.contains(edge.to()) || edge.to() == current
                }
            }
            CanonicalEdgeKind::Call { .. } => false,
            CanonicalEdgeKind::Return { .. } => !owned_set.contains(edge.from()),
        };
        if !valid {
            return Ok(None);
        }
    }

    // Choose the canonical `normal_cleanup` rendered once inside `finally { ... }`.
    let canonical_stub = try_stubs
        .iter()
        .find(|stub| plan_join.is_some() && stub.target == plan_join)
        .or_else(|| {
            catch_stubs
                .iter()
                .find(|stub| plan_join.is_some() && stub.target == plan_join)
        })
        .or_else(|| try_stubs.first())
        .or_else(|| catch_stubs.first())
        .expect("at least one verified exit stub");
    let normal_cleanup = canonical_stub.cleanup_span;
    let catch_stub_ref = catch_stubs
        .iter()
        .find(|stub| plan_join.is_some() && stub.target == plan_join)
        .or_else(|| catch_stubs.first())
        .unwrap_or(canonical_stub);
    let catch_cleanup = catch_stub_ref.cleanup_span;
    let transfers = [canonical_stub.transfer_bci, catch_stub_ref.transfer_bci];

    let mut elided_set: BTreeSet<u32> = BTreeSet::new();
    let mut skipped_body_set: BTreeSet<u32> = BTreeSet::new();
    // Elide the entire exceptional `finally` handler block (`astore primary; cleanup; aload; athrow`).
    for &bci in &handler_tail {
        elided_set.insert(bci);
    }
    // Elide all non-rendered exit copies, transfers, and saved-return save/load instructions;
    // skip every exit stub's cleanup+transfer when lowering `try` and `catch`.
    for stub in try_stubs.iter().chain(catch_stubs.iter()) {
        let is_canonical = stub.cleanup_span == normal_cleanup;
        let stub_end = facts.span_end(stub.transfer_bci);
        for bci in facts.bcis((stub.cleanup_span.0, stub_end)) {
            let is_void_return =
                stub.target.is_none() && stub.saved_return.is_none() && bci == stub.transfer_bci;
            if !is_void_return {
                skipped_body_set.insert(bci);
            }
            let in_canonical_cleanup =
                is_canonical && normal_cleanup.0 <= bci && bci < normal_cleanup.1;
            if !in_canonical_cleanup && !is_void_return {
                elided_set.insert(bci);
            }
        }
        if let Some((save_bci, _)) = stub.saved_return {
            elided_set.insert(save_bci);
        }
    }

    let first_try_any_ord = try_any_by_segment[&try_segments[0]].ordinal;
    let first_catch_any_ord = catch_any_by_segment[&catch_segments[0]].ordinal;
    let try_span = (try_start, try_segments.last().unwrap().1);
    let catch_span = (catch_handler_bci, catch_segments.last().unwrap().1);
    let elided_bcis: Vec<u32> = elided_set.into_iter().collect();
    let skipped_body_bcis: Vec<u32> = skipped_body_set.into_iter().collect();

    Ok(Some(Plan {
        shape: Shape::SharedFinally {
            named_rows: all_named_ordinals,
            any_rows: [first_try_any_ord, first_catch_any_ord],
            binding_row: binding_row.map(|row| row.ordinal),
            catch_body: catch_span,
            catch_handler: named_block,
            catch_types,
            catch_parameter,
            normal_cleanup,
            catch_cleanup,
            completion: SharedFinallyCompletion::Joined { transfers },
        },
        lead: (start, try_start),
        body: try_span,
        owned,
        join: plan_join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: Some(NestedFinallyCleanup::FragmentedShared(
            FragmentedSharedFinally {
                try_rows,
                catch_rows,
                try_segments,
                catch_segments,
                try_stubs,
                catch_stubs,
                elided_bcis,
                skipped_body_bcis,
            },
        )),
        facts: all_bcis,
    }))
}

/// A deliberately separate completion contract: the two normal copies end in transfers to one
/// continuation, not in saved values. The old saved-return certificate is left unchanged.
pub(super) fn prove_shared_join_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    if facts.handlers.len() < 3 {
        return Ok(None);
    }
    let named_count = facts
        .handlers
        .iter()
        .take_while(|row| row.catch_type_index.is_some())
        .count();
    if named_count == 0 {
        return Ok(None);
    }
    let named_rows = &facts.handlers[..named_count];
    let (try_any, catch_any, binding_row) = match &facts.handlers[named_count..] {
        [try_any, catch_any] => (try_any, catch_any, None),
        [try_any, catch_any, binding] => (try_any, catch_any, Some(binding)),
        _ => return Ok(None),
    };
    if facts
        .handlers
        .windows(2)
        .any(|pair| pair[0].ordinal + 1 != pair[1].ordinal)
    {
        return Ok(None);
    }
    let first_named = &named_rows[0];
    let mut catch_types = Vec::with_capacity(named_rows.len());
    for row in named_rows {
        let Some(ty) = row.catch_type_index else {
            return Ok(None);
        };
        if (row.start_bci, row.end_bci) != (first_named.start_bci, first_named.end_bci)
            || row.handler_bci != first_named.handler_bci
            || catch_types.contains(&ty)
        {
            return Ok(None);
        }
        catch_types.push(ty);
    }
    let start = current.bci();
    if try_any.catch_type_index.is_some()
        || catch_any.catch_type_index.is_some()
        || (first_named.start_bci, first_named.end_bci) != (try_any.start_bci, try_any.end_bci)
        || first_named.handler_bci != catch_any.start_bci
        || try_any.handler_bci != catch_any.handler_bci
        || !(start <= first_named.start_bci
            && first_named.start_bci < first_named.end_bci
            && first_named.end_bci < first_named.handler_bci
            && first_named.handler_bci < catch_any.end_bci
            && catch_any.end_bci < try_any.handler_bci)
        || !facts
            .in_block(current)
            .iter()
            .any(|instruction| instruction.bci() == first_named.start_bci)
        || binding_row.is_some_and(|row| {
            row.ordinal != catch_any.ordinal + 1
                || row.catch_type_index.is_some()
                || row.start_bci != try_any.handler_bci
                || row.handler_bci != try_any.handler_bci
                || facts.next_bci(row.start_bci) != Some(row.end_bci)
                || !matches!(facts.op(row.start_bci), Some(Operation::Store { .. }))
        })
    {
        return Ok(None);
    }
    let first = first_named.end_bci;
    let second = catch_any.end_bci;
    let handler = try_any.handler_bci;
    let Some(third) = facts.next_bci(handler) else {
        return Ok(None);
    };
    let (
        Some(Operation::Store {
            slot: catch_parameter,
        }),
        Some(Operation::Store { slot: primary_slot }),
    ) = (facts.op(first_named.handler_bci), facts.op(handler))
    else {
        return Ok(None);
    };
    let catch_parameter = *catch_parameter;
    let primary_slot = *primary_slot;
    let field_value = binding_row.is_some()
        && named_rows.len() == 1
        && facts.next_bci(first).and_then(|bci| facts.op(bci)) == Some(&Operation::Duplicate);
    let copies = if field_value {
        let Some(verified) = entry_field_increment_cleanup(facts, [first, second, third])? else {
            return Ok(None);
        };
        verified
    } else {
        let Some(verified) = straight_line_isomorphic_cleanup(
            facts,
            [first, second, third],
            first_named.start_bci,
            catch_parameter,
            handler,
            primary_slot,
        )?
        else {
            return Ok(None);
        };
        verified
    };
    let (Some(first_transfer), Some(second_transfer), Some(primary_load)) = (
        facts.next_bci(copies[0].1),
        facts.next_bci(copies[1].1),
        facts.next_bci(copies[2].1),
    ) else {
        return Ok(None);
    };
    let Some(rethrow) = facts.next_bci(primary_load) else {
        return Ok(None);
    };
    let handler_end = facts.span_end(rethrow);
    if facts.op(first_transfer) != Some(&Operation::Transfer)
        || facts.op(second_transfer) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.next_bci(first_transfer) != Some(first_named.handler_bci)
        || facts.next_bci(second_transfer) != Some(handler)
        || !matches!(
            facts.op(first_named.handler_bci),
            Some(Operation::Store { .. })
        )
        || !matches!(facts.op(handler), Some(Operation::Store { .. }))
        || !matches!(facts.op(primary_load), Some(Operation::Load { .. }))
        || !handler_binding(facts, first_named.handler_bci)
        || !handler_binding(facts, handler)
    {
        return Ok(None);
    }
    let (Some(normal_block), Some(catch_block), Some(handler_block)) = (
        facts.block_of(first).cloned(),
        facts.block_of(second).cloned(),
        facts.block_at(handler),
    ) else {
        return Ok(None);
    };
    if facts
        .bcis((first, facts.span_end(first_transfer)))
        .iter()
        .any(|bci| facts.block_of(*bci) != Some(&normal_block))
        || facts
            .bcis((second, facts.span_end(second_transfer)))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&catch_block))
        || facts
            .bcis((handler, handler_end))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler_block))
        || !facts.view.successor_ids(&handler_block).is_empty()
    {
        return Ok(None);
    }
    let (first_successors, second_successors) = (
        facts.view.successor_ids(&normal_block),
        facts.view.successor_ids(&catch_block),
    );
    let ([join], [second_join]) = (first_successors.as_slice(), second_successors.as_slice())
    else {
        return Ok(None);
    };
    let (Some(normal_node), Some(catch_node), Some(join_node)) = (
        facts.view.index_of(&normal_block),
        facts.view.index_of(&catch_block),
        facts.view.index_of(join),
    ) else {
        return Ok(None);
    };
    let join_preds = facts.view.predecessors(join_node);
    if join != second_join
        || normal_node == catch_node
        || join.bci() != handler_end
        || facts.block_at(handler_end).as_ref() != Some(join)
        || join_preds.len() != 2
        || !join_preds.contains(&normal_node)
        || !join_preds.contains(&catch_node)
    {
        return Ok(None);
    }
    let value_saves = if field_value {
        let Some(saves) = shared_joined_boolean_value(facts, first_named, catch_any, join)? else {
            return Ok(None);
        };
        Some(saves)
    } else {
        None
    };
    let (Some(store), Some(load), Some(throw)) = (
        facts.step(handler),
        facts.step(primary_load),
        facts.step(rethrow),
    ) else {
        return Ok(None);
    };
    if !store.instruction.writes().iter().any(|(_, written)| {
        load.instruction
            .reads()
            .iter()
            .any(|(_, read)| facts.same(*written, *read))
    }) || !load.instruction.writes().iter().any(|(slot, written)| {
        matches!(slot, Slot::Stack(_))
            && stack_operands(throw.instruction)
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
    }) || stack_operands(throw.instruction).len() != 1
    {
        return Ok(None);
    }
    // The joined value's slot has no store beside its two saves: the census below already walks
    // the statement's whole extent once, so it counts the slot's stores as it charges each one.
    let joined_slot = value_saves.map(|saves| match facts.op(saves[0]) {
        Some(Operation::Store { slot }) => *slot,
        _ => unreachable!(),
    });
    let named_ordinals: Vec<u32> = named_rows.iter().map(|row| row.ordinal).collect();
    let mut expected_try_ordinals = named_ordinals.clone();
    expected_try_ordinals.push(try_any.ordinal);
    let mut joined_stores = 0;
    for bci in facts.bcis((start, handler_end)) {
        facts.charge(bci)?;
        if joined_slot.is_some_and(|slot| {
            matches!(facts.op(bci), Some(Operation::Store { slot: filled }) if *filled == slot)
        }) {
            joined_stores += 1;
        }
        let expected: &[u32] = if first_named.start_bci <= bci && bci < first_named.end_bci {
            expected_try_ordinals.as_slice()
        } else if catch_any.start_bci <= bci && bci < catch_any.end_bci {
            std::slice::from_ref(&catch_any.ordinal)
        } else if let Some(row) = binding_row.filter(|_| bci == handler) {
            std::slice::from_ref(&row.ordinal)
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (!expected.is_empty() && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }
    if joined_slot.is_some() && joined_stores != 2 {
        return Ok(None);
    }
    let protected = facts.blocks_in((first_named.start_bci, first_named.end_bci));
    let catch = facts.blocks_in((catch_any.start_bci, catch_any.end_bci));
    let Some(named_block) = facts.row_handler(first_named) else {
        return Ok(None);
    };
    let Some(named_node) = facts.view.index_of(&named_block) else {
        return Ok(None);
    };
    if !facts.view.predecessors(named_node).is_empty() {
        return Ok(None);
    }
    if named_block.bci() != first_named.handler_bci
        || named_rows
            .iter()
            .any(|row| facts.row_handler(row).as_ref() != Some(&named_block))
        || facts.row_handler(try_any).as_ref() != Some(&handler_block)
        || facts.row_handler(catch_any).as_ref() != Some(&handler_block)
        || binding_row.is_some_and(|row| facts.row_handler(row).as_ref() != Some(&handler_block))
        || binding_row.is_some_and(|row| {
            !facts.canonical.edges().iter().any(|edge| {
                edge.from() == &handler_block
                    && edge.to() == &handler_block
                    && matches!(edge.kind(), CanonicalEdgeKind::Exception { handler_ordinal }
                        if handler_ordinal == row.ordinal)
            })
        })
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let from_try = protected.contains(edge.from());
        let from_catch = catch.contains(edge.from());
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } if from_try => {
                (named_ordinals.contains(&handler_ordinal) && edge.to() == &named_block)
                    || (handler_ordinal == try_any.ordinal && edge.to() == &handler_block)
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if from_catch => {
                handler_ordinal == catch_any.ordinal && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { handler_ordinal }
                if binding_row.is_some_and(|row| handler_ordinal == row.ordinal) =>
            {
                edge.from() == &handler_block && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { .. } => {
                edge.to() != &named_block
                    && edge.to() != &handler_block
                    && ![&normal_block, &catch_block, &handler_block].contains(&edge.from())
            }
            CanonicalEdgeKind::Normal
                if edge.from() == &normal_block || edge.from() == &catch_block =>
            {
                edge.to() == join
            }
            CanonicalEdgeKind::Normal if from_try => {
                protected.contains(edge.to()) || edge.to() == &normal_block
            }
            CanonicalEdgeKind::Normal if from_catch => {
                catch.contains(edge.to()) || edge.to() == &catch_block
            }
            CanonicalEdgeKind::Normal => {
                edge.to() != &normal_block
                    && edge.to() != &catch_block
                    && edge.to() != &handler_block
                    && (!protected.contains(edge.to()) || edge.to() == current)
                    && !catch.contains(edge.to())
            }
            CanonicalEdgeKind::Call { .. } => false,
            CanonicalEdgeKind::Return { .. } => {
                ![&normal_block, &catch_block, &handler_block].contains(&edge.from())
            }
        };
        if !valid {
            return Ok(None);
        }
    }
    let owned = facts.blocks_in((start, handler_end));
    let origins = facts.bcis((start, handler_end));
    Ok(Some(Plan {
        shape: Shape::SharedFinally {
            named_rows: named_ordinals,
            any_rows: [try_any.ordinal, catch_any.ordinal],
            binding_row: binding_row.map(|row| row.ordinal),
            catch_body: (catch_any.start_bci, catch_any.end_bci),
            catch_handler: named_block,
            catch_types,
            catch_parameter,
            normal_cleanup: (first, facts.span_end(copies[0].1)),
            catch_cleanup: (second, facts.span_end(copies[1].1)),
            completion: if let Some(saves) = value_saves {
                SharedFinallyCompletion::JoinedValue {
                    transfers: [first_transfer, second_transfer],
                    saves,
                }
            } else {
                SharedFinallyCompletion::Joined {
                    transfers: [first_transfer, second_transfer],
                }
            },
        },
        lead: (start, first_named.start_bci),
        body: (first_named.start_bci, first_named.end_bci),
        owned,
        join: Some(join.clone()),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// Prove the Java 8 shared-cleanup layout as one unit. The rows and all three copies are
/// inseparable: accepting just the try row would put the catch's normal completion outside the
/// source `finally`, while accepting just the two normal copies would lose exceptional cleanup.
pub(super) fn prove_shared_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
    chains: Option<&crate::concat::Plan>,
) -> Result<Option<Plan>, StopReason> {
    if facts.handlers.len() < 3 {
        return Ok(None);
    }
    let named_count = facts
        .handlers
        .iter()
        .take_while(|row| row.catch_type_index.is_some())
        .count();
    if named_count == 0 {
        return Ok(None);
    }
    let named_rows = &facts.handlers[..named_count];
    let [try_any, catch_any] = &facts.handlers[named_count..] else {
        return Ok(None);
    };
    if facts
        .handlers
        .windows(2)
        .any(|pair| pair[0].ordinal + 1 != pair[1].ordinal)
    {
        return Ok(None);
    }
    let named = &named_rows[0];
    let mut catch_types = Vec::with_capacity(named_rows.len());
    for row in named_rows {
        let Some(ty) = row.catch_type_index else {
            return Ok(None);
        };
        if (row.start_bci, row.end_bci) != (named.start_bci, named.end_bci)
            || row.handler_bci != named.handler_bci
            || catch_types.contains(&ty)
        {
            return Ok(None);
        }
        catch_types.push(ty);
    }
    let start = current.bci();
    let protected = (named.start_bci, named.end_bci);
    if try_any.catch_type_index.is_some()
        || catch_any.catch_type_index.is_some()
        || named.start_bci != try_any.start_bci
        || named.end_bci != try_any.end_bci
        || named.handler_bci != catch_any.start_bci
        || try_any.handler_bci != catch_any.handler_bci
        || named.start_bci >= named.end_bci
        || catch_any.start_bci >= catch_any.end_bci
        || !facts
            .in_block(current)
            .iter()
            .any(|instruction| instruction.bci() == named.start_bci)
    {
        return Ok(None);
    }
    let first_start = named.end_bci;
    let second_start = catch_any.end_bci;
    let third_handler = try_any.handler_bci;
    let Some(first_cleanup) = shared_cleanup_span(facts, first_start) else {
        return Ok(None);
    };
    let Some(second_cleanup) = shared_cleanup_span(facts, second_start) else {
        return Ok(None);
    };
    let Some(third_start) = facts.next_bci(third_handler) else {
        return Ok(None);
    };
    let Some(third_cleanup) = shared_cleanup_span(facts, third_start) else {
        return Ok(None);
    };
    let (Some(first_save), Some(second_save)) = (
        facts.previous_bci(first_start),
        facts.previous_bci(second_start),
    ) else {
        return Ok(None);
    };
    let Some(first_load) = facts.next_bci(first_cleanup.1) else {
        return Ok(None);
    };
    let Some(first_return) = facts.next_bci(first_load) else {
        return Ok(None);
    };
    let Some(second_load) = facts.next_bci(second_cleanup.1) else {
        return Ok(None);
    };
    let Some(second_return) = facts.next_bci(second_load) else {
        return Ok(None);
    };
    let Some(primary_load) = facts.next_bci(third_cleanup.1) else {
        return Ok(None);
    };
    let Some(rethrow) = facts.next_bci(primary_load) else {
        return Ok(None);
    };
    let handler_end = facts.span_end(rethrow);
    if facts.next_bci(first_return) != Some(named.handler_bci)
        || facts.next_bci(second_return) != Some(third_handler)
        || first_save < protected.0
        || second_save < catch_any.start_bci
        || third_handler <= second_start
        || named_rows.iter().any(|row| {
            facts.row_handler(row).as_ref().map(CanonicalBlockId::bci) != Some(named.handler_bci)
        })
        || facts
            .row_handler(try_any)
            .as_ref()
            .map(CanonicalBlockId::bci)
            != Some(third_handler)
        || facts
            .row_handler(catch_any)
            .as_ref()
            .map(CanonicalBlockId::bci)
            != Some(third_handler)
    {
        return Ok(None);
    }
    let named_ordinals: Vec<u32> = named_rows.iter().map(|row| row.ordinal).collect();
    let mut expected_try_ordinals = named_ordinals.clone();
    expected_try_ordinals.push(try_any.ordinal);
    for bci in facts.bcis((start, handler_end)) {
        facts.charge(bci)?;
        let expected: &[u32] = if protected.0 <= bci && bci < protected.1 {
            expected_try_ordinals.as_slice()
        } else if catch_any.start_bci <= bci && bci < catch_any.end_bci {
            std::slice::from_ref(&catch_any.ordinal)
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
        {
            return Ok(None);
        }
        if (protected.0 <= bci && bci < protected.1
            || catch_any.start_bci <= bci && bci < catch_any.end_bci)
            && facts.op(bci) == Some(&Operation::Return)
        {
            // A return inside either protected range completes before the copy that this
            // certificate would replace with source `finally`.
            return Ok(None);
        }
    }
    if !shared_cleanup_copies(facts, [first_cleanup, second_cleanup, third_cleanup])? {
        return Ok(None);
    }
    let (
        Some(Operation::Store { slot: normal_slot }),
        Some(Operation::Load {
            slot: normal_loaded,
        }),
        Some(Operation::Store {
            slot: catch_parameter,
        }),
        Some(Operation::Store { slot: catch_slot }),
        Some(Operation::Load { slot: catch_loaded }),
        Some(Operation::Store { slot: primary_slot }),
        Some(Operation::Load {
            slot: primary_loaded,
        }),
    ) = (
        facts.op(first_save),
        facts.op(first_load),
        facts.op(named.handler_bci),
        facts.op(second_save),
        facts.op(second_load),
        facts.op(third_handler),
        facts.op(primary_load),
    )
    else {
        return Ok(None);
    };
    if normal_slot != normal_loaded
        || catch_slot != catch_loaded
        || primary_slot != primary_loaded
        || catch_parameter == catch_slot
        || facts.op(first_return) != Some(&Operation::Return)
        || facts.op(second_return) != Some(&Operation::Return)
        || facts.op(rethrow) != Some(&Operation::Throw)
    {
        return Ok(None);
    }
    // A saved value is evaluated before its finally copy. A literal needs only its direct stack
    // flow; the catch's concat additionally needs the *same* complete chain already proved by
    // concat::Plan, wholly inside the catch-all protected range.
    for save in [first_save, second_save] {
        let Some(producer) = facts.previous_bci(save) else {
            return Ok(None);
        };
        let (Some(pushed), Some(stored)) = (facts.step(producer), facts.step(save)) else {
            return Ok(None);
        };
        let outputs: Vec<_> = pushed
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        let inputs = stack_operands(stored.instruction);
        let producer_proved = match facts.op(producer) {
            Some(Operation::Push(_)) => true,
            Some(Operation::Invoke(_)) if save == second_save => {
                if let Some(chain) = chains.and_then(|plan| plan.value_at(producer)) {
                    let chain_end = facts.span_end(chain.tail);
                    let span: std::collections::BTreeSet<_> =
                        facts.bcis((chain.head, chain_end)).into_iter().collect();
                    chain.tail == producer
                        && catch_any.start_bci <= chain.head
                        && chain_end <= catch_any.end_bci
                        && chain.owned == span
                } else {
                    false
                }
            }
            _ => false,
        };
        if !producer_proved
            || outputs.len() != 1
            || inputs.len() != 1
            || !facts.same(outputs[0].1, inputs[0].1)
        {
            return Ok(None);
        }
        let mut consumers = 0;
        for bci in facts.bcis((start, handler_end)) {
            facts.charge(bci)?;
            if facts.step(bci).is_some_and(|step| {
                stack_operands(step.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(outputs[0].1, *read))
            }) {
                consumers += 1;
            }
        }
        if consumers != 1 {
            return Ok(None);
        }
    }
    // The saved values and the received throwable, rather than merely their slot numbers, are
    // the values each terminal instruction must consume after cleanup.
    for (store, load, terminal) in [
        (first_save, first_load, first_return),
        (second_save, second_load, second_return),
        (third_handler, primary_load, rethrow),
    ] {
        let (Some(store), Some(load), Some(terminal)) =
            (facts.step(store), facts.step(load), facts.step(terminal))
        else {
            return Ok(None);
        };
        if !store.instruction.writes().iter().any(|(_, written)| {
            load.instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        }) || !load.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(terminal.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        }) || stack_operands(terminal.instruction).len() != 1
        {
            return Ok(None);
        }
    }
    let Some(normal_block) = facts.block_of(first_start).cloned() else {
        return Ok(None);
    };
    let Some(catch_block) = facts.block_of(second_start).cloned() else {
        return Ok(None);
    };
    let Some(handler_block) = facts.block_at(third_handler) else {
        return Ok(None);
    };
    if facts
        .bcis((first_start, facts.span_end(first_cleanup.1)))
        .iter()
        .chain(&[first_load, first_return])
        .any(|bci| facts.block_of(*bci) != Some(&normal_block))
        || facts
            .bcis((second_start, facts.span_end(second_cleanup.1)))
            .iter()
            .chain(&[second_load, second_return])
            .any(|bci| facts.block_of(*bci) != Some(&catch_block))
        || facts
            .bcis((third_handler, facts.span_end(third_cleanup.1)))
            .iter()
            .chain(&[primary_load, rethrow])
            .any(|bci| facts.block_of(*bci) != Some(&handler_block))
        || !facts.view.successor_ids(&normal_block).is_empty()
        || !facts.view.successor_ids(&catch_block).is_empty()
        || !facts.view.successor_ids(&handler_block).is_empty()
    {
        return Ok(None);
    }
    let protected_blocks = facts.blocks_in(protected);
    let catch_blocks = facts.blocks_in((catch_any.start_bci, catch_any.end_bci));
    let Some(named_handler) = facts.row_handler(named) else {
        return Ok(None);
    };
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        for edge in facts
            .canonical
            .edges()
            .iter()
            .filter(|edge| edge.from() == block.id())
        {
            facts.charge(block.id().bci())?;
            let from_try = protected_blocks.contains(block.id());
            let from_catch = catch_blocks.contains(block.id());
            let valid = match edge.kind() {
                CanonicalEdgeKind::Exception { handler_ordinal } if from_try => {
                    (named_ordinals.contains(&handler_ordinal) && edge.to() == &named_handler)
                        || (handler_ordinal == try_any.ordinal && edge.to() == &handler_block)
                }
                CanonicalEdgeKind::Exception { handler_ordinal } if from_catch => {
                    handler_ordinal == catch_any.ordinal && edge.to() == &handler_block
                }
                CanonicalEdgeKind::Exception { .. } => {
                    edge.to() != &named_handler
                        && edge.to() != &handler_block
                        && ![&normal_block, &catch_block, &handler_block].contains(&block.id())
                }
                CanonicalEdgeKind::Normal if from_try => {
                    protected_blocks.contains(edge.to()) || edge.to() == &normal_block
                }
                CanonicalEdgeKind::Normal if from_catch => {
                    catch_blocks.contains(edge.to()) || edge.to() == &catch_block
                }
                CanonicalEdgeKind::Normal => {
                    edge.to() != &normal_block
                        && edge.to() != &catch_block
                        && edge.to() != &handler_block
                }
                CanonicalEdgeKind::Call { .. } => false,
                CanonicalEdgeKind::Return { .. } => {
                    block.id() == &normal_block || block.id() == &catch_block
                }
            };
            if !valid {
                return Ok(None);
            }
        }
    }
    let owned = facts.blocks_in((start, handler_end));
    let origins = facts.bcis((start, handler_end));
    Ok(Some(Plan {
        shape: Shape::SharedFinally {
            named_rows: named_ordinals,
            any_rows: [try_any.ordinal, catch_any.ordinal],
            binding_row: None,
            catch_body: (catch_any.start_bci, catch_any.end_bci),
            catch_handler: named_handler,
            catch_types,
            catch_parameter: *catch_parameter,
            normal_cleanup: (first_start, facts.span_end(first_cleanup.1)),
            catch_cleanup: (second_start, facts.span_end(second_cleanup.1)),
            completion: SharedFinallyCompletion::SavedReturns([
                (first_save, first_return),
                (second_save, second_return),
            ]),
        },
        lead: (start, protected.0),
        body: protected,
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// Four copies of the same instance call, each with a fresh, uniquely consumed receiver from
/// the method's entry local. The member is compared as a resolved operation, never by its name.
fn segmented_cleanup_copies(
    facts: &mut Facts<'_>,
    starts: [u32; 4],
) -> Result<Option<[(u32, u32); 4]>, StopReason> {
    let mut spans = [(0, 0); 4];
    let mut member: Option<Operation> = None;
    for (index, start) in starts.into_iter().enumerate() {
        let Some(invoke) = facts.next_bci(start) else {
            return Ok(None);
        };
        facts.charge(start)?;
        facts.charge(invoke)?;
        let (Some(load), Some(call)) = (facts.step(start), facts.step(invoke)) else {
            return Ok(None);
        };
        let Some(Operation::Invoke(target)) = facts.op(invoke) else {
            return Ok(None);
        };
        if facts.op(start) != Some(&Operation::Load { slot: 0 })
            || load.instruction.opcode() != 0x2a
            || target.kind() != InvokeKind::Virtual
            || target.descriptor() != "()V"
            || member
                .as_ref()
                .is_some_and(|prior| prior != facts.op(invoke).unwrap())
            || load.instruction.reads().len() != 1
            || !matches!(
                facts
                    .ssa
                    .value(facts.resolve(load.instruction.reads()[0].1))
                    .def(),
                Definition::Entry {
                    slot: Slot::Local(0),
                    ..
                }
            )
            || load.instruction.writes().len() != 1
            || !matches!(load.instruction.writes()[0].0, Slot::Stack(_))
            || stack_operands(call.instruction).len() != 1
            || !facts.same(
                load.instruction.writes()[0].1,
                stack_operands(call.instruction)[0].1,
            )
            || call
                .instruction
                .writes()
                .iter()
                .any(|(slot, _)| matches!(slot, Slot::Stack(_)))
        {
            return Ok(None);
        }
        let mut consumers = 0;
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if let Some(step) = facts.step(bci) {
                consumers += stack_operands(step.instruction)
                    .iter()
                    .filter(|(_, read)| facts.same(*read, load.instruction.writes()[0].1))
                    .count();
            }
        }
        if consumers != 1 {
            return Ok(None);
        }
        member = facts.op(invoke).cloned();
        spans[index] = (start, facts.span_end(invoke));
    }
    Ok(Some(spans))
}

/// Exactly two named segments, two matching catch-all segments and one catch-body row.
/// No caller can combine this with a three-row certificate and claim the shared handler twice.
pub(super) fn prove_segmented_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [named_first, named_second, any_first, any_second, catch_any] = facts.handlers else {
        return Ok(None);
    };
    let rows = [named_first, named_second, any_first, any_second, catch_any];
    if rows
        .windows(2)
        .any(|pair| pair[0].ordinal + 1 != pair[1].ordinal)
        || named_first.catch_type_index.is_none()
        || named_second.catch_type_index != named_first.catch_type_index
        || rows[2..].iter().any(|row| row.catch_type_index.is_some())
        || named_first.handler_bci != named_second.handler_bci
        || any_first.handler_bci != any_second.handler_bci
        || any_first.handler_bci != catch_any.handler_bci
        || (named_first.start_bci, named_first.end_bci) != (any_first.start_bci, any_first.end_bci)
        || (named_second.start_bci, named_second.end_bci)
            != (any_second.start_bci, any_second.end_bci)
        || !(current.bci() == named_first.start_bci
            && named_first.start_bci < named_first.end_bci
            && named_first.end_bci < named_second.start_bci
            && named_second.start_bci < named_second.end_bci
            && named_second.end_bci < named_first.handler_bci
            && named_first.handler_bci == catch_any.start_bci
            && catch_any.start_bci < catch_any.end_bci
            && catch_any.end_bci < any_first.handler_bci)
        || !facts
            .in_block(current)
            .iter()
            .any(|instruction| instruction.bci() == named_first.start_bci)
    {
        return Ok(None);
    }
    let segments = [
        (named_first.start_bci, named_first.end_bci),
        (named_second.start_bci, named_second.end_bci),
    ];
    let early_start = segments[0].1;
    let normal_start = segments[1].1;
    let catch_start = catch_any.end_bci;
    let handler = any_first.handler_bci;
    let Some(exceptional_start) = facts.next_bci(handler) else {
        return Ok(None);
    };
    let Some(cleanup) = segmented_cleanup_copies(
        facts,
        [early_start, normal_start, catch_start, exceptional_start],
    )?
    else {
        return Ok(None);
    };
    let [early_return, normal_transfer, catch_transfer, load] = cleanup.map(|span| span.1);
    let Some(rethrow) = facts.next_bci(load) else {
        return Ok(None);
    };
    let end = facts.span_end(rethrow);
    if facts.op(early_return) != Some(&Operation::Return)
        || facts.op(normal_transfer) != Some(&Operation::Transfer)
        || facts.op(catch_transfer) != Some(&Operation::Transfer)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.next_bci(early_return) != Some(segments[1].0)
        || facts.next_bci(normal_transfer) != Some(named_first.handler_bci)
        || facts.next_bci(catch_transfer) != Some(handler)
        || !handler_binding(facts, named_first.handler_bci)
        || !handler_binding(facts, handler)
    {
        return Ok(None);
    }
    let (
        Some(named_block),
        Some(handler_block),
        Some(early_block),
        Some(normal_block),
        Some(catch_block),
    ) = (
        facts.row_handler(named_first),
        facts.row_handler(any_first),
        facts.block_of(early_start).cloned(),
        facts.block_of(normal_start).cloned(),
        facts.block_of(catch_start).cloned(),
    )
    else {
        return Ok(None);
    };
    if named_block.bci() != named_first.handler_bci
        || handler_block.bci() != handler
        || facts.row_handler(named_second) != Some(named_block.clone())
        || facts.row_handler(any_second) != Some(handler_block.clone())
        || facts.row_handler(catch_any) != Some(handler_block.clone())
        || facts.block_of(early_return) != Some(&early_block)
        || early_block.bci() != early_start
        || normal_block.bci() != normal_start
        || facts.block_of(normal_transfer) != Some(&normal_block)
        || facts.block_of(catch_transfer) != Some(&catch_block)
        || facts.block_of(rethrow) != Some(&handler_block)
        || !facts.view.successor_ids(&early_block).is_empty()
        || !facts.view.successor_ids(&handler_block).is_empty()
        || facts
            .step(early_return)
            .is_none_or(|step| !step.instruction.reads().is_empty())
    {
        return Ok(None);
    }
    let (normal_successors, catch_successors) = (
        facts.view.successor_ids(&normal_block),
        facts.view.successor_ids(&catch_block),
    );
    let ([join], [catch_join]) = (normal_successors.as_slice(), catch_successors.as_slice()) else {
        return Ok(None);
    };
    if join != catch_join
        || join.bci() != end
        || facts.block_at(end).as_ref() != Some(join)
        || facts
            .view
            .index_of(join)
            .is_none_or(|index| facts.view.predecessors(index).len() != 2)
        || facts.view.index_of(&early_block).is_none_or(|index| {
            facts.view.predecessors(index).len() != 1
                || !facts.blocks_in(segments[0]).iter().any(|block| {
                    facts
                        .view
                        .index_of(block)
                        .is_some_and(|from| facts.view.predecessors(index).contains(&from))
                })
        })
    {
        return Ok(None);
    }
    let (Some(store), Some(loaded), Some(thrown)) =
        (facts.step(handler), facts.step(load), facts.step(rethrow))
    else {
        return Ok(None);
    };
    let (Some(Operation::Store { slot: saved }), Some(Operation::Load { slot: loaded_slot })) =
        (facts.op(handler), facts.op(load))
    else {
        return Ok(None);
    };
    if saved != loaded_slot
        || !store.instruction.writes().iter().any(|(_, written)| {
            loaded
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*written, *read))
        })
        || !loaded.instruction.writes().iter().any(|(slot, written)| {
            matches!(slot, Slot::Stack(_))
                && stack_operands(thrown.instruction)
                    .iter()
                    .any(|(_, read)| facts.same(*written, *read))
        })
        || stack_operands(thrown.instruction).len() != 1
    {
        return Ok(None);
    }
    for bci in facts.bcis((current.bci(), end)) {
        facts.charge(bci)?;
        let expected: &[u32] = if segments[0].0 <= bci && bci < segments[0].1 {
            &[named_first.ordinal, any_first.ordinal]
        } else if segments[1].0 <= bci && bci < segments[1].1 {
            &[named_second.ordinal, any_second.ordinal]
        } else if catch_any.start_bci <= bci && bci < catch_any.end_bci {
            &[catch_any.ordinal]
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (!expected.is_empty() && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }
    let first = facts.blocks_in(segments[0]);
    let second = facts.blocks_in(segments[1]);
    let caught = facts.blocks_in((catch_any.start_bci, catch_any.end_bci));
    let protected = first.iter().chain(&second).collect::<BTreeSet<_>>();
    let catch = caught.into_iter().collect::<BTreeSet<_>>();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let from_first = first.contains(edge.from());
        let from_second = second.contains(edge.from());
        let from_catch = catch.contains(edge.from());
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } if from_first => {
                (handler_ordinal == named_first.ordinal && edge.to() == &named_block)
                    || (handler_ordinal == any_first.ordinal && edge.to() == &handler_block)
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if from_second => {
                (handler_ordinal == named_second.ordinal && edge.to() == &named_block)
                    || (handler_ordinal == any_second.ordinal && edge.to() == &handler_block)
            }
            CanonicalEdgeKind::Exception { handler_ordinal } if from_catch => {
                handler_ordinal == catch_any.ordinal && edge.to() == &handler_block
            }
            CanonicalEdgeKind::Exception { .. } => {
                edge.to() != &named_block
                    && edge.to() != &handler_block
                    && !protected.contains(&edge.to())
                    && !catch.contains(edge.to())
                    && ![&early_block, &normal_block, &catch_block, &handler_block]
                        .contains(&edge.from())
            }
            CanonicalEdgeKind::Normal
                if edge.from() == &normal_block || edge.from() == &catch_block =>
            {
                edge.to() == join
            }
            CanonicalEdgeKind::Normal if from_first => {
                first.contains(edge.to()) || edge.to() == &early_block || second.contains(edge.to())
            }
            CanonicalEdgeKind::Normal if from_second => {
                second.contains(edge.to()) || edge.to() == &normal_block
            }
            CanonicalEdgeKind::Normal if from_catch => {
                catch.contains(edge.to()) || edge.to() == &catch_block
            }
            CanonicalEdgeKind::Normal => {
                edge.to() != &named_block
                    && edge.to() != &handler_block
                    && edge.to() != &early_block
                    && edge.to() != &normal_block
                    && edge.to() != &catch_block
                    && !protected.contains(&edge.to())
                    && !catch.contains(edge.to())
            }
            CanonicalEdgeKind::Call { .. } => false,
            CanonicalEdgeKind::Return { .. } => edge.from() == &early_block,
        };
        if !valid {
            return Ok(None);
        }
    }
    let mut owned = facts.blocks_in((current.bci(), end));
    owned.sort_by_key(CanonicalBlockId::bci);
    owned.dedup();
    let origins = facts.bcis((current.bci(), end));
    let Some(Operation::Store {
        slot: catch_parameter,
    }) = facts.op(named_first.handler_bci)
    else {
        return Ok(None);
    };
    Ok(Some(Plan {
        shape: Shape::SegmentedFinally {
            rows: rows.map(|row| row.ordinal),
            segments,
            catch_body: (catch_any.start_bci, catch_any.end_bci),
            catch_handler: named_block,
            catch_type: named_first.catch_type_index.unwrap(),
            catch_parameter: *catch_parameter,
            cleanup,
            early_return,
            transfers: [normal_transfer, catch_transfer],
        },
        lead: (current.bci(), segments[0].0),
        body: (segments[0].0, segments[1].1),
        owned,
        join: Some(join.clone()),
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// The TestFinally3 lowering: a null-lead conditional body with an early `return null`, compiled
/// as a segmented two-row table whose gap is the early return's own cleanup. The two `any` rows
/// share one handler and neither covers it — the early-return block sits between the ranges, so
/// its close copy, the normal tail's and the handler's are all unguarded, and a cleanup throw
/// replaces the completion on every path. The lead's `aconst_null; astore s` initialises the slot
/// all three copies' arguments read; the protected body assigns the same slot; the two returns
/// read one value slot — the early one the lead-style `null` literal the protected range ends in,
/// the normal one the body's own producer. Every instruction start, edge and exception row is
/// read from this run's facts before the copies can fold into one `finally`.
pub(super) fn prove_segmented_null_lead_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [first_row, second_row] = facts.handlers else {
        return Ok(None);
    };
    // Entry: two consecutive catch-all rows over one handler, a gap between the protected
    // ranges, and no row over the handler itself. Every other two-row shape carries a
    // self-protecting binding row, a resource, or a loop — none reaches past this test.
    if first_row.catch_type_index.is_some()
        || second_row.catch_type_index.is_some()
        || second_row.ordinal != first_row.ordinal + 1
        || first_row.handler_bci != second_row.handler_bci
        || first_row.start_bci >= first_row.end_bci
        || first_row.end_bci >= second_row.start_bci
        || second_row.start_bci >= second_row.end_bci
        || second_row.end_bci > first_row.handler_bci
        || facts.order.len() > 64
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let (body_start, early_start, body_restart, body_end, handler_start) = (
        first_row.start_bci,
        first_row.end_bci,
        second_row.start_bci,
        second_row.end_bci,
        first_row.handler_bci,
    );
    let Some(&last_bci) = facts.order.last() else {
        return Ok(None);
    };
    let method_end = facts.span_end(last_bci);
    // The lead is the statement's own block opening: exactly `[aconst_null, astore s]`.
    let lead = facts.bcis((current.bci(), body_start));
    let [lead_push, lead_store] = lead.as_slice() else {
        return Ok(None);
    };
    if *lead_push != current.bci()
        || !matches!(
            facts.op(*lead_push),
            Some(Operation::Push(crate::facts::ConstantValue::Null))
        )
    {
        return Ok(None);
    }
    let Some(Operation::Store { slot }) = facts.op(*lead_store) else {
        return Ok(None);
    };
    let slot = *slot;
    if slot == 0 {
        return Ok(None);
    }
    // The gap is the early return's own block: exactly `[aload s, invoke, aload v, areturn]`,
    // and the `areturn` is the protected range's next instruction — the gap holds nothing else.
    let gap = facts.bcis((early_start, body_restart));
    let [gap_load, gap_call, gap_value_load, gap_return] = gap.as_slice() else {
        return Ok(None);
    };
    if facts.next_bci(*gap_return) != Some(body_restart)
        || facts.op(*gap_return) != Some(&Operation::Return)
    {
        return Ok(None);
    }
    let Some(Operation::Load { slot: gap_read }) = facts.op(*gap_load) else {
        return Ok(None);
    };
    if *gap_read != slot {
        return Ok(None);
    }
    let Some(cleanup_target) = (match facts.op(*gap_call) {
        Some(Operation::Invoke(target)) if target.kind() == InvokeKind::Static => {
            Some(target.clone())
        }
        _ => None,
    }) else {
        return Ok(None);
    };
    let Some(Operation::Load { slot: value_slot }) = facts.op(*gap_value_load) else {
        return Ok(None);
    };
    let value_slot = *value_slot;
    if value_slot == slot {
        return Ok(None);
    }
    // The early return's saved value is the protected range's own tail: `[aconst_null, astore v]`.
    let Some(early_store) = facts.previous_bci(*gap_load) else {
        return Ok(None);
    };
    let Some(early_push) = facts.previous_bci(early_store) else {
        return Ok(None);
    };
    if early_store < body_start
        || !matches!(
            facts.op(early_push),
            Some(Operation::Push(crate::facts::ConstantValue::Null))
        )
    {
        return Ok(None);
    }
    if !matches!(
        facts.op(early_store),
        Some(Operation::Store {
            slot: early_saved,
            ..
        }) if *early_saved == value_slot
    ) {
        return Ok(None);
    }
    // The normal completion is the same copy again, then the saved value's own return.
    let normal = facts.bcis((body_end, handler_start));
    let [normal_load, normal_call, normal_value_load, normal_return] = normal.as_slice() else {
        return Ok(None);
    };
    if facts.next_bci(*normal_return) != Some(handler_start)
        || facts.op(*normal_return) != Some(&Operation::Return)
    {
        return Ok(None);
    }
    if !matches!(facts.op(*normal_load), Some(Operation::Load { slot: read }) if *read == slot)
        || !matches!(facts.op(*normal_call), Some(Operation::Invoke(target)) if *target == cleanup_target)
        || !matches!(facts.op(*normal_value_load), Some(Operation::Load { slot: read }) if *read == value_slot)
    {
        return Ok(None);
    }
    // The normal return's saved value is the body's own producer, stored just before the tail —
    // and not another `null` literal, which is the early return's value and no other's.
    let Some(normal_save_store) = facts.previous_bci(*normal_load) else {
        return Ok(None);
    };
    if normal_save_store < body_restart
        || !matches!(facts.op(normal_save_store), Some(Operation::Store { slot: saved, .. }) if *saved == value_slot)
    {
        return Ok(None);
    }
    let handler = facts.bcis((handler_start, method_end));
    let [
        primary_store,
        handler_load,
        handler_call,
        handler_throw_load,
        rethrow,
    ] = handler.as_slice()
    else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: thrown_slot }) = facts.op(*primary_store) else {
        return Ok(None);
    };
    let thrown_slot = *thrown_slot;
    if thrown_slot == slot
        || thrown_slot == value_slot
        || facts.op(*rethrow) != Some(&Operation::Throw)
        || facts.next_bci(*rethrow).is_some()
        || !matches!(facts.op(*handler_load), Some(Operation::Load { slot: read }) if *read == slot)
        || !matches!(facts.op(*handler_call), Some(Operation::Invoke(target)) if *target == cleanup_target)
        || !matches!(facts.op(*handler_throw_load), Some(Operation::Load { slot: read }) if *read == thrown_slot)
    {
        return Ok(None);
    }
    // The body's own test opens the protected range: a receiver load, an instance field read,
    // and the not-null branch into the shared normal block — the `if (f == null)` whose
    // fall-through holds the early return. The branch's target block is the one the body's
    // producer store stands in, which is what makes the two segments one statement's body.
    let Some(head_load) = facts.next_bci(body_start) else {
        return Ok(None);
    };
    let Some(head_branch) = facts.next_bci(head_load) else {
        return Ok(None);
    };
    let Some(shared_block) = facts.block_of(normal_save_store) else {
        return Ok(None);
    };
    if !matches!(facts.op(body_start), Some(Operation::Load { .. }))
        || !matches!(
            facts.op(head_load),
            Some(Operation::Field {
                access: crate::facts::FieldAccess::Read,
                is_static: false,
                ..
            })
        )
        || facts.block_of(head_branch) != Some(current)
        || shared_block.bci() < body_restart
        || !matches!(
            facts.op(head_branch),
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNotNull,
                target,
            }) if *target == shared_block.bci()
        )
    {
        return Ok(None);
    }
    // The inner guard's own test is the protected range's last statement before the saved
    // literal: a receiver load, a boolean call, and the not-zero branch into the second range.
    let Some(second_branch) = facts.previous_bci(early_push) else {
        return Ok(None);
    };
    let Some(second_call) = facts.previous_bci(second_branch) else {
        return Ok(None);
    };
    let Some(second_receiver) = facts.previous_bci(second_call) else {
        return Ok(None);
    };
    if facts.next_bci(head_branch) != Some(second_receiver)
        || facts.next_bci(second_branch) != Some(early_push)
        || !matches!(facts.op(second_receiver), Some(Operation::Load { .. }))
        || !matches!(facts.op(second_call), Some(Operation::Invoke(target)) if target.descriptor() == "()Z")
        || !matches!(
            facts.op(second_branch),
            Some(Operation::Comparison {
                op: CompareOp::JumpIfNotZero,
                target,
            }) if *target == body_restart
        )
    {
        return Ok(None);
    }
    // The body fills the lead slot, and only inside the protected ranges: the lead's `null` and
    // the body's assignments are the only definitions any copy's argument can read.
    let body_store_bcis: Vec<u32> = facts
        .bcis((body_start, body_end))
        .into_iter()
        .filter(|bci| {
            matches!(
                facts.op(*bci),
                Some(Operation::Store {
                    slot: filled,
                    ..
                }) if *filled == slot
            )
        })
        .collect();
    if body_store_bcis.is_empty()
        || body_store_bcis.iter().any(|bci| {
            !((body_start..early_start).contains(bci) || (body_restart..body_end).contains(bci))
        })
    {
        return Ok(None);
    }
    let local_written = |step: Step<'_>, written: u16| {
        step.instruction
            .writes()
            .iter()
            .find_map(|(slot, value)| (*slot == Slot::Local(written)).then_some(*value))
    };
    let local_read = |step: Step<'_>, read: u16| {
        step.instruction
            .reads()
            .iter()
            .find_map(|(slot, value)| (*slot == Slot::Local(read)).then_some(*value))
    };
    let body_store_values: Vec<ValueId> = body_store_bcis
        .iter()
        .filter_map(|bci| facts.step(*bci).and_then(|step| local_written(step, slot)))
        .collect();
    if body_store_values.len() != body_store_bcis.len() {
        return Ok(None);
    }
    for bci in facts.bcis((current.bci(), method_end)) {
        facts.charge(bci)?;
        let fills = |expected: u16| {
            matches!(
                facts.op(bci),
                Some(Operation::Store {
                    slot: filled,
                    ..
                }) if *filled == expected
            )
        };
        if (fills(slot) && bci != *lead_store && !body_store_bcis.contains(&bci))
            || (fills(value_slot) && bci != early_store && bci != normal_save_store)
        {
            return Ok(None);
        }
    }
    // The two saved values, and each return's own identity: the early return hands back the
    // literal its own store saved, the normal return hands back the producer's store.
    let (
        Some(lead_push_step),
        Some(lead_store_step),
        Some(early_push_step),
        Some(early_store_step),
        Some(gap_load_step),
        Some(gap_value_step),
        Some(gap_return_step),
        Some(normal_save_step),
        Some(normal_load_step),
        Some(normal_value_step),
        Some(normal_return_step),
        Some(primary_store_step),
        Some(handler_load_step),
        Some(handler_throw_step),
        Some(rethrow_step),
    ) = (
        facts.step(*lead_push),
        facts.step(*lead_store),
        facts.step(early_push),
        facts.step(early_store),
        facts.step(*gap_load),
        facts.step(*gap_value_load),
        facts.step(*gap_return),
        facts.step(normal_save_store),
        facts.step(*normal_load),
        facts.step(*normal_value_load),
        facts.step(*normal_return),
        facts.step(*primary_store),
        facts.step(*handler_load),
        facts.step(*handler_throw_load),
        facts.step(*rethrow),
    )
    else {
        return Ok(None);
    };
    let (Some(lead_value), Some(early_value), Some(normal_value), Some(thrown_value)) = (
        local_written(lead_store_step, slot),
        local_written(early_store_step, value_slot),
        local_written(normal_save_step, value_slot),
        local_written(primary_store_step, thrown_slot),
    ) else {
        return Ok(None);
    };
    let lead_operand_ok = matches!(stack_operands(lead_store_step.instruction).as_slice(), [(_, read)]
        if lead_push_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let early_operand_ok = matches!(stack_operands(early_store_step.instruction).as_slice(), [(_, read)]
        if early_push_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let early_return_ok = local_read(gap_value_step, value_slot)
        .is_some_and(|read| facts.same(read, early_value))
        && matches!(stack_operands(gap_return_step.instruction).as_slice(), [(_, read)]
            if gap_value_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let normal_return_ok = local_read(normal_value_step, value_slot)
        .is_some_and(|read| facts.same(read, normal_value))
        && matches!(stack_operands(normal_return_step.instruction).as_slice(), [(_, read)]
            if normal_value_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    let rethrow_ok = local_read(handler_throw_step, thrown_slot)
        .is_some_and(|read| facts.same(read, thrown_value))
        && matches!(stack_operands(rethrow_step.instruction).as_slice(), [(_, read)]
            if handler_throw_step.instruction.writes().iter().any(|(_, value)| facts.same(*value, *read)));
    if !lead_operand_ok || !early_operand_ok || !early_return_ok || !normal_return_ok || !rethrow_ok
    {
        return Ok(None);
    }
    let Definition::Instruction {
        bci: normal_producer,
        ..
    } = facts.ssa.value(facts.resolve(normal_value)).def()
    else {
        return Ok(None);
    };
    if facts.op(*normal_producer) == Some(&Operation::Push(crate::facts::ConstantValue::Null)) {
        return Ok(None);
    }
    // Each copy's one argument is a read of the lead slot itself, and its value is the merged
    // flow of the lead and the body's own assignments — no definition outside the two may reach
    // it. The normal copy runs the body to its end, so its read must name a body value; the
    // early copy runs before any assignment and the handler may be entered before one, so
    // either answer is theirs.
    for (copy_read, copy_entry, require_body) in [
        (local_read(gap_load_step, slot), *gap_load, false),
        (local_read(normal_load_step, slot), *normal_load, true),
        (local_read(handler_load_step, slot), handler_start, false),
    ] {
        let Some(read) = copy_read else {
            return Ok(None);
        };
        let reaches_body = segmented_null_lead_argument(
            facts,
            read,
            lead_value,
            &body_store_values,
            copy_entry,
            slot,
        )?;
        let Some(reaches_body) = reaches_body else {
            return Ok(None);
        };
        if require_body && !reaches_body {
            return Ok(None);
        }
    }
    // No protected return, exactly one covering row per instruction, and no row over the lead,
    // the gap, the tails or the handler itself: the self-protection's absence is the statement's
    // own claim that a cleanup throw replaces the completion on every path.
    for bci in facts.bcis((current.bci(), method_end)) {
        facts.charge(bci)?;
        let expected: &[u32] = if (body_start..early_start).contains(&bci) {
            &[first_row.ordinal]
        } else if (body_restart..body_end).contains(&bci) {
            &[second_row.ordinal]
        } else {
            &[]
        };
        if facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>()
            != expected
            || (!expected.is_empty() && matches!(facts.op(bci), Some(Operation::Return)))
        {
            return Ok(None);
        }
    }
    // Every canonical edge is one the statement states: exception edges only from the protected
    // blocks to their own row's handler, normal edges only inside the body's own blocks, return
    // edges only from the early-return block and the shared normal block, and no call edges.
    let Some(early_block) = facts.block_of(*gap_load) else {
        return Ok(None);
    };
    let Some(handler_block) = facts.block_at(handler_start) else {
        return Ok(None);
    };
    let seg1_blocks: BTreeSet<CanonicalBlockId> = facts
        .blocks_in((body_start, early_start))
        .into_iter()
        .collect();
    let seg2_blocks: BTreeSet<CanonicalBlockId> = facts
        .blocks_in((body_restart, body_end))
        .into_iter()
        .collect();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let from = edge.from();
        let in_seg1 = seg1_blocks.contains(from);
        let in_seg2 = seg2_blocks.contains(from);
        let valid = match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                let to_handler = edge.to() == &handler_block;
                (in_seg1 && !in_seg2 && handler_ordinal == first_row.ordinal && to_handler)
                    || (!in_seg1 && in_seg2 && handler_ordinal == second_row.ordinal && to_handler)
            }
            CanonicalEdgeKind::Normal => {
                seg1_blocks.contains(edge.to()) || seg2_blocks.contains(edge.to())
            }
            CanonicalEdgeKind::Return { .. } => from == early_block || from == shared_block,
            CanonicalEdgeKind::Call { .. } => false,
        };
        if !valid {
            return Ok(None);
        }
    }
    let mut owned = facts.blocks_in((current.bci(), method_end));
    owned.sort_by_key(CanonicalBlockId::bci);
    owned.dedup();
    let origins = facts.bcis((current.bci(), method_end));
    Ok(Some(Plan {
        shape: Shape::SegmentedNullLeadFinally {
            rows: [first_row.ordinal, second_row.ordinal],
            slot,
            value_slot,
            segments: [(body_start, early_start), (body_restart, body_end)],
            cleanup_target,
            early_cleanup: (early_start, *gap_return),
            early_return: *gap_return,
            normal_cleanup: (
                *normal_load,
                facts.next_bci(*normal_call).unwrap_or(*normal_call),
            ),
            returns: [
                (early_store, *gap_return),
                (normal_save_store, *normal_return),
            ],
        },
        lead: (current.bci(), body_start),
        body: (body_start, body_end),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: origins,
    }))
}

/// What one copy argument's provenance walk finds: `None` is a definition outside the lead's
/// `null` and the body's own assignments, `Some(false)` the lead's `null` alone, `Some(true)` a
/// walk that reached one of the body's assignments. The walk is the local-null handler's own,
/// widened to answer the two cases apart instead of only "the body was reached".
fn segmented_null_lead_argument(
    facts: &mut Facts<'_>,
    value: ValueId,
    lead_store: ValueId,
    body_stores: &[ValueId],
    handler_entry: u32,
    slot: u16,
) -> Result<Option<bool>, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    let mut reaches_body = false;
    while let Some(value) = pending.pop() {
        facts.charge(0)?;
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        if seen.len() > 64 {
            return Ok(None);
        }
        if body_stores.iter().any(|store| facts.same(value, *store)) {
            reaches_body = true;
            continue;
        }
        if facts.same(value, lead_store) {
            continue;
        }
        let Definition::Phi {
            block,
            slot: phi_slot,
        } = facts.ssa.value(value).def()
        else {
            return Ok(None);
        };
        if *phi_slot != Slot::Local(slot) {
            return Ok(None);
        }
        let Some(phi) = facts.ssa.phis().iter().find(|phi| {
            phi.block() == block && phi.slot() == *phi_slot && facts.same(phi.value(), value)
        }) else {
            return Ok(None);
        };
        for input in phi.inputs() {
            match input {
                jarde_jvm::method_ir::PhiInput::Value(value) => pending.push(*value),
                jarde_jvm::method_ir::PhiInput::Itself if block.bci() == handler_entry => {}
                jarde_jvm::method_ir::PhiInput::Itself => return Ok(None),
            }
        }
    }
    Ok(Some(reaches_body))
}

/// One completion's straight run over one protected range: the covered prefix ends at the
/// saved-value store — the range's own last instruction — and the uncovered run after it is
/// exactly one cleanup copy, one load of the saved slot back, and the completion itself. The
/// saved chain is proved here: the load reads the one value the save wrote, and the completion
/// transfers the one value the load left.
struct Completion<'a> {
    /// The covered prefix's own last instruction: the store that saves the completion's value.
    save: &'a SsaInstruction,
    /// The slot the save fills and the saved load reads back.
    slot: u16,
    /// The value the save writes into the slot.
    saved: ValueId,
    /// The value the save stores off the stack, whose own definition the completions pin.
    stored: ValueId,
    /// The uncovered run's cleanup copy: the receiver load and the call.
    cleanup: (&'a SsaInstruction, &'a SsaInstruction),
    /// The load that reads the saved slot back.
    saved_load: &'a SsaInstruction,
    /// The completion itself: the return or the rethrow.
    exit: &'a SsaInstruction,
}

fn completion_run<'a>(
    facts: &mut Facts<'a>,
    block: &CanonicalBlockId,
    row_end: u32,
) -> Result<Option<Completion<'a>>, StopReason> {
    let instructions = facts.in_block(block);
    let covered = instructions.partition_point(|instruction| instruction.bci() < row_end);
    if covered == 0 || covered + 4 != instructions.len() {
        return Ok(None);
    }
    let save = &instructions[covered - 1];
    let [cleanup_load, cleanup_call, saved_load, exit] = &instructions[covered..] else {
        return Ok(None);
    };
    for instruction in [save, cleanup_load, cleanup_call, saved_load, exit] {
        facts.charge(instruction.bci())?;
    }
    let Some(Operation::Store { slot }) = facts.op(save.bci()) else {
        return Ok(None);
    };
    let slot = *slot;
    // The saved store is the range's own last instruction, so the uncovered run follows it
    // without a gap, and it stores exactly one stack value.
    if facts.span_end(save.bci()) != row_end {
        return Ok(None);
    }
    let Some((_, saved)) = save
        .writes()
        .iter()
        .find(|(written, _)| *written == Slot::Local(slot))
    else {
        return Ok(None);
    };
    let save_operands = stack_operands(save);
    let [(_, stored)] = save_operands.as_slice() else {
        return Ok(None);
    };
    if !matches!(facts.op(cleanup_call.bci()), Some(Operation::Invoke(_))) {
        return Ok(None);
    }
    let Some(Operation::Load { slot: back }) = facts.op(saved_load.bci()) else {
        return Ok(None);
    };
    if *back != slot {
        return Ok(None);
    }
    let [(Slot::Local(read_slot), read_value)] = saved_load.reads() else {
        return Ok(None);
    };
    if *read_slot != slot || !facts.same(*read_value, *saved) {
        return Ok(None);
    }
    let mut load_writes = saved_load
        .writes()
        .iter()
        .filter(|(written, _)| matches!(written, Slot::Stack(_)));
    let Some((_, loaded)) = load_writes.next() else {
        return Ok(None);
    };
    if load_writes.next().is_some() {
        return Ok(None);
    }
    let exit_operands = stack_operands(exit);
    let [(_, exit_value)] = exit_operands.as_slice() else {
        return Ok(None);
    };
    if !facts.same(*exit_value, *loaded) {
        return Ok(None);
    }
    Ok(Some(Completion {
        save,
        slot,
        saved: *saved,
        stored: *stored,
        cleanup: (cleanup_load, cleanup_call),
        saved_load,
        exit,
    }))
}

/// The multi-return loop finally: two disjoint protected return paths — one early exit and the
/// do-while's normal completion — whose cleanup copies are the same one call, plus the handler
/// row that protects only its binding.
///
/// The certificate reads structure, not coordinates: the three catch-all rows in table order run
/// to one handler; the block that leads the first protected range ends in one conditional branch
/// whose two successors are the early exit and the loop entry; each completion is one saved
/// return over one identical receiver-only `()V` call; and the second path closes one
/// single-block do-while the anchor dominates. The resource, both saved values and the rethrown
/// exception are proved through SSA values — the one lead store of the resource's slot, the
/// stores inside each protected range, and the handler's own binding — not through equal
/// instruction text. The edges are censused over the whole method, so no copy is removed the
/// table does not account for.
pub(super) fn prove_multi_return_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // P0 — the table: exactly the three catch-all rows, in table order.
    let [early, loop_body, binding] = facts.handlers else {
        return Ok(None);
    };
    if early.ordinal + 1 != loop_body.ordinal
        || loop_body.ordinal + 1 != binding.ordinal
        || [early, loop_body, binding]
            .iter()
            .any(|row| row.catch_type_index.is_some())
    {
        return Ok(None);
    }
    // P1 — all three rows run to one handler H.
    let Some(handler) = facts.row_handler(early) else {
        return Ok(None);
    };
    if facts.row_handler(loop_body).as_ref() != Some(&handler)
        || facts.row_handler(binding).as_ref() != Some(&handler)
    {
        return Ok(None);
    }
    // P3 — the anchor: this block leads the first protected range and ends in one conditional
    // branch whose two normal successors are the early exit and the loop entry.
    let Some(anchor_branch) = facts.in_block(current).last() else {
        return Ok(None);
    };
    facts.charge(anchor_branch.bci())?;
    if current.bci() >= early.start_bci
        || early.start_bci > anchor_branch.bci()
        || !matches!(
            facts.op(anchor_branch.bci()),
            Some(Operation::Comparison { .. })
        )
    {
        return Ok(None);
    }
    let successors = facts.view.successor_ids(current);
    if successors.len() != 2 {
        return Ok(None);
    }
    let Some(entry) = successors
        .iter()
        .find(|block| block.bci() == loop_body.start_bci)
        .cloned()
    else {
        return Ok(None);
    };
    let Some(early_exit) = successors
        .iter()
        .find(|block| block.bci() != loop_body.start_bci)
        .cloned()
    else {
        return Ok(None);
    };
    // The first range ends before the second begins, and the early exit opens inside it — the
    // branch's own successor, not the loop's construction, is what the first row covers last.
    if early.end_bci > loop_body.start_bci
        || early_exit.bci() <= early.start_bci
        || early_exit.bci() >= early.end_bci
    {
        return Ok(None);
    }
    // P2 — the binding row protects exactly the handler's own binding store.
    let Some(binding_store) = facts.in_block(&handler).first() else {
        return Ok(None);
    };
    facts.charge(binding_store.bci())?;
    if !matches!(facts.op(binding_store.bci()), Some(Operation::Store { .. }))
        || !handler_binding(facts, binding_store.bci())
        || binding.start_bci != handler.bci()
        || binding.end_bci != facts.span_end(binding_store.bci())
    {
        return Ok(None);
    }
    // P8 — the second path closes one single-block do-while: the protected loop range holds
    // exactly one natural loop header, entered only at itself, with the entry block and itself
    // as its only normal predecessors and itself and the success block as its only normal
    // successors. The anchor dominates every block the statement claims, and the handler is no
    // part of the loop and transfers nowhere normally.
    let loop_blocks = facts.blocks_in((loop_body.start_bci, loop_body.end_bci));
    let mut headers = loop_blocks.iter().filter(|block| {
        facts
            .view
            .index_of(block)
            .is_some_and(|node| facts.view.is_loop_header(node))
    });
    let Some(header) = headers.next().cloned() else {
        return Ok(None);
    };
    if headers.next().is_some() {
        return Ok(None);
    }
    for block in &loop_blocks {
        facts.charge(block.bci())?;
    }
    let Some(current_node) = facts.view.index_of(current) else {
        return Ok(None);
    };
    let Some(entry_node) = facts.view.index_of(&entry) else {
        return Ok(None);
    };
    let Some(header_node) = facts.view.index_of(&header) else {
        return Ok(None);
    };
    let Some(early_exit_node) = facts.view.index_of(&early_exit) else {
        return Ok(None);
    };
    let Some(handler_node) = facts.view.index_of(&handler) else {
        return Ok(None);
    };
    let Some(loop_entered) = facts.view.loop_entered_at(header_node) else {
        return Ok(None);
    };
    if loop_entered.blocks().len() != 1 || !loop_entered.blocks().contains(&header_node) {
        return Ok(None);
    }
    let header_predecessors = facts.view.predecessors(header_node);
    if header_predecessors.len() != 2
        || !header_predecessors.contains(&entry_node)
        || !header_predecessors.contains(&header_node)
    {
        return Ok(None);
    }
    let header_successors = facts.view.successor_ids(&header);
    if header_successors.len() != 2 {
        return Ok(None);
    }
    let Some(success) = header_successors
        .iter()
        .find(|block| **block != header)
        .cloned()
    else {
        return Ok(None);
    };
    if !header_successors.contains(&header) || !header_successors.contains(&success) {
        return Ok(None);
    }
    let Some(success_node) = facts.view.index_of(&success) else {
        return Ok(None);
    };
    for node in [entry_node, header_node, early_exit_node, success_node] {
        if !facts.view.dominates(current_node, node) {
            return Ok(None);
        }
    }
    if loop_entered.blocks().contains(&handler_node)
        || facts.view.successor_ids(&handler).contains(&header)
    {
        return Ok(None);
    }
    // P6/P7 — the three completions: one covered prefix ending at the saved store, then exactly
    // one cleanup copy, one load of the saved slot back, and the completion.
    let Some(early_completion) = completion_run(facts, &early_exit, early.end_bci)? else {
        return Ok(None);
    };
    if facts.op(early_completion.exit.bci()) != Some(&Operation::Return) {
        return Ok(None);
    }
    let Some(success_completion) = completion_run(facts, &success, loop_body.end_bci)? else {
        return Ok(None);
    };
    if facts.op(success_completion.exit.bci()) != Some(&Operation::Return) {
        return Ok(None);
    }
    let Some(handler_completion) = completion_run(facts, &handler, binding.end_bci)? else {
        return Ok(None);
    };
    if facts.op(handler_completion.exit.bci()) != Some(&Operation::Throw) {
        return Ok(None);
    }
    // The early exit saves a value defined inside the first protected range.
    let Definition::Instruction {
        bci: early_producer,
        ..
    } = facts
        .ssa
        .value(facts.resolve(early_completion.stored))
        .def()
    else {
        return Ok(None);
    };
    let early_producer = *early_producer;
    facts.charge(early_producer)?;
    if !(early.start_bci <= early_producer && early_producer < early.end_bci) {
        return Ok(None);
    }
    // The success path saves one value a loop-range store of one local wrote: the saved operand
    // is that local's load, and the loop header reads the same local back at least once.
    let Definition::Instruction {
        bci: success_load_bci,
        ..
    } = facts
        .ssa
        .value(facts.resolve(success_completion.stored))
        .def()
    else {
        return Ok(None);
    };
    let success_load_bci = *success_load_bci;
    facts.charge(success_load_bci)?;
    let Some(Operation::Load { slot: loop_local }) = facts.op(success_load_bci) else {
        return Ok(None);
    };
    let Some(success_load) = facts.step(success_load_bci) else {
        return Ok(None);
    };
    let [(Slot::Local(_), loop_value)] = success_load.instruction.reads() else {
        return Ok(None);
    };
    let Definition::Instruction {
        bci: loop_store_bci,
        ..
    } = facts.ssa.value(facts.resolve(*loop_value)).def()
    else {
        return Ok(None);
    };
    let loop_store_bci = *loop_store_bci;
    facts.charge(loop_store_bci)?;
    if !(loop_body.start_bci <= loop_store_bci && loop_store_bci < loop_body.end_bci) {
        return Ok(None);
    }
    let Some(Operation::Store {
        slot: loop_store_slot,
    }) = facts.op(loop_store_bci)
    else {
        return Ok(None);
    };
    if *loop_store_slot != *loop_local {
        return Ok(None);
    }
    let Some(loop_store) = facts.step(loop_store_bci) else {
        return Ok(None);
    };
    let Some((_, loop_written)) = loop_store
        .instruction
        .writes()
        .iter()
        .find(|(written, _)| *written == Slot::Local(*loop_local))
    else {
        return Ok(None);
    };
    let mut header_reads_loop = false;
    for instruction in facts.in_block(&header) {
        facts.charge(instruction.bci())?;
        if let Some(Operation::Load { slot }) = facts.op(instruction.bci())
            && *slot == *loop_local
            && instruction.reads().iter().any(|(read, value)| {
                *read == Slot::Local(*loop_local) && facts.same(*value, *loop_written)
            })
        {
            header_reads_loop = true;
            break;
        }
    }
    if !header_reads_loop {
        return Ok(None);
    }
    // P4 — the resource: the three copies' receiver loads read one SSA value whose only
    // definition in the whole method is the one lead store of the same slot.
    let (cleanup_load, _) = early_completion.cleanup;
    let Some(Operation::Load {
        slot: resource_slot,
    }) = facts.op(cleanup_load.bci())
    else {
        return Ok(None);
    };
    let resource_slot = *resource_slot;
    let [(Slot::Local(_), resource_value)] = cleanup_load.reads() else {
        return Ok(None);
    };
    for completion in [&success_completion, &handler_completion] {
        let (load, _) = completion.cleanup;
        let Some(Operation::Load { slot }) = facts.op(load.bci()) else {
            return Ok(None);
        };
        let [(Slot::Local(_), value)] = load.reads() else {
            return Ok(None);
        };
        if *slot != resource_slot || !facts.same(*value, *resource_value) {
            return Ok(None);
        }
    }
    let lead = (current.bci(), early.start_bci);
    let Definition::Instruction {
        bci: resource_store_bci,
        ..
    } = facts.ssa.value(facts.resolve(*resource_value)).def()
    else {
        return Ok(None);
    };
    let resource_store_bci = *resource_store_bci;
    facts.charge(resource_store_bci)?;
    if !(lead.0 <= resource_store_bci && resource_store_bci < lead.1)
        || facts.op(resource_store_bci)
            != Some(&Operation::Store {
                slot: resource_slot,
            })
    {
        return Ok(None);
    }
    // The anchor's own branch condition calls on the resource too: every value the condition
    // reads is produced by one call whose receiver is the resource load — the clause that keeps
    // a cleanup copy running on a different receiver out.
    for (_, operand) in stack_operands(anchor_branch) {
        let Definition::Instruction {
            bci: condition_call_bci,
            ..
        } = facts.ssa.value(facts.resolve(operand)).def()
        else {
            return Ok(None);
        };
        let condition_call_bci = *condition_call_bci;
        facts.charge(condition_call_bci)?;
        let Some(condition_call) = facts.step(condition_call_bci) else {
            return Ok(None);
        };
        if !matches!(facts.op(condition_call_bci), Some(Operation::Invoke(_))) {
            return Ok(None);
        }
        let condition_operands = stack_operands(condition_call.instruction);
        let Some((_, receiver)) = condition_operands.first() else {
            return Ok(None);
        };
        let Definition::Instruction {
            bci: receiver_load_bci,
            ..
        } = facts.ssa.value(facts.resolve(*receiver)).def()
        else {
            return Ok(None);
        };
        let receiver_load_bci = *receiver_load_bci;
        facts.charge(receiver_load_bci)?;
        let Some(receiver_load) = facts.step(receiver_load_bci) else {
            return Ok(None);
        };
        if facts.op(receiver_load_bci)
            != Some(&Operation::Load {
                slot: resource_slot,
            })
        {
            return Ok(None);
        }
        if !receiver_load
            .instruction
            .reads()
            .iter()
            .any(|(read, value)| {
                *read == Slot::Local(resource_slot) && facts.same(*value, *resource_value)
            })
        {
            return Ok(None);
        }
    }
    // P5 — the three copies are the same call: identical targets, a receiver-only `()V`
    // descriptor, each outside every row.
    let Some(Operation::Invoke(target)) = facts.op(early_completion.cleanup.1.bci()) else {
        return Ok(None);
    };
    if target.descriptor() != "()V" {
        return Ok(None);
    }
    for completion in [&early_completion, &success_completion, &handler_completion] {
        let (load, call) = completion.cleanup;
        if !matches!(facts.op(call.bci()), Some(Operation::Invoke(other)) if *other == *target) {
            return Ok(None);
        }
        let call_operands = stack_operands(call);
        let [(_, receiver)] = call_operands.as_slice() else {
            return Ok(None);
        };
        let mut load_writes = load
            .writes()
            .iter()
            .filter(|(written, _)| matches!(written, Slot::Stack(_)));
        let Some((_, loaded)) = load_writes.next() else {
            return Ok(None);
        };
        if load_writes.next().is_some() || !facts.same(*receiver, *loaded) {
            return Ok(None);
        }
        if !facts.covering(call.bci()).is_empty() {
            return Ok(None);
        }
    }
    // The success save's slot differs from the resource's, and the two saved values are
    // distinct SSA values.
    if success_completion.slot == resource_slot
        || facts.same(early_completion.saved, success_completion.saved)
    {
        return Ok(None);
    }
    // P9 — the whole-method census: every instruction is covered by exactly the one row whose
    // range holds it — the positions the rows protect are pinned by the shape checks above, so
    // no two rows may cover one instruction — the resource's slot has the one definition the
    // lead stores, and every edge is one this shape states. The prefix's own normal edges stay
    // out: only the edges the owned blocks state are the shape's.
    let owned = {
        let mut owned = vec![
            current.clone(),
            early_exit.clone(),
            entry.clone(),
            header.clone(),
            success.clone(),
            handler.clone(),
        ];
        owned.sort_by_key(CanonicalBlockId::bci);
        owned
    };
    let owned_set: BTreeSet<&CanonicalBlockId> = owned.iter().collect();
    let mut resource_stores = 0u32;
    let mut required_exceptions: BTreeMap<&CanonicalBlockId, BTreeSet<u32>> = BTreeMap::new();
    for index in 0..facts.order.len() {
        let bci = facts.order[index];
        facts.charge(bci)?;
        if facts.covering(bci).len() > 1 {
            return Ok(None);
        }
        if matches!(facts.op(bci), Some(Operation::Store { slot }) if *slot == resource_slot) {
            resource_stores += 1;
        }
        if matches!(facts.op(bci), Some(Operation::Invoke(_)))
            && let Some(step) = facts.step(bci)
            && owned_set.contains(step.block)
        {
            for row in [early, loop_body, binding] {
                if row.start_bci <= bci && bci < row.end_bci {
                    required_exceptions
                        .entry(step.block)
                        .or_default()
                        .insert(row.ordinal);
                }
            }
        }
    }
    if resource_stores != 1 {
        return Ok(None);
    }
    let mut stated_edges = BTreeSet::new();
    let mut stated_normals = BTreeSet::new();
    let mut stated_exceptions: BTreeMap<&CanonicalBlockId, BTreeSet<u32>> = BTreeMap::new();
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        let ordinal = match edge.kind() {
            CanonicalEdgeKind::Normal => None,
            CanonicalEdgeKind::Exception { handler_ordinal } if edge.to() == &handler => {
                Some(handler_ordinal)
            }
            CanonicalEdgeKind::Exception { .. }
            | CanonicalEdgeKind::Call { .. }
            | CanonicalEdgeKind::Return { .. } => return Ok(None),
        };
        // The handler's own binding row is entered from the handler alone.
        if ordinal == Some(binding.ordinal) && edge.from() != &handler {
            return Ok(None);
        }
        if !stated_edges.insert((edge.from().bci(), edge.to().bci(), ordinal)) {
            return Ok(None);
        }
        if owned_set.contains(edge.from()) || owned_set.contains(edge.to()) {
            match ordinal {
                // The prefix enters the anchor: a normal edge into the statement's own block
                // from outside it is the prefix's own business, and stays out of the set the
                // statement's shape states.
                None if edge.to() == current && !owned_set.contains(edge.from()) => {}
                None => {
                    stated_normals.insert((edge.from().bci(), edge.to().bci()));
                }
                Some(ordinal) => {
                    stated_exceptions
                        .entry(edge.from())
                        .or_default()
                        .insert(ordinal);
                }
            }
        }
    }
    let expected_normals = BTreeSet::from([
        (current.bci(), early_exit.bci()),
        (current.bci(), entry.bci()),
        (entry.bci(), header.bci()),
        (header.bci(), header.bci()),
        (header.bci(), success.bci()),
    ]);
    if stated_normals != expected_normals {
        return Ok(None);
    }
    // Every in-range invocation an owned block holds must be answered by its own row's edge;
    // the completion blocks, whose copies lie outside every row, state none.
    for (block, ordinals) in &required_exceptions {
        let stated = stated_exceptions.get(*block);
        if !ordinals
            .iter()
            .all(|ordinal| stated.is_some_and(|stated| stated.contains(ordinal)))
        {
            return Ok(None);
        }
    }
    Ok(Some(Plan {
        shape: Shape::MultiReturnLoopFinally {
            rows: [early.ordinal, loop_body.ordinal, binding.ordinal],
            segments: [
                (early.start_bci, early.end_bci),
                (loop_body.start_bci, loop_body.end_bci),
            ],
            cleanup: [
                (
                    early_completion.cleanup.0.bci(),
                    early_completion.saved_load.bci(),
                ),
                (
                    success_completion.cleanup.0.bci(),
                    success_completion.saved_load.bci(),
                ),
                (
                    handler_completion.cleanup.0.bci(),
                    handler_completion.saved_load.bci(),
                ),
            ],
            returns: [
                (early_completion.save.bci(), early_completion.exit.bci()),
                (success_completion.save.bci(), success_completion.exit.bci()),
            ],
        },
        lead,
        body: (early.start_bci, loop_body.end_bci),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts
            .order
            .iter()
            .filter(|bci| **bci >= early.start_bci)
            .copied()
            .collect(),
    }))
}

/// A void finally over a looping body: two catch-all rows, one resource `close` copied on both
/// exits, and a normal copy that falls through to the method's own value-less `return`.
///
/// The rows, the receiver and the exits are this run's facts, not a fixed class. One catch-all row
/// is the protected body and the next catch-all row protects only the handler's binding store;
/// both enter the same handler. Each copy is a load of one local and a value-less instance
/// `close` — the owner and the slot are whatever the bytes say — and both loads read the one
/// definition stored before the range. The handler binds the caught value and rethrows that value
/// after its copy. Every normal exit of the range reaches the normal copy, and every exception
/// edge is one of the two rows, so the copies are the body's whole exit set. The body holds a
/// loop and a call, which the region walk structures; this proof does not name their edges. The
/// normal copy and the `return` share one block with no successor: either the copy's transfer
/// fused the return into that block, or the return itself is the last instruction before the
/// handler. No stack value and no catch are invented.
pub(super) fn prove_void_loop_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let [body_row, binding_row] = facts.handlers else {
        return Ok(None);
    };
    if body_row.catch_type_index.is_some()
        || binding_row.catch_type_index.is_some()
        || body_row.ordinal + 1 != binding_row.ordinal
        || body_row.start_bci < current.bci()
        || body_row.start_bci >= body_row.end_bci
        || !facts.canonical.unreachable().is_empty()
    {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(body_row) else {
        return Ok(None);
    };
    let body_start = body_row.start_bci;
    let body_end = body_row.end_bci;
    if handler.bci() != body_row.handler_bci
        || facts.row_handler(binding_row).as_ref() != Some(&handler)
        || !facts.view.successor_ids(&handler).is_empty()
        || (
            binding_row.start_bci,
            binding_row.end_bci,
            binding_row.handler_bci,
        ) != (handler.bci(), facts.span_end(handler.bci()), handler.bci())
        || facts.block_at(body_end).is_none()
    {
        return Ok(None);
    }
    // The cleanup grammar is asked before the lead is paid: the body row ends in one load and one
    // value-less `close`, and the handler's binding store is followed by that same copy. A
    // two-row candidate without both is not this shape and is refused uncharged.
    let Some(normal_call) = facts.next_bci(body_end) else {
        return Ok(None);
    };
    let Some(handler_load) = facts.next_bci(handler.bci()) else {
        return Ok(None);
    };
    let Some(handler_call) = facts.next_bci(handler_load) else {
        return Ok(None);
    };
    let Some(normal_copy) = resource_guard_copy(facts, &[body_end, normal_call]) else {
        return Ok(None);
    };
    if resource_guard_copy(facts, &[handler_load, handler_call]) != Some(normal_copy) {
        return Ok(None);
    }
    let lead = facts.bcis((current.bci(), body_start));
    for bci in &lead {
        facts.charge(*bci)?;
        if !facts.covering(*bci).is_empty()
            || matches!(
                facts.op(*bci),
                Some(Operation::Return) | Some(Operation::Throw)
            )
        {
            return Ok(None);
        }
    }
    let exceptional: Vec<u32> = facts
        .in_block(&handler)
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    let Some((&primary_store, handler_tail)) = exceptional.split_first() else {
        return Ok(None);
    };
    let Some((&rethrow, handler_middle)) = handler_tail.split_last() else {
        return Ok(None);
    };
    let Some((&primary_load, handler_cleanup)) = handler_middle.split_last() else {
        return Ok(None);
    };
    let handler_cleanup = handler_cleanup.to_vec();
    if handler_cleanup.is_empty()
        || !caught_value_rethrown(facts, primary_store, primary_load, rethrow)
        || facts
            .bcis((handler.bci(), facts.span_end(rethrow)))
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler))
    {
        return Ok(None);
    }
    let Some(handler_copy) = resource_guard_copy(facts, &handler_cleanup) else {
        return Ok(None);
    };
    let before_handler = facts.bcis((body_start, handler.bci()));
    let Some((&normal_last, _)) = before_handler.split_last() else {
        return Ok(None);
    };
    let Some(normal_block) = facts.block_of(normal_last).cloned() else {
        return Ok(None);
    };
    if facts.block_at(body_end).as_ref() != Some(&normal_block)
        || !facts.view.successor_ids(&normal_block).is_empty()
    {
        return Ok(None);
    }
    let (final_return, normal_cleanup) = match facts.op(normal_last) {
        Some(Operation::Transfer) => {
            let Some((returns, _)) = fused_void_return(facts, normal_last) else {
                return Ok(None);
            };
            (returns, facts.bcis((body_end, normal_last)))
        }
        Some(Operation::Return) => {
            let Some(step) = facts.step(normal_last) else {
                return Ok(None);
            };
            if !stack_operands(step.instruction).is_empty() {
                return Ok(None);
            }
            (normal_last, facts.bcis((body_end, normal_last)))
        }
        _ => return Ok(None),
    };
    if normal_cleanup.is_empty()
        || normal_cleanup
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&normal_block))
        || facts.block_of(final_return) != Some(&normal_block)
    {
        return Ok(None);
    }
    let Some(normal_copy) = resource_guard_copy(facts, &normal_cleanup) else {
        return Ok(None);
    };
    if normal_copy != handler_copy {
        return Ok(None);
    }
    let Some(Operation::Load { slot }) = facts.op(handler_cleanup[0]) else {
        return Ok(None);
    };
    let Some(Operation::Load { slot: normal_slot }) = facts.op(normal_cleanup[0]) else {
        return Ok(None);
    };
    if slot != normal_slot {
        return Ok(None);
    }
    let slot = *slot;
    let mut definition = None;
    let mut definition_at = None;
    let mut body_reads = 0usize;
    let mut calls = 0usize;
    let order = facts.order.clone();
    for bci in order {
        facts.charge(bci)?;
        let covered = facts
            .covering(bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>();
        let expected: &[u32] = if (body_start..body_end).contains(&bci) {
            &[body_row.ordinal]
        } else if bci == handler.bci() {
            &[binding_row.ordinal]
        } else {
            &[]
        };
        if covered != expected {
            return Ok(None);
        }
        match facts.op(bci) {
            Some(Operation::Store { slot: stored }) if *stored == slot => {
                if definition.is_some() || bci < current.bci() || bci >= body_start {
                    return Ok(None);
                }
                let Some(value) = facts.step(bci).and_then(|step| {
                    step.instruction
                        .writes()
                        .iter()
                        .find(|(written, _)| *written == Slot::Local(slot))
                        .map(|(_, value)| *value)
                }) else {
                    return Ok(None);
                };
                definition = Some(value);
                definition_at = Some(bci);
            }
            Some(Operation::Load { slot: loaded }) if *loaded == slot => {
                let Some(step) = facts.step(bci) else {
                    return Ok(None);
                };
                let Some(written) = definition else {
                    return Ok(None);
                };
                if !step
                    .instruction
                    .reads()
                    .iter()
                    .any(|(_, read)| facts.same(*read, written))
                {
                    return Ok(None);
                }
                if (body_start..body_end).contains(&bci) {
                    body_reads += 1;
                }
            }
            Some(Operation::Invoke(_)) if (body_start..body_end).contains(&bci) => calls += 1,
            _ => {}
        }
    }
    let Some(definition) = definition else {
        return Ok(None);
    };
    if definition_at.is_none_or(|at| !lead.contains(&at))
        || !matches!(
            facts.ssa.value(facts.resolve(definition)).def(),
            Definition::Instruction { .. }
        )
        || body_reads == 0
        || calls == 0
    {
        return Ok(None);
    }
    let protected = facts.blocks_in((body_start, body_end));
    let protected_blocks = BTreeSet::from_iter(protected.iter().cloned());
    let Some(entry) = facts.block_of(body_start) else {
        return Ok(None);
    };
    let mut looped = false;
    for block in &protected {
        facts.charge(block.bci())?;
        let mut last_protected = None;
        for instruction in facts.in_block(block) {
            if instruction.bci() < body_start || instruction.bci() >= body_end {
                continue;
            }
            last_protected = Some(instruction.bci());
            if facts.op(instruction.bci()) == Some(&Operation::Return) {
                return Ok(None);
            }
        }
        // The lead's block is the only protected block an edge from outside the range may enter.
        // An interior block reached from outside would run under the `finally` without the range's
        // own entry.
        if block != entry {
            let Some(node) = facts.view.index_of(block) else {
                return Ok(None);
            };
            if facts.view.predecessors(node).iter().any(|predecessor| {
                facts
                    .view
                    .id_of(*predecessor)
                    .is_none_or(|id| !protected_blocks.contains(id))
            }) {
                return Ok(None);
            }
        }
        if block == &normal_block {
            if !facts.view.successor_ids(block).is_empty() {
                return Ok(None);
            }
            continue;
        }
        if facts.end_of(block) > body_end {
            return Ok(None);
        }
        let successors = facts.view.successor_ids(block);
        if successors.is_empty()
            && last_protected.is_some_and(|last| facts.op(last) != Some(&Operation::Throw))
        {
            return Ok(None);
        }
        for successor in successors {
            if !protected_blocks.contains(&successor) && successor.bci() != body_end {
                return Ok(None);
            }
            if protected_blocks.contains(&successor) && successor.bci() <= block.bci() {
                looped = true;
            }
        }
    }
    if !looped {
        return Ok(None);
    }
    let Some(normal_node) = facts.view.index_of(&normal_block) else {
        return Ok(None);
    };
    if facts
        .view
        .predecessors(normal_node)
        .iter()
        .any(|predecessor| {
            facts
                .view
                .id_of(*predecessor)
                .is_none_or(|id| !protected_blocks.contains(id))
        })
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal } => {
                let body_edge = handler_ordinal == body_row.ordinal
                    && edge.to() == &handler
                    && protected_blocks.contains(edge.from());
                let binding_edge = handler_ordinal == binding_row.ordinal
                    && edge.to() == &handler
                    && edge.from() == &handler;
                if !body_edge && !binding_edge {
                    return Ok(None);
                }
            }
            CanonicalEdgeKind::Call { .. } | CanonicalEdgeKind::Return { .. } => return Ok(None),
            CanonicalEdgeKind::Normal => {}
        }
    }
    let mut accounted = BTreeSet::from_iter(lead.iter().copied());
    accounted.extend(facts.bcis((body_start, body_end)));
    accounted.extend(normal_cleanup.iter().copied());
    accounted.insert(normal_last);
    accounted.extend(exceptional.iter().copied());
    accounted.insert(final_return);
    if accounted != BTreeSet::from_iter(facts.order.iter().copied()) {
        return Ok(None);
    }
    let mut owned = facts.blocks_in((current.bci(), handler.bci()));
    if !owned.contains(&handler) {
        owned.push(handler);
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let Some(&cleanup_last) = normal_cleanup.last() else {
        return Ok(None);
    };
    let tail = final_return.max(rethrow);
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (normal_cleanup[0], facts.span_end(cleanup_last)),
            completion: FinallyCompletion::Void {
                binding_row: binding_row.ordinal,
                final_return,
            },
            row_ordinal: body_row.ordinal,
            structured: true,
        },
        lead: (current.bci(), body_start),
        body: (body_start, body_end),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.bcis((body_start, facts.span_end(tail))),
    }))
}

/// The named-catch entry asks only this private certificate before the ordinary catch reader.
/// An unsuccessful probe leaves that reader's existing decision unchanged.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shared_finally_candidate(
    canonical: &CanonicalCfg,
    view: &NormalFlowView,
    ssa: &SsaTable,
    ops: &Operations,
    pool: &[CpEntryFacts],
    chains: &crate::concat::Plan,
    handlers: &[ExceptionHandlerFact],
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
    budget: &mut Budget,
) -> Result<Option<Plan>, StopReason> {
    if !FINALLY.admits(profile) || handlers.is_empty() {
        return Ok(None);
    }
    if handlers.len() == 1 {
        let row = &handlers[0];
        // The straight-increment skeleton is asked first: its two copies are pure `iinc` runs, so
        // the cheap half reads only the row, the handler's binding store and the normal copy's
        // first instruction — all before a single fact is charged. A row whose cleanup does not
        // begin in an increment cannot be this shape, and the lock-guard question below needs the
        // acquisitions, so the two cheap halves are computed side by side and a shape neither
        // admits keeps the charge it has today.
        let straight_increment = row.catch_type_index.is_none()
            && row.start_bci < row.end_bci
            && row.start_bci >= current.bci()
            && matches!(ops.get(row.handler_bci), Some(Operation::Store { .. }))
            && matches!(ops.get(row.end_bci), Some(Operation::Increment { .. }));
        // The lock-guard skeleton is asked next: its lead is the acquisition run *before* the
        // protected range — one call, or the nested-lock statement's two — so the entry-anchored
        // precondition below does not describe it. The question asked here is the cheap half of
        // that certificate's own shape — one catch-all row beginning where this block does or after
        // it, with one or two invocations before it — so a row no lock-guard proof could claim
        // keeps the charge it has today.
        let acquisitions = ops
            .iter()
            .take_while(|(bci, _)| **bci < row.start_bci)
            .filter(|(_, operation)| matches!(operation, Operation::Invoke(_)))
            .count();
        let lock_guard = row.catch_type_index.is_none()
            && row.start_bci >= current.bci()
            && matches!(acquisitions, 1 | 2);
        // This private slice begins at the method entry and its normal cleanup begins by
        // loading `this`. Reject other one-row finally shapes before charging a new probe.
        if !lock_guard
            && !straight_increment
            && (row.catch_type_index.is_some()
                || row.start_bci != 0
                || current.bci() != 0
                || ops.get(row.end_bci) != Some(&Operation::Load { slot: 0 })
                || !matches!(ops.get(row.handler_bci), Some(Operation::Store { .. })))
        {
            return Ok(None);
        }
    }
    let sites = Sites::empty();
    let mut facts = Facts::new(canonical, view, ssa, ops, pool, handlers, &sites, budget);
    facts.charge(current.bci())?;
    if handlers.len() == 1
        && let Some(plan) = prove_lock_guard_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 1
        && let Some(plan) = prove_straight_increment_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_nullable_resource_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_flag_conditional_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_local_null_conditional_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 2
        && let Some(plan) = prove_segmented_null_lead_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 1 {
        return prove_conditional_finally(&mut facts, current);
    }
    if handlers.len() == 5
        && let Some(plan) = prove_segmented_finally(&mut facts, current)?
    {
        return Ok(Some(plan));
    }
    if handlers.len() == 4 {
        if let Some(plan) = prove_nested_cleanup_finally(&mut facts, current, pool)? {
            return Ok(Some(plan));
        }
        if let Some(plan) = prove_two_catch_return_finally(&mut facts, current)? {
            return Ok(Some(plan));
        }
    }
    if handlers.len() == 2 {
        if let Some(plan) = prove_empty_catch_call_finally(&mut facts, current)? {
            return Ok(Some(plan));
        }
        if let Some(plan) = prove_nested_join_finally(&mut facts, current)? {
            return Ok(Some(plan));
        }
        // The iterable-cleanup certificate is asked only when its own cheap shape matches. Any
        // other two-row candidate keeps the resource guard's existing charges.
        if handler_loop_finally_cheap(&facts) {
            return prove_handler_loop_finally(&mut facts, current);
        }
        // The row-set resource guard is asked **after** every fixed certificate of this family: it
        // is the sibling admission the IO skeleton needs, so a shape one of the certificates above
        // claims keeps that claim and only a shape none of them claims can reach this proof. Its own
        // cheap half reads the row set before a single fact is charged.
        return prove_resource_guard_finally(&mut facts, current);
    }
    if let Some(plan) = prove_multi_return_loop_finally(&mut facts, current)? {
        return Ok(Some(plan));
    }
    if let Some(plan) = prove_shared_join_finally(&mut facts, current)? {
        return Ok(Some(plan));
    }
    if let Some(plan) = prove_shared_finally(&mut facts, current, Some(chains))? {
        return Ok(Some(plan));
    }
    prove_fragmented_shared_finally(&mut facts, current)
}

/// The Java 8 empty-finally lowering used by the fixed CF-16 class.  The second row is
/// compiler scaffolding only when it receives the same exception and immediately rethrows it.
/// This deliberately proves the complete small method, including both normal transfers: a
/// transparent handler alone says nothing about where the protected invocation completes.
pub(super) fn transparent_empty_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Catches>, StopReason> {
    let [named, any] = facts.handlers else {
        return Ok(None);
    };
    if named.catch_type_index.is_none()
        || any.catch_type_index.is_some()
        || named.ordinal.checked_add(1) != Some(any.ordinal)
        || (named.start_bci, named.end_bci) != (any.start_bci, any.end_bci)
        || named.handler_bci == any.handler_bci
        || named.start_bci != current.bci()
    {
        return Ok(None);
    }
    let [
        load,
        invoke,
        normal_exit,
        named_store,
        named_exit,
        store,
        reload,
        rethrow,
        done,
    ] = facts.order.as_slice()
    else {
        return Ok(None);
    };
    let (load, invoke, normal_exit, named_store, named_exit, store, reload, rethrow, done) = (
        *load,
        *invoke,
        *normal_exit,
        *named_store,
        *named_exit,
        *store,
        *reload,
        *rethrow,
        *done,
    );
    let Some(Operation::Invoke(called)) = facts.op(invoke) else {
        return Ok(None);
    };
    if named.end_bci != normal_exit
        || named.handler_bci != named_store
        || any.handler_bci != store
        || !matches!(facts.op(load), Some(Operation::Load { .. }))
        || called.name() != "close"
        || called.descriptor() != "()V"
        || facts.op(normal_exit) != Some(&Operation::Transfer)
        || !matches!(facts.op(named_store), Some(Operation::Store { .. }))
        || facts.op(named_exit) != Some(&Operation::Transfer)
        || !matches!(facts.op(store), Some(Operation::Store { .. }))
        || !matches!(facts.op(reload), Some(Operation::Load { .. }))
        || facts.op(rethrow) != Some(&Operation::Throw)
        || facts.op(done) != Some(&Operation::Return)
        || !handler_binding(facts, named_store)
        || !handler_binding(facts, store)
    {
        return Ok(None);
    }
    let (Some(body), Some(named_block), Some(transparent), Some(join)) = (
        facts.block_of(load).cloned(),
        facts.row_handler(named),
        facts.row_handler(any),
        join_after(facts, normal_exit),
    ) else {
        return Ok(None);
    };
    if body != *current
        || named_block.bci() != named_store
        || transparent.bci() != store
        || facts.block_of(invoke) != Some(&body)
        || facts.block_of(normal_exit) != Some(&body)
        || facts.block_of(named_exit) != Some(&named_block)
        || facts.block_of(reload) != Some(&transparent)
        || facts.block_of(rethrow) != Some(&transparent)
        || facts.block_of(done) != Some(&join)
        || facts.view.successor_ids(&named_block) != [join.clone()]
        || !facts.view.successor_ids(&transparent).is_empty()
        || facts
            .in_block(&body)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [load, invoke, normal_exit]
        || facts
            .in_block(&named_block)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [named_store, named_exit]
        || facts
            .in_block(&transparent)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [store, reload, rethrow]
        || facts
            .in_block(&join)
            .iter()
            .map(SsaInstruction::bci)
            .collect::<Vec<_>>()
            != [done]
        || facts.canonical.blocks().len() != 4
    {
        return Ok(None);
    }
    let (Some(Operation::Store { slot }), Some(Operation::Load { slot: loaded })) =
        (facts.op(store), facts.op(reload))
    else {
        return Ok(None);
    };
    let (Some(stored), Some(reloaded), Some(thrown)) =
        (facts.step(store), facts.step(reload), facts.step(rethrow))
    else {
        return Ok(None);
    };
    if slot != loaded
        || !stored.instruction.writes().iter().any(|(_, value)| {
            reloaded
                .instruction
                .reads()
                .iter()
                .any(|(_, read)| facts.same(*value, *read))
        })
        || !reloaded.instruction.writes().iter().any(|(_, value)| {
            stack_operands(thrown.instruction)
                .iter()
                .any(|(_, read)| facts.same(*value, *read))
        })
    {
        return Ok(None);
    }
    for bci in facts.order.clone() {
        facts.charge(bci)?;
    }
    let sites = facts.canonical.throw_sites();
    if sites.len() != 2
        || sites[0].bci() != invoke
        || sites[0].block() != &body
        || sites[0].handlers() != [named.ordinal, any.ordinal]
        || sites[1].bci() != rethrow
        || sites[1].block() != &transparent
        || !sites[1].handlers().is_empty()
    {
        return Ok(None);
    }
    let expected = BTreeSet::from([
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: named.ordinal,
            },
            body.clone(),
            named_block.clone(),
        ),
        (
            CanonicalEdgeKind::Exception {
                handler_ordinal: any.ordinal,
            },
            body.clone(),
            transparent.clone(),
        ),
        (CanonicalEdgeKind::Normal, body.clone(), join.clone()),
        (CanonicalEdgeKind::Normal, named_block.clone(), join.clone()),
    ]);
    let edges = facts.canonical.edges();
    for edge in edges {
        facts.charge(edge.from().bci())?;
    }
    if edges.len() != expected.len()
        || edges
            .iter()
            .map(|edge| (edge.kind(), edge.from().clone(), edge.to().clone()))
            .collect::<BTreeSet<_>>()
            != expected
    {
        return Ok(None);
    }
    let Some(sites) = clause_sites(facts, &[named]) else {
        return Ok(None);
    };
    Ok(Some(Catches {
        sites,
        join: Some(join),
        protected_end: named.end_bci,
        lead: (current.bci(), named.start_bci),
        inner: None,
        transparent: Some(TransparentHandler {
            block: transparent,
            bcis: [store, reload, rethrow],
            rows: [named.ordinal, any.ordinal],
            range: (named.start_bci, named.end_bci),
            normal_exits: [normal_exit, named_exit],
        }),
        segmented: false,
    }))
}

/// A catch-all may be spelled `Throwable` only for a closed, exception-only method tail.
/// The exceptional entry store is the sole harmless instruction shared with the row's range.
pub(super) fn exception_only_catch(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
) -> Result<Option<CatchSite>, StopReason> {
    let Some(handler) = facts.row_handler(row) else {
        return Ok(None);
    };
    let body = facts.bcis((row.start_bci, row.handler_bci));
    let tail = facts.bcis((row.handler_bci, u32::MAX));
    let ([store, cleanup @ .., load, rethrow], Some(&body_throw)) = (tail.as_slice(), body.last())
    else {
        return Ok(None);
    };
    let (store, load, rethrow) = (*store, *load, *rethrow);
    let Some(body_block) = facts.block_of(row.start_bci).cloned() else {
        return Ok(None);
    };
    if cleanup.is_empty()
        || handler.bci() != store
        || row.end_bci != facts.span_end(store)
        || !matches!(facts.op(store), Some(Operation::Store { .. }))
        || facts.op(body_throw) != Some(&Operation::Throw)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !matches!(facts.op(load), Some(Operation::Load { .. }))
        || body
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&body_block))
        || tail
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler))
        || facts.in_block(&handler).first().map(SsaInstruction::bci) != Some(store)
        || !facts.view.successor_ids(&handler).is_empty()
    {
        return Ok(None);
    }
    let (Some(Operation::Store { slot: parameter }), Some(Operation::Load { slot: loaded })) =
        (facts.op(store), facts.op(load))
    else {
        return Ok(None);
    };
    if parameter != loaded || !handler_binding(facts, store) {
        return Ok(None);
    }
    for bci in body.iter().chain(&tail) {
        facts.charge(*bci)?;
    }
    // The try boundary must not cut through a pending stack expression. A narrowed row
    // beginning after `new`, for example, cannot present construction inside the try.
    if body.iter().any(|bci| {
        facts.step(*bci).is_none_or(|step| {
            stack_operands(step.instruction).iter().any(|(_, value)| {
                !matches!(facts.ssa.value(facts.resolve(*value)).def(),
                    Definition::Instruction { bci: producer, .. }
                        if row.start_bci <= *producer && *producer < row.handler_bci)
            })
        })
    }) {
        return Ok(None);
    }
    // No branch, normal completion, or hidden effect can escape the protected straight run.
    if body[..body.len() - 1].iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return | Operation::Throw | Operation::Transfer)
        )
    }) || tail[..tail.len() - 1].iter().any(|bci| {
        matches!(
            facts.op(*bci),
            Some(Operation::Return | Operation::Throw | Operation::Transfer)
        )
    }) || !exception_only_cleanup(facts, cleanup)?
    {
        return Ok(None);
    }
    let (Some(stored), Some(reloaded), Some(thrown)) =
        (facts.step(store), facts.step(load), facts.step(rethrow))
    else {
        return Ok(None);
    };
    if !stored.instruction.writes().iter().any(|(_, value)| {
        reloaded
            .instruction
            .reads()
            .iter()
            .any(|(_, read)| facts.same(*value, *read))
    }) || !reloaded.instruction.writes().iter().any(|(_, value)| {
        stack_operands(thrown.instruction)
            .iter()
            .any(|(_, read)| facts.same(*value, *read))
    }) {
        return Ok(None);
    }
    let mut body_throw_sites = 0;
    for site in facts.canonical.throw_sites() {
        facts.charge(site.bci())?;
        if row.start_bci <= site.bci() && site.bci() < row.handler_bci {
            if site.block() != &body_block || site.handlers() != [row.ordinal] {
                return Ok(None);
            }
            body_throw_sites += 1;
        } else if site.bci() >= row.handler_bci && site.handlers().contains(&row.ordinal) {
            return Ok(None);
        }
    }
    if body_throw_sites == 0 {
        return Ok(None);
    }
    let mut row_edges = 0;
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        match edge.kind() {
            CanonicalEdgeKind::Exception { handler_ordinal }
                if edge.from() == &body_block
                    && edge.to() == &handler
                    && handler_ordinal == row.ordinal =>
            {
                row_edges += 1
            }
            CanonicalEdgeKind::Exception { .. }
                if edge.from() == &body_block || edge.to() == &handler =>
            {
                return Ok(None);
            }
            CanonicalEdgeKind::Normal if edge.to() == &handler || edge.from() == &handler => {
                return Ok(None);
            }
            CanonicalEdgeKind::Normal if edge.from() == &body_block => return Ok(None),
            CanonicalEdgeKind::Return { .. }
                if edge.from() == &body_block || edge.from() == &handler =>
            {
                return Ok(None);
            }
            CanonicalEdgeKind::Call { .. }
                if edge.from() == &body_block || edge.from() == &handler =>
            {
                return Ok(None);
            }
            _ => {}
        }
    }
    if row_edges != 1 {
        return Ok(None);
    }
    Ok(Some(CatchSite {
        types: CatchTypes::ProvenThrowable,
        handler,
        parameter: *parameter,
        rows: vec![row.ordinal],
    }))
}

/// The presently presentable cleanup is one complete static integer increment. All three
/// stack values have exactly one consumer, so moving it into the catch cannot duplicate a read.
fn exception_only_cleanup(facts: &mut Facts<'_>, cleanup: &[u32]) -> Result<bool, StopReason> {
    let [read, push, add, write] = cleanup else {
        return Ok(false);
    };
    let Some(Operation::Field {
        access: crate::facts::FieldAccess::Read,
        is_static: true,
        owner,
        name,
        descriptor,
    }) = facts.op(*read)
    else {
        return Ok(false);
    };
    if descriptor.0.as_slice() != b"I"
        || !matches!(
            facts.op(*push),
            Some(Operation::Push(crate::facts::ConstantValue::Int(_)))
        )
        || facts.op(*add)
            != Some(&Operation::Arithmetic {
                op: crate::facts::ArithmeticOp::Add,
            })
        || facts
            .step(*add)
            .is_none_or(|step| step.instruction.opcode() != 0x60)
        || facts.op(*write)
            != Some(&Operation::Field {
                access: crate::facts::FieldAccess::Write,
                is_static: true,
                owner: owner.clone(),
                name: name.clone(),
                descriptor: descriptor.clone(),
            })
    {
        return Ok(false);
    }
    for (producer, consumer) in [(*read, *add), (*push, *add), (*add, *write)] {
        let (Some(produced), Some(consumed)) = (facts.step(producer), facts.step(consumer)) else {
            return Ok(false);
        };
        let outputs: Vec<_> = produced
            .instruction
            .writes()
            .iter()
            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
            .collect();
        if outputs.len() != 1
            || stack_operands(consumed.instruction)
                .iter()
                .filter(|(_, value)| facts.same(outputs[0].1, *value))
                .count()
                != 1
        {
            return Ok(false);
        }
        for bci in facts.order.clone() {
            facts.charge(bci)?;
            if bci != consumer
                && facts.step(bci).is_some_and(|step| {
                    stack_operands(step.instruction)
                        .iter()
                        .any(|(_, value)| facts.same(outputs[0].1, *value))
                })
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Proves the straight exception-only `finally` completion before the generic copy proof runs.
pub(super) fn prove_exception_only_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    // The finite gate precedes every range scan. This shape has one catch-all table row and two
    // canonical blocks; larger methods keep the existing generic refusal without a linear read.
    if facts.handlers.len() != 1
        || !facts.canonical.completeness().is_complete()
        || !facts.canonical.unreachable().is_empty()
        || facts.canonical.blocks().len() != 2
        || facts.ssa.blocks().len() != 2
        || facts.ssa.phis().len() > 4
        || facts.ssa.values().len() > 32
        || facts.order.len() > 32
        || facts.canonical.handler_rows().len() != 1
    {
        return Ok(None);
    }
    let Some(row) = facts
        .handlers
        .first()
        .filter(|row| row.catch_type_index.is_none() && row.start_bci == current.bci())
        .cloned()
    else {
        return Ok(None);
    };
    if facts.order.first().copied() != Some(row.start_bci) {
        return Ok(None);
    }
    let Some(handler) = facts.row_handler(&row) else {
        return Ok(None);
    };
    let canonical_blocks = facts.canonical.blocks();
    if handler.bci() == current.bci()
        || canonical_blocks[0].id() != current
        || canonical_blocks[1].id() != &handler
    {
        return Ok(None);
    }
    let body_last = facts.in_block(current).last().map(SsaInstruction::bci);
    let handler_last = facts.in_block(&handler).last().map(SsaInstruction::bci);
    if !body_last.is_some_and(|bci| facts.op(bci) == Some(&Operation::Throw))
        || !handler_last.is_some_and(|bci| facts.op(bci) == Some(&Operation::Throw))
    {
        return Ok(None);
    }
    for bci in facts.order.clone() {
        facts.charge(bci)?;
    }
    let body_bcis = facts.bcis((row.start_bci, handler.bci()));
    let handler_bcis = facts.bcis((handler.bci(), facts.end_of(&handler)));
    let (Some(&body_throw), Some(&binding), Some(&rethrow)) =
        (body_bcis.last(), handler_bcis.first(), handler_bcis.last())
    else {
        return Ok(None);
    };
    if facts.op(body_throw) != Some(&Operation::Throw)
        || facts.op(rethrow) != Some(&Operation::Throw)
        || !matches!(facts.op(binding), Some(Operation::Store { .. }))
        || handler_bcis.first() != Some(&binding)
        || body_bcis
            .iter()
            .chain(&handler_bcis)
            .copied()
            .collect::<Vec<_>>()
            .as_slice()
            != facts.order.as_slice()
        || body_bcis
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(current))
        || handler_bcis
            .iter()
            .any(|bci| facts.block_of(*bci) != Some(&handler))
        || !facts.statement_free_with_discarded_calls((row.start_bci, body_throw))
        || (row.end_bci != binding && row.end_bci != facts.span_end(binding))
        || body_bcis.iter().any(|bci| {
            facts
                .covering(*bci)
                .iter()
                .map(|entry| entry.ordinal)
                .collect::<Vec<_>>()
                != [row.ordinal]
        })
        || !handler_binding(facts, binding)
    {
        return Ok(None);
    }
    let Some((load_index, &load)) = handler_bcis
        .iter()
        .enumerate()
        .rev()
        .skip(1)
        .find(|(_, bci)| matches!(facts.op(**bci), Some(Operation::Load { .. })))
    else {
        return Ok(None);
    };
    let cleanup = &handler_bcis[1..load_index];
    let binding_coverage = facts.covering(binding);
    if cleanup.is_empty()
        || load_index + 2 != handler_bcis.len()
        || binding_coverage.len() != usize::from(row.end_bci > binding)
        || binding_coverage
            .iter()
            .any(|covered| covered.ordinal != row.ordinal)
        || handler_bcis[1..]
            .iter()
            .any(|bci| !facts.covering(*bci).is_empty())
        || !caught_value_rethrown(facts, binding, load, rethrow)
        || cleanup_sequence(facts, cleanup, false).is_none()
    {
        return Ok(None);
    }
    let (Some(Operation::Store { slot: local }), Some(store_step), Some(load_step)) =
        (facts.op(binding), facts.step(binding), facts.step(load))
    else {
        return Ok(None);
    };
    let stored_values = store_step
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| *slot == Slot::Local(*local))
        .map(|(_, value)| *value)
        .collect::<Vec<_>>();
    let loaded_values = load_step
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect::<Vec<_>>();
    if stored_values.len() != 1
        || loaded_values.len() != 1
        || facts.ssa.value(stored_values[0]).uses().len() != 1
        || facts.ssa.value(stored_values[0]).uses()[0].block() != &handler
        || facts.ssa.value(stored_values[0]).uses()[0].bci() != Some(load)
        || facts.ssa.value(loaded_values[0]).uses().len() != 1
        || facts.ssa.value(loaded_values[0]).uses()[0].block() != &handler
        || facts.ssa.value(loaded_values[0]).uses()[0].bci() != Some(rethrow)
    {
        return Ok(None);
    }
    let Some(thrown) = facts.step(body_throw) else {
        return Ok(None);
    };
    let thrown_operands = stack_operands(thrown.instruction);
    if thrown_operands.len() != 1
        || facts.ssa.value(thrown_operands[0].1).uses().len() != 1
        || facts.ssa.value(thrown_operands[0].1).uses()[0].block() != current
        || facts.ssa.value(thrown_operands[0].1).uses()[0].bci() != Some(body_throw)
        || !body_bcis[..body_bcis.len() - 1].iter().any(|bci| {
            facts.step(*bci).is_some_and(|step| {
                step.instruction.writes().iter().any(|(slot, value)| {
                    matches!(slot, Slot::Stack(_)) && facts.same(*value, thrown_operands[0].1)
                })
            })
        })
    {
        return Ok(None);
    }
    let edges = facts.canonical.edges();
    for edge in edges {
        facts.charge(edge.from().bci())?;
    }
    if edges.len() != 1
        || edges[0].kind()
            != (CanonicalEdgeKind::Exception {
                handler_ordinal: row.ordinal,
            })
        || edges[0].from() != current
        || edges[0].to() != &handler
    {
        return Ok(None);
    }
    let effects = facts.ssa.effects().instructions();
    if effects.len() != facts.order.len() {
        return Ok(None);
    }
    let mut effect_sites = BTreeSet::new();
    let mut effects_by_bci = BTreeMap::new();
    let effect_order = facts.order.clone();
    for (bci, effect) in effect_order.iter().zip(effects) {
        facts.charge(*bci)?;
        let expected_block = facts.block_of(*bci);
        let Some(step) = facts.step(*bci) else {
            return Ok(None);
        };
        if facts.op(*bci).is_none()
            || effect.bci() != *bci
            || effect.opcode() != step.instruction.opcode()
            || expected_block != Some(effect.block())
            || (!effect.may_throw() && !effect.handlers().is_empty())
            || (effect.may_throw() && !effect_sites.insert(effect.bci()))
            || effects_by_bci.insert(effect.bci(), effect).is_some()
        {
            return Ok(None);
        }
        let expected_handlers = facts
            .covering(*bci)
            .iter()
            .map(|row| row.ordinal)
            .collect::<Vec<_>>();
        if effect.may_throw() && effect.handlers() != expected_handlers {
            return Ok(None);
        }
    }
    let sites = facts.canonical.throw_sites();
    if sites.is_empty() || sites.len() != effect_sites.len() {
        return Ok(None);
    }
    let mut body_throw_sites = BTreeSet::new();
    let mut seen_sites = BTreeSet::new();
    for site in sites {
        facts.charge(site.bci())?;
        let Some(effect) = effects_by_bci.get(&site.bci()) else {
            return Ok(None);
        };
        let in_body = body_bcis.contains(&site.bci());
        if !effect.may_throw()
            || site.handlers() != effect.handlers()
            || facts.block_of(site.bci()) != Some(site.block())
            || !seen_sites.insert(site.bci())
            || (in_body && (site.block() != current || site.handlers() != [row.ordinal]))
            || (!in_body && (site.block() != &handler || !site.handlers().is_empty()))
            || site.bci() == binding
        {
            return Ok(None);
        }
        if in_body {
            body_throw_sites.insert(site.bci());
        }
    }
    if seen_sites != effect_sites {
        return Ok(None);
    }
    let phi_work = facts
        .ssa
        .phis()
        .iter()
        .map(|phi| (phi.block().bci(), phi.inputs().len().saturating_add(1)))
        .collect::<Vec<_>>();
    for (bci, work) in phi_work {
        for _ in 0..work {
            facts.charge(bci)?;
        }
    }
    let value_count = facts.ssa.values().len();
    for _ in 0..value_count {
        facts.charge(row.start_bci)?;
    }
    let handler_phi = facts
        .ssa
        .phis()
        .iter()
        .find(|phi| phi.block() == &handler && phi.slot() == Slot::Stack(0));
    let Some(handler_phi) = handler_phi else {
        return Ok(None);
    };
    if handler_phi.inputs().len() != body_throw_sites.len()
        || facts.ssa.value(handler_phi.value()).uses().len() != 1
        || facts.ssa.value(handler_phi.value()).uses()[0].block() != &handler
        || facts.ssa.value(handler_phi.value()).uses()[0].bci() != Some(binding)
    {
        return Ok(None);
    }
    for phi in facts.ssa.phis() {
        if phi.value() == handler_phi.value() {
            continue;
        }
        let entry = facts.resolve(phi.value());
        if phi.block() != &handler
            || !matches!(phi.slot(), Slot::Local(_))
            || facts.ssa.value(phi.value()).replaced_by().is_none()
            || !facts.ssa.value(phi.value()).uses().is_empty()
            || !matches!(facts.ssa.value(entry).def(), Definition::Entry { block, slot }
                if block == current && *slot == phi.slot())
            || phi.inputs().len() != body_throw_sites.len()
            || phi.inputs().iter().any(|input| {
                let PhiInput::Value(value) = input else {
                    return true;
                };
                !facts.same(*value, entry)
            })
        {
            return Ok(None);
        }
    }
    let mut caught_sites = BTreeSet::new();
    for input in handler_phi.inputs() {
        let PhiInput::Value(value) = input else {
            return Ok(None);
        };
        let Definition::Caught { block, bci } = facts.ssa.value(*value).def() else {
            return Ok(None);
        };
        if block != current
            || !body_throw_sites.contains(bci)
            || !caught_sites.insert(*bci)
            || facts.ssa.value(*value).uses().len() != 1
            || facts.ssa.value(*value).uses()[0].block() != &handler
            || facts.ssa.value(*value).uses()[0].bci().is_some()
        {
            return Ok(None);
        }
    }
    if caught_sites != body_throw_sites {
        return Ok(None);
    }
    let cleanup_range = (cleanup[0], load);
    let body_range = (row.start_bci, facts.span_end(body_throw));
    let end = facts.span_end(rethrow);
    let pieces = [
        body_range,
        (body_range.1, facts.span_end(binding)),
        cleanup_range,
        (load, facts.span_end(load)),
        (rethrow, end),
    ];
    if explained(facts, row.start_bci, end, &pieces).is_err() {
        return Ok(None);
    }
    poll(facts.budget, Some(row.start_bci))?;
    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: cleanup_range,
            completion: FinallyCompletion::Throws {
                throw_bci: body_throw,
            },
            row_ordinal: row.ordinal,
            structured: false,
        },
        lead: (row.start_bci, row.start_bci),
        body: body_range,
        owned: vec![current.clone(), handler],
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts.order.clone(),
    }))
}

const MAX_ABRUPT_FINALLY_BLOCKS: usize = 32;

fn handler_pop_binding(facts: &Facts<'_>, bci: u32) -> bool {
    let Some(step) = facts.step(bci) else {
        return false;
    };
    step.instruction.opcode() == 0x57
        && stack_operands(step.instruction).len() == 1
        && step.instruction.writes().is_empty()
        && handler_binding(facts, bci)
}

fn local_store_written_value(facts: &Facts<'_>, store_bci: u32) -> Option<(u16, ValueId)> {
    let Some(Operation::Store { slot }) = facts.op(store_bci) else {
        return None;
    };
    let step = facts.step(store_bci)?;
    let mut written = step
        .instruction
        .writes()
        .iter()
        .filter(|(written_slot, _)| *written_slot == Slot::Local(*slot))
        .map(|(_, value)| *value);
    let value = written.next()?;
    written.next().is_none().then_some((*slot, value))
}

fn saved_value_returned(facts: &Facts<'_>, save_bci: u32, load_bci: u32, return_bci: u32) -> bool {
    let Some((saved_slot, saved_value)) = local_store_written_value(facts, save_bci) else {
        return false;
    };
    let Some(Operation::Load { slot: loaded_slot }) = facts.op(load_bci) else {
        return false;
    };
    if *loaded_slot != saved_slot || facts.op(return_bci) != Some(&Operation::Return) {
        return false;
    }
    let (Some(load_step), Some(ret_step)) = (facts.step(load_bci), facts.step(return_bci)) else {
        return false;
    };
    let loaded_reads: Vec<ValueId> = load_step
        .instruction
        .reads()
        .iter()
        .filter(|(slot, _)| *slot == Slot::Local(saved_slot))
        .map(|(_, value)| *value)
        .collect();
    let loaded_writes: Vec<ValueId> = load_step
        .instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .map(|(_, value)| *value)
        .collect();
    let ret_operands = stack_operands(ret_step.instruction);
    let ([loaded], [produced], [(_, returned)]) = (
        loaded_reads.as_slice(),
        loaded_writes.as_slice(),
        ret_operands.as_slice(),
    ) else {
        return false;
    };
    if !facts.same(saved_value, *loaded) || !facts.same(*produced, *returned) {
        return false;
    }
    let uses = facts.ssa.value(facts.resolve(*produced)).uses();
    uses.len() == 1 && uses[0].bci() == Some(return_bci)
}

fn abrupt_finally_op_supported(facts: &Facts<'_>, bci: u32) -> bool {
    match facts.op(bci) {
        Some(Operation::Monitor { .. } | Operation::Switch { .. }) | None => false,
        Some(Operation::Other) => facts.discarded_call_pop(bci),
        Some(_) => true,
    }
}

fn block_bcis_from(facts: &Facts<'_>, block: &CanonicalBlockId, start_bci: u32) -> Vec<u32> {
    facts
        .in_block(block)
        .iter()
        .map(SsaInstruction::bci)
        .filter(|bci| *bci >= start_bci)
        .collect()
}

fn comparison_successors(
    facts: &Facts<'_>,
    block: &CanonicalBlockId,
    term_bci: u32,
) -> Option<(CompareOp, CanonicalBlockId, CanonicalBlockId)> {
    let Some(Operation::Comparison { op, target }) = facts.op(term_bci) else {
        return None;
    };
    let succs = facts.view.successor_ids(block);
    let [first, second] = succs.as_slice() else {
        return None;
    };
    if first.bci() == *target {
        Some((*op, first.clone(), second.clone()))
    } else if second.bci() == *target {
        Some((*op, second.clone(), first.clone()))
    } else {
        None
    }
}

fn covering_ordinals(facts: &Facts<'_>, bci: u32) -> Vec<u32> {
    facts
        .covering(bci)
        .into_iter()
        .map(|row| row.ordinal)
        .collect()
}

fn store_matches_return_opcode(store_opcode: u8, return_opcode: u8) -> bool {
    match return_opcode {
        0xac => store_opcode == 0x36 || (0x3b..=0x3e).contains(&store_opcode),
        0xad => store_opcode == 0x37 || (0x3f..=0x42).contains(&store_opcode),
        0xae => store_opcode == 0x38 || (0x43..=0x46).contains(&store_opcode),
        0xaf => store_opcode == 0x39 || (0x47..=0x4a).contains(&store_opcode),
        0xb0 => store_opcode == 0x3a || (0x4b..=0x4e).contains(&store_opcode),
        _ => false,
    }
}

fn is_dead_return_save(facts: &Facts<'_>, save_bci: u32, abrupt_return_opcodes: &[u8]) -> bool {
    let Some((_, written_val)) = local_store_written_value(facts, save_bci) else {
        return false;
    };
    if !facts
        .ssa
        .value(facts.resolve(written_val))
        .uses()
        .is_empty()
    {
        return false;
    }
    let Some(step) = facts.step(save_bci) else {
        return false;
    };
    let operands = stack_operands(step.instruction);
    let [(_, input)] = operands.as_slice() else {
        return false;
    };
    let resolved_input = facts.resolve(*input);
    let invoke_producer = matches!(
        facts.ssa.value(resolved_input).def(),
        Definition::Instruction { bci, .. } if matches!(facts.op(*bci), Some(Operation::Invoke(_)))
    ) && facts.ssa.value(resolved_input).uses().len() == 1;
    invoke_producer
        || abrupt_return_opcodes
            .iter()
            .any(|ret_op| store_matches_return_opcode(step.instruction.opcode(), *ret_op))
}

#[derive(Default)]
struct DualCopyMatcher {
    norm_to_exc: BTreeMap<CanonicalBlockId, CanonicalBlockId>,
    exc_to_norm: BTreeMap<CanonicalBlockId, CanonicalBlockId>,
    norm_blocks: Vec<CanonicalBlockId>,
    exc_blocks: Vec<CanonicalBlockId>,
    norm_bci_to_exc_bci: BTreeMap<u32, u32>,
    local_map: BTreeMap<u16, u16>,
    rev_local_map: BTreeMap<u16, u16>,
    abrupt_exit_count: usize,
    abrupt_return_opcodes: Vec<u8>,
    /// `(normal_return_load_bci, normal_return_bci)` for SavedReturn normal-completion leaves.
    saved_return_leaves: Vec<(u32, u32)>,
    /// Shared post-finally join block for Void/Joined normal-completion leaves.
    join_target: Option<CanonicalBlockId>,
    /// Separate pure normal-completion blocks in the normal copy (e.g. `19: iload_1; ireturn`).
    normal_exit_boundaries: Vec<CanonicalBlockId>,
    /// Owned pure normal-completion blocks in the normal copy (e.g. `19: iload_1; ireturn` or `goto join`).
    owned_normal_exit_blocks: Vec<CanonicalBlockId>,
    /// Tail BCIs inside `norm_blocks` skipped when lowering `finally_body` (e.g. trailing `iload saved; ireturn`).
    skipped_finally_bcis: Vec<u32>,
    /// Proved `aload primary` load BCIs at exceptional normal-completion leaves.
    primary_rethrow_loads: BTreeSet<u32>,
}

struct DualCopyContext<'a> {
    handler: &'a CanonicalBlockId,
    handler_first: u32,
    primary: Option<(u16, ValueId)>,
    drops_caught_with_pop: bool,
    candidate_save: Option<(u32, u16, ValueId)>,
    protected_blocks: &'a BTreeSet<CanonicalBlockId>,
    enclosing_rows: &'a [u32],
}

fn instructions_isomorphic(
    facts: &Facts<'_>,
    ctx: &DualCopyContext<'_>,
    matcher: &mut DualCopyMatcher,
    n_insns: &[u32],
    e_insns: &[u32],
) -> bool {
    if n_insns.len() != e_insns.len() {
        return false;
    }
    for (&n_bci, &e_bci) in n_insns.iter().zip(e_insns.iter()) {
        if !abrupt_finally_op_supported(facts, n_bci) || !abrupt_finally_op_supported(facts, e_bci)
        {
            return false;
        }
        if covering_ordinals(facts, n_bci).as_slice() != ctx.enclosing_rows
            || covering_ordinals(facts, e_bci).as_slice() != ctx.enclosing_rows
        {
            return false;
        }
        let (Some(n_step), Some(e_step)) = (facts.step(n_bci), facts.step(e_bci)) else {
            return false;
        };
        let (Some(n_op), Some(e_op)) = (facts.op(n_bci), facts.op(e_bci)) else {
            return false;
        };
        match (n_op, e_op) {
            (Operation::Load { slot: s1 }, Operation::Load { slot: s2 }) => {
                let n_read = n_step
                    .instruction
                    .reads()
                    .iter()
                    .find(|(slot, _)| *slot == Slot::Local(*s1))
                    .map(|(_, value)| *value);
                let e_read = e_step
                    .instruction
                    .reads()
                    .iter()
                    .find(|(slot, _)| *slot == Slot::Local(*s2))
                    .map(|(_, value)| *value);
                let (Some(v1), Some(v2)) = (n_read, e_read) else {
                    return false;
                };
                if let Some((_, primary_val)) = ctx.primary
                    && facts.same(v2, primary_val)
                {
                    return false;
                }
                let r1 = facts.resolve(v1);
                let r2 = facts.resolve(v2);
                let paired_internal = match (facts.ssa.value(r1).def(), facts.ssa.value(r2).def()) {
                    (
                        Definition::Instruction { bci: b1, .. },
                        Definition::Instruction { bci: b2, .. },
                    ) => {
                        matcher.norm_bci_to_exc_bci.get(b1) == Some(b2)
                            && (*s1 == *s2 || matcher.local_map.get(s1) == Some(s2))
                    }
                    (
                        Definition::Phi {
                            block: blk1,
                            slot: Slot::Local(ps1),
                        },
                        Definition::Phi {
                            block: blk2,
                            slot: Slot::Local(ps2),
                        },
                    ) if matcher.norm_to_exc.get(blk1) == Some(blk2) && ps1 == s1 && ps2 == s2 => {
                        *s1 == *s2 || matcher.local_map.get(s1) == Some(s2)
                    }
                    _ => false,
                };
                if !paired_internal {
                    if s1 != s2
                        || matcher.local_map.get(s1).is_some_and(|mapped| mapped != s2)
                        || matcher
                            .rev_local_map
                            .get(s2)
                            .is_some_and(|mapped| mapped != s1)
                    {
                        return false;
                    }
                    let defined_inside_norm = matches!(
                        facts.ssa.value(r1).def(),
                        Definition::Instruction { bci, .. } if matcher.norm_bci_to_exc_bci.contains_key(bci)
                    ) || matches!(
                        facts.ssa.value(r1).def(),
                        Definition::Phi { block, .. } if matcher.norm_to_exc.contains_key(block)
                    );
                    let defined_inside_exc = matches!(
                        facts.ssa.value(r2).def(),
                        Definition::Instruction { bci, .. } if matcher.norm_bci_to_exc_bci.values().any(|eb| eb == bci)
                    ) || matches!(
                        facts.ssa.value(r2).def(),
                        Definition::Phi { block, .. } if block != ctx.handler && matcher.exc_to_norm.contains_key(block)
                    );
                    if defined_inside_norm || defined_inside_exc {
                        return false;
                    }
                }
            }
            (Operation::Store { slot: s1 }, Operation::Store { slot: s2 }) => {
                if let Some((primary_slot, _)) = ctx.primary
                    && *s2 == primary_slot
                {
                    return false;
                }
                if s1 != s2 {
                    if let Some(&mapped) = matcher.local_map.get(s1) {
                        if mapped != *s2 {
                            return false;
                        }
                    } else if matcher.rev_local_map.contains_key(s2) {
                        return false;
                    } else {
                        matcher.local_map.insert(*s1, *s2);
                        matcher.rev_local_map.insert(*s2, *s1);
                    }
                } else if matcher.local_map.get(s1).is_some_and(|mapped| mapped != s2)
                    || matcher
                        .rev_local_map
                        .get(s2)
                        .is_some_and(|mapped| mapped != s1)
                {
                    return false;
                }
            }
            (
                Operation::Increment {
                    slot: s1,
                    amount: a1,
                },
                Operation::Increment {
                    slot: s2,
                    amount: a2,
                },
            ) => {
                if a1 != a2 {
                    return false;
                }
                if let Some((primary_slot, _)) = ctx.primary
                    && *s2 == primary_slot
                {
                    return false;
                }
                if s1 != s2 {
                    if matcher.local_map.get(s1) != Some(s2) {
                        return false;
                    }
                } else if matcher.local_map.get(s1).is_some_and(|mapped| mapped != s2)
                    || matcher
                        .rev_local_map
                        .get(s2)
                        .is_some_and(|mapped| mapped != s1)
                {
                    return false;
                }
            }
            (Operation::Comparison { op: o1, .. }, Operation::Comparison { op: o2, .. }) => {
                if o1 != o2 {
                    return false;
                }
            }
            (Operation::Other, Operation::Other) => {
                if n_step.instruction.opcode() != e_step.instruction.opcode() {
                    return false;
                }
            }
            (Operation::Return, Operation::Return) => {
                if n_step.instruction.opcode() != e_step.instruction.opcode() {
                    return false;
                }
            }
            _ => {
                if n_op != e_op {
                    return false;
                }
            }
        }
        // Verify stack operands are produced by paired instructions inside the copy.
        let n_operands = stack_operands(n_step.instruction);
        let e_operands = stack_operands(e_step.instruction);
        if n_operands.len() != e_operands.len() {
            return false;
        }
        for ((_, nv), (_, ev)) in n_operands.iter().zip(e_operands.iter()) {
            let nr = facts.resolve(*nv);
            let er = facts.resolve(*ev);
            match (facts.ssa.value(nr).def(), facts.ssa.value(er).def()) {
                (
                    Definition::Instruction { bci: nb, .. },
                    Definition::Instruction { bci: eb, .. },
                ) => {
                    if matcher.norm_bci_to_exc_bci.get(nb) != Some(eb) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        matcher.norm_bci_to_exc_bci.insert(n_bci, e_bci);
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn match_dual_copy_dag(
    facts: &mut Facts<'_>,
    ctx: &DualCopyContext<'_>,
    matcher: &mut DualCopyMatcher,
    active_norm: &mut BTreeSet<CanonicalBlockId>,
    n_blk: &CanonicalBlockId,
    n_start: u32,
    e_blk: &CanonicalBlockId,
    e_start: u32,
    is_root: bool,
) -> Result<bool, StopReason> {
    facts.charge(n_blk.bci())?;
    facts.charge(e_blk.bci())?;
    if matcher.norm_blocks.len() >= MAX_ABRUPT_FINALLY_BLOCKS
        || matcher.exc_blocks.len() >= MAX_ABRUPT_FINALLY_BLOCKS
    {
        return Ok(false);
    }
    // Disjointness: normal copy and exceptional copy MUST never collide on the same block.
    // This guarantees a catch-all falling through/jumping into a shared post-try `join` is refused.
    if n_blk == e_blk || ctx.protected_blocks.contains(e_blk) {
        return Ok(false);
    }
    if active_norm.contains(n_blk) {
        return Ok(false);
    }

    let e_insns = block_bcis_from(facts, e_blk, e_start);
    let e_succs = facts.view.successor_ids(e_blk);

    // Check whether `e_blk` is a normal-completion leaf ending in `[aload primary, athrow]`.
    let exc_is_normal_leaf = !ctx.drops_caught_with_pop
        && e_succs.is_empty()
        && e_insns.len() >= 2
        && caught_value_rethrown(
            facts,
            ctx.handler_first,
            e_insns[e_insns.len() - 2],
            e_insns[e_insns.len() - 1],
        );

    if exc_is_normal_leaf {
        let e_load = e_insns[e_insns.len() - 2];
        let e_throw = e_insns[e_insns.len() - 1];
        if covering_ordinals(facts, e_load).as_slice() != ctx.enclosing_rows
            || covering_ordinals(facts, e_throw).as_slice() != ctx.enclosing_rows
        {
            return Ok(false);
        }
        let e_prefix = &e_insns[..e_insns.len() - 2];

        // If `e_blk` was already matched before (diamond converging on the same rethrow block),
        // verify it maps back to the same `n_blk`!
        if let Some(prev_n) = matcher.exc_to_norm.get(e_blk) {
            return Ok(prev_n == n_blk
                && !is_root
                && e_start == e_blk.bci()
                && n_start == n_blk.bci());
        }
        if let Some(prev_e) = matcher.norm_to_exc.get(n_blk) {
            return Ok(prev_e == e_blk
                && !is_root
                && e_start == e_blk.bci()
                && n_start == n_blk.bci());
        }

        let n_insns = block_bcis_from(facts, n_blk, n_start);
        let n_succs = facts.view.successor_ids(n_blk);

        // Case 1: SavedReturn normal-completion leaf (`[prefix..., load saved, return]`).
        if let Some((save_bci, _, _)) = ctx.candidate_save
            && n_succs.is_empty()
            && n_insns.len() == e_prefix.len() + 2
            && saved_value_returned(
                facts,
                save_bci,
                n_insns[n_insns.len() - 2],
                n_insns[n_insns.len() - 1],
            )
            && matcher.join_target.is_none()
        {
            let n_load = n_insns[n_insns.len() - 2];
            let n_ret = n_insns[n_insns.len() - 1];
            if covering_ordinals(facts, n_load).as_slice() != ctx.enclosing_rows
                || covering_ordinals(facts, n_ret).as_slice() != ctx.enclosing_rows
            {
                return Ok(false);
            }
            let n_prefix = &n_insns[..n_insns.len() - 2];
            if !instructions_isomorphic(facts, ctx, matcher, n_prefix, e_prefix) {
                return Ok(false);
            }
            matcher.norm_to_exc.insert(n_blk.clone(), e_blk.clone());
            matcher.exc_to_norm.insert(e_blk.clone(), n_blk.clone());
            matcher.exc_blocks.push(e_blk.clone());
            matcher.primary_rethrow_loads.insert(e_load);
            matcher.saved_return_leaves.push((n_load, n_ret));
            if e_prefix.is_empty() && !is_root {
                matcher.normal_exit_boundaries.push(n_blk.clone());
                matcher.owned_normal_exit_blocks.push(n_blk.clone());
            } else {
                matcher.norm_blocks.push(n_blk.clone());
                matcher.skipped_finally_bcis.push(n_load);
                matcher.skipped_finally_bcis.push(n_ret);
            }
            return Ok(true);
        }

        // Case 2: Void / Joined normal-completion leaf (no SavedReturn).
        if !matcher.saved_return_leaves.is_empty() {
            return Ok(false);
        }
        // Subcase 2a: pure `[aload primary, athrow]` paired with direct branch target `join` block
        // (not owned by `finally` — `n_blk` IS the post-finally continuation `join`!).
        if e_prefix.is_empty() && !is_root && !ctx.protected_blocks.contains(n_blk) {
            // Check whether `n_blk` is a pure `goto join` block or is itself `join`.
            if n_insns.len() == 1
                && facts.op(n_insns[0]) == Some(&Operation::Transfer)
                && n_succs.len() == 1
                && covering_ordinals(facts, n_insns[0]).as_slice() == ctx.enclosing_rows
            {
                let target = n_succs[0].clone();
                if target == *e_blk || ctx.protected_blocks.contains(&target) {
                    return Ok(false);
                }
                if let Some(existing) = &matcher.join_target
                    && existing != &target
                {
                    return Ok(false);
                }
                matcher.join_target = Some(target);
                matcher.norm_to_exc.insert(n_blk.clone(), e_blk.clone());
                matcher.exc_to_norm.insert(e_blk.clone(), n_blk.clone());
                matcher.exc_blocks.push(e_blk.clone());
                matcher.primary_rethrow_loads.insert(e_load);
                matcher.normal_exit_boundaries.push(n_blk.clone());
                matcher.owned_normal_exit_blocks.push(n_blk.clone());
                return Ok(true);
            } else {
                if let Some(existing) = &matcher.join_target
                    && existing != n_blk
                {
                    return Ok(false);
                }
                matcher.join_target = Some(n_blk.clone());
                matcher.norm_to_exc.insert(n_blk.clone(), e_blk.clone());
                matcher.exc_to_norm.insert(e_blk.clone(), n_blk.clone());
                matcher.exc_blocks.push(e_blk.clone());
                matcher.primary_rethrow_loads.insert(e_load);
                matcher.normal_exit_boundaries.push(n_blk.clone());
                return Ok(true);
            }
        }
        // Subcase 2b: non-empty prefix followed by `goto join` or fallthrough to `join`.
        if n_succs.len() == 1 {
            let target = n_succs[0].clone();
            if target == *e_blk || ctx.protected_blocks.contains(&target) {
                return Ok(false);
            }
            let has_goto = n_insns
                .last()
                .is_some_and(|bci| facts.op(*bci) == Some(&Operation::Transfer));
            let n_prefix = if has_goto {
                &n_insns[..n_insns.len() - 1]
            } else {
                n_insns.as_slice()
            };
            if has_goto
                && covering_ordinals(facts, *n_insns.last().unwrap()).as_slice()
                    != ctx.enclosing_rows
            {
                return Ok(false);
            }
            if !instructions_isomorphic(facts, ctx, matcher, n_prefix, e_prefix) {
                return Ok(false);
            }
            if let Some(existing) = &matcher.join_target
                && existing != &target
            {
                return Ok(false);
            }
            matcher.join_target = Some(target.clone());
            matcher.norm_to_exc.insert(n_blk.clone(), e_blk.clone());
            matcher.exc_to_norm.insert(e_blk.clone(), n_blk.clone());
            matcher.norm_blocks.push(n_blk.clone());
            matcher.exc_blocks.push(e_blk.clone());
            matcher.primary_rethrow_loads.insert(e_load);
            matcher.normal_exit_boundaries.push(target);
            if has_goto {
                matcher.skipped_finally_bcis.push(*n_insns.last().unwrap());
            }
            return Ok(true);
        }
        return Ok(false);
    }

    // Non-normal-completion block (either already paired diamond merge, abrupt exit leaf, or internal).
    if let Some(prev_e) = matcher.norm_to_exc.get(n_blk) {
        return Ok(prev_e == e_blk && !is_root && n_start == n_blk.bci() && e_start == e_blk.bci());
    }
    if matcher.exc_to_norm.contains_key(e_blk) {
        return Ok(false);
    }
    if !is_root && ctx.protected_blocks.contains(n_blk) {
        return Ok(false);
    }

    let n_insns = block_bcis_from(facts, n_blk, n_start);
    let n_succs = facts.view.successor_ids(n_blk);
    if n_insns.is_empty() || e_insns.is_empty() || n_succs.len() != e_succs.len() {
        return Ok(false);
    }
    if !instructions_isomorphic(facts, ctx, matcher, &n_insns, &e_insns) {
        return Ok(false);
    }

    matcher.norm_to_exc.insert(n_blk.clone(), e_blk.clone());
    matcher.exc_to_norm.insert(e_blk.clone(), n_blk.clone());
    matcher.norm_blocks.push(n_blk.clone());
    matcher.exc_blocks.push(e_blk.clone());

    match n_succs.len() {
        0 => {
            let n_last = *n_insns.last().unwrap();
            let e_last = *e_insns.last().unwrap();
            match (facts.op(n_last), facts.op(e_last)) {
                (Some(Operation::Return), Some(Operation::Return)) => {
                    if let Some(step) = facts.step(n_last) {
                        matcher
                            .abrupt_return_opcodes
                            .push(step.instruction.opcode());
                    }
                    matcher.abrupt_exit_count += 1;
                    Ok(true)
                }
                (Some(Operation::Throw), Some(Operation::Throw)) => {
                    matcher.abrupt_exit_count += 1;
                    Ok(true)
                }
                _ => Ok(false),
            }
        }
        1 => {
            active_norm.insert(n_blk.clone());
            let ok = match_dual_copy_dag(
                facts,
                ctx,
                matcher,
                active_norm,
                &n_succs[0],
                n_succs[0].bci(),
                &e_succs[0],
                e_succs[0].bci(),
                false,
            )?;
            active_norm.remove(n_blk);
            Ok(ok)
        }
        2 => {
            let n_term = *n_insns.last().unwrap();
            let e_term = *e_insns.last().unwrap();
            let (Some((n_op, n_taken, n_fall)), Some((e_op, e_taken, e_fall))) = (
                comparison_successors(facts, n_blk, n_term),
                comparison_successors(facts, e_blk, e_term),
            ) else {
                return Ok(false);
            };
            if n_op != e_op {
                return Ok(false);
            }
            active_norm.insert(n_blk.clone());
            let ok = match_dual_copy_dag(
                facts,
                ctx,
                matcher,
                active_norm,
                &n_taken,
                n_taken.bci(),
                &e_taken,
                e_taken.bci(),
                false,
            )? && match_dual_copy_dag(
                facts,
                ctx,
                matcher,
                active_norm,
                &n_fall,
                n_fall.bci(),
                &e_fall,
                e_fall.bci(),
                false,
            )?;
            active_norm.remove(n_blk);
            Ok(ok)
        }
        _ => Ok(false),
    }
}

/// Proves conditional and unconditional abrupt `finally` blocks (both dual-copy and exception-only
/// `try`, including nested inside outer `try/catch` and `pop`-dropping catch-all handlers).
///
/// Only claims shapes where `finally` has at least one explicit abrupt exit (`return`/`throw`),
/// leaving ordinary non-abrupt `finally` certificates completely untouched.
pub(super) fn prove_abrupt_finally(
    facts: &mut Facts<'_>,
    current: &CanonicalBlockId,
) -> Result<Option<Plan>, StopReason> {
    let start = current.bci();
    let end = facts.end_of(current);
    // Pick the innermost catch-all row starting inside `current`.
    let Some(row) = facts
        .handlers
        .iter()
        .filter(|row| {
            row.catch_type_index.is_none()
                && start <= row.start_bci
                && row.start_bci < end
                && row.start_bci < row.end_bci
        })
        .min_by_key(|row| row.ordinal)
        .cloned()
    else {
        return Ok(None);
    };
    let Some(handler) = facts.row_handler(&row) else {
        return Ok(None);
    };
    let Some(handler_node) = facts.view.index_of(&handler) else {
        return Ok(None);
    };
    // Handler must have zero normal predecessors.
    if !facts.view.predecessors(handler_node).is_empty() || handler == *current {
        return Ok(None);
    }
    let handler_first = handler.bci();
    let (primary, drops_caught_with_pop) = if handler_binding(facts, handler_first)
        && let Some((slot, val)) = local_store_written_value(facts, handler_first)
    {
        (Some((slot, val)), false)
    } else if handler_pop_binding(facts, handler_first) {
        (None, true)
    } else {
        return Ok(None);
    };
    let exc_start_bci = facts.span_end(handler_first);
    if exc_start_bci >= facts.end_of(&handler) {
        return Ok(None);
    }

    // Optional separate self-covering catch-all row protecting only `handler_first`.
    let binding_row = facts
        .handlers
        .iter()
        .find(|other| {
            other.ordinal > row.ordinal
                && other.catch_type_index.is_none()
                && other.handler_bci == row.handler_bci
                && other.start_bci == handler_first
                && other.end_bci == exc_start_bci
        })
        .cloned();
    let inner_max_ordinal = binding_row
        .as_ref()
        .map_or(row.ordinal, |other| other.ordinal);
    let self_covered_by_row = row.end_bci == exc_start_bci;

    // Enclosing outer rows covering the entire inner construct (e.g. outer `try/catch`).
    let enclosing_rows: Vec<u32> = facts
        .handlers
        .iter()
        .filter(|other| {
            other.ordinal > inner_max_ordinal
                && other.start_bci <= row.start_bci
                && other.end_bci >= row.end_bci
        })
        .map(|other| other.ordinal)
        .collect();
    let mut expected_try_rows = Vec::with_capacity(enclosing_rows.len() + 1);
    expected_try_rows.push(row.ordinal);
    expected_try_rows.extend_from_slice(&enclosing_rows);

    let expected_binding_rows: Vec<u32> = if self_covered_by_row {
        expected_try_rows.clone()
    } else if let Some(b_row) = &binding_row {
        let mut rows = Vec::with_capacity(enclosing_rows.len() + 1);
        rows.push(b_row.ordinal);
        rows.extend_from_slice(&enclosing_rows);
        rows
    } else {
        enclosing_rows.clone()
    };
    if covering_ordinals(facts, handler_first) != expected_binding_rows {
        return Ok(None);
    }

    // Validate optional lead instructions in `current` before `row.start_bci`.
    let lead = (start, row.start_bci);
    if lead.0 < lead.1 {
        if !facts.statement_free_with_discarded_calls(lead) {
            return Ok(None);
        }
        for bci in facts.bcis(lead) {
            facts.charge(bci)?;
            if facts.block_of(bci) != Some(current)
                || covering_ordinals(facts, bci) != enclosing_rows
            {
                return Ok(None);
            }
        }
    }

    let is_exception_only = row.end_bci == handler_first || self_covered_by_row;
    let protected_range = if self_covered_by_row {
        (row.start_bci, handler_first)
    } else {
        (row.start_bci, row.end_bci)
    };
    if protected_range.0 >= protected_range.1 {
        return Ok(None);
    }
    let protected_blocks_vec = facts.blocks_in(protected_range);
    if protected_blocks_vec.is_empty() || protected_blocks_vec.len() > MAX_ABRUPT_FINALLY_BLOCKS {
        return Ok(None);
    }
    let protected_blocks: BTreeSet<CanonicalBlockId> =
        protected_blocks_vec.iter().cloned().collect();
    if !protected_blocks.contains(current) {
        return Ok(None);
    }
    // Check single-entry and exact row coverage of every instruction in `protected_range`.
    for block in &protected_blocks {
        facts.charge(block.bci())?;
        if block != current {
            let Some(node) = facts.view.index_of(block) else {
                return Ok(None);
            };
            if facts.view.predecessors(node).iter().any(|pred| {
                facts
                    .view
                    .id_of(*pred)
                    .is_none_or(|id| !protected_blocks.contains(id))
            }) {
                return Ok(None);
            }
        }
        for instruction in facts.in_block(block) {
            let bci = instruction.bci();
            if bci < protected_range.0 || bci >= protected_range.1 {
                continue;
            }
            facts.charge(bci)?;
            if facts.op(bci) == Some(&Operation::Return) {
                return Ok(None);
            }
            if covering_ordinals(facts, bci) != expected_try_rows {
                return Ok(None);
            }
        }
    }

    if is_exception_only {
        // Exception-only `try`: every path inside `protected_blocks` must stay inside
        // `protected_blocks` and terminate in `athrow`.
        let mut last_body_throw = None;
        for block in &protected_blocks {
            let succs = facts.view.successor_ids(block);
            if succs.is_empty() {
                let last_bci = facts
                    .in_block(block)
                    .iter()
                    .map(SsaInstruction::bci)
                    .rfind(|bci| *bci >= protected_range.0 && *bci < protected_range.1);
                if !last_bci.is_some_and(|bci| facts.op(bci) == Some(&Operation::Throw)) {
                    return Ok(None);
                }
                last_body_throw = last_bci;
            } else if succs.iter().any(|succ| !protected_blocks.contains(succ)) {
                return Ok(None);
            }
        }
        let Some(body_throw) = last_body_throw else {
            return Ok(None);
        };

        // Walk the acyclic exceptional `finally` DAG rooted at `(handler, exc_start_bci)`.
        let mut visited_exc: BTreeSet<CanonicalBlockId> = BTreeSet::new();
        let mut active_exc: BTreeSet<CanonicalBlockId> = BTreeSet::new();
        let mut finally_blocks: Vec<CanonicalBlockId> = Vec::new();
        let mut normal_exit_boundaries: Vec<CanonicalBlockId> = Vec::new();
        let mut skipped_finally_bcis: Vec<u32> = Vec::new();
        let mut primary_rethrow_loads: BTreeSet<u32> = BTreeSet::new();
        let mut rethrow_tail_bcis: Vec<u32> = Vec::new();
        let mut abrupt_exit_count = 0usize;

        #[allow(clippy::too_many_arguments)]
        fn walk_exc_only_dag(
            facts: &mut Facts<'_>,
            handler_first: u32,
            drops_caught_with_pop: bool,
            enclosing_rows: &[u32],
            protected_blocks: &BTreeSet<CanonicalBlockId>,
            blk: &CanonicalBlockId,
            start_bci: u32,
            is_root: bool,
            visited: &mut BTreeSet<CanonicalBlockId>,
            active: &mut BTreeSet<CanonicalBlockId>,
            finally_blocks: &mut Vec<CanonicalBlockId>,
            normal_exit_boundaries: &mut Vec<CanonicalBlockId>,
            skipped_finally_bcis: &mut Vec<u32>,
            primary_rethrow_loads: &mut BTreeSet<u32>,
            rethrow_tail_bcis: &mut Vec<u32>,
            abrupt_exit_count: &mut usize,
        ) -> Result<bool, StopReason> {
            facts.charge(blk.bci())?;
            if visited.len() >= MAX_ABRUPT_FINALLY_BLOCKS
                || protected_blocks.contains(blk)
                || active.contains(blk)
            {
                return Ok(false);
            }
            if visited.contains(blk) {
                return Ok(!is_root && start_bci == blk.bci());
            }
            let insns = block_bcis_from(facts, blk, start_bci);
            if insns.is_empty() {
                return Ok(false);
            }
            for &bci in &insns {
                if !abrupt_finally_op_supported(facts, bci)
                    || covering_ordinals(facts, bci).as_slice() != enclosing_rows
                {
                    return Ok(false);
                }
            }
            visited.insert(blk.clone());
            let succs = facts.view.successor_ids(blk);
            if succs.is_empty() {
                if !drops_caught_with_pop
                    && insns.len() >= 2
                    && caught_value_rethrown(
                        facts,
                        handler_first,
                        insns[insns.len() - 2],
                        insns[insns.len() - 1],
                    )
                {
                    let load = insns[insns.len() - 2];
                    let throw = insns[insns.len() - 1];
                    primary_rethrow_loads.insert(load);
                    rethrow_tail_bcis.push(load);
                    rethrow_tail_bcis.push(throw);
                    if insns.len() == 2 && !is_root {
                        normal_exit_boundaries.push(blk.clone());
                    } else if insns.len() > 2 {
                        finally_blocks.push(blk.clone());
                        skipped_finally_bcis.push(load);
                        skipped_finally_bcis.push(throw);
                    } else {
                        // Pure empty finally (`astore; aload; athrow`) is not abrupt.
                        return Ok(false);
                    }
                    return Ok(true);
                }
                let last = *insns.last().unwrap();
                if matches!(facts.op(last), Some(Operation::Return | Operation::Throw)) {
                    *abrupt_exit_count += 1;
                    finally_blocks.push(blk.clone());
                    return Ok(true);
                }
                return Ok(false);
            }
            finally_blocks.push(blk.clone());
            active.insert(blk.clone());
            let mut ok = true;
            match succs.len() {
                1 => {
                    ok = walk_exc_only_dag(
                        facts,
                        handler_first,
                        drops_caught_with_pop,
                        enclosing_rows,
                        protected_blocks,
                        &succs[0],
                        succs[0].bci(),
                        false,
                        visited,
                        active,
                        finally_blocks,
                        normal_exit_boundaries,
                        skipped_finally_bcis,
                        primary_rethrow_loads,
                        rethrow_tail_bcis,
                        abrupt_exit_count,
                    )?;
                }
                2 => {
                    let term = *insns.last().unwrap();
                    if comparison_successors(facts, blk, term).is_none() {
                        ok = false;
                    } else {
                        for succ in &succs {
                            if !walk_exc_only_dag(
                                facts,
                                handler_first,
                                drops_caught_with_pop,
                                enclosing_rows,
                                protected_blocks,
                                succ,
                                succ.bci(),
                                false,
                                visited,
                                active,
                                finally_blocks,
                                normal_exit_boundaries,
                                skipped_finally_bcis,
                                primary_rethrow_loads,
                                rethrow_tail_bcis,
                                abrupt_exit_count,
                            )? {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
                _ => ok = false,
            }
            active.remove(blk);
            Ok(ok)
        }

        if !walk_exc_only_dag(
            facts,
            handler_first,
            drops_caught_with_pop,
            &enclosing_rows,
            &protected_blocks,
            &handler,
            exc_start_bci,
            true,
            &mut visited_exc,
            &mut active_exc,
            &mut finally_blocks,
            &mut normal_exit_boundaries,
            &mut skipped_finally_bcis,
            &mut primary_rethrow_loads,
            &mut rethrow_tail_bcis,
            &mut abrupt_exit_count,
        )? {
            return Ok(None);
        }
        if abrupt_exit_count == 0 || finally_blocks.is_empty() {
            return Ok(None);
        }
        // Single-entry predecessor closure for every block in `visited_exc` (other than `handler`).
        for blk in &visited_exc {
            if blk == &handler {
                continue;
            }
            let Some(node) = facts.view.index_of(blk) else {
                return Ok(None);
            };
            if facts.view.predecessors(node).iter().any(|pred| {
                facts
                    .view
                    .id_of(*pred)
                    .is_none_or(|id| !visited_exc.contains(id))
            }) {
                return Ok(None);
            }
        }
        // Global primary non-leakage proof: `primary` is ONLY read at proved rethrow leaves!
        if let Some((_, primary_val)) = primary {
            let uses = facts.ssa.value(facts.resolve(primary_val)).uses();
            let used_bcis: BTreeSet<u32> = uses.iter().filter_map(|u| u.bci()).collect();
            if uses.len() != primary_rethrow_loads.len() || used_bcis != primary_rethrow_loads {
                return Ok(None);
            }
        } else if !primary_rethrow_loads.is_empty() {
            return Ok(None);
        }

        let mut owned: Vec<CanonicalBlockId> = protected_blocks
            .iter()
            .chain(visited_exc.iter())
            .cloned()
            .collect();
        owned.sort_by_key(CanonicalBlockId::bci);
        owned.dedup();

        // No foreign exception-table row or foreign exception edge may target any block in `owned`.
        let own_binding = binding_row.as_ref().map(|b| b.ordinal);
        let owned_set: BTreeSet<&CanonicalBlockId> = owned.iter().collect();
        facts.charge(start)?;
        if facts.handlers.iter().any(|other| {
            other.ordinal != row.ordinal
                && Some(other.ordinal) != own_binding
                && owned.iter().any(|b| {
                    b.bci() == other.handler_bci
                        || (b.bci() <= other.handler_bci && other.handler_bci < facts.end_of(b))
                })
        }) || facts.canonical.edges().iter().any(|edge| {
            matches!(
                edge.kind(),
                CanonicalEdgeKind::Exception { handler_ordinal }
                    if handler_ordinal != row.ordinal && Some(handler_ordinal) != own_binding
            ) && owned_set.contains(edge.to())
        }) {
            return Ok(None);
        }

        let mut elided_bcis = vec![handler_first];
        elided_bcis.extend(rethrow_tail_bcis);
        elided_bcis.sort_unstable();
        elided_bcis.dedup();
        skipped_finally_bcis.sort_unstable();
        skipped_finally_bcis.dedup();
        normal_exit_boundaries.sort_by_key(CanonicalBlockId::bci);
        normal_exit_boundaries.dedup();
        finally_blocks.sort_by_key(CanonicalBlockId::bci);
        finally_blocks.dedup();

        let cleanup_end = finally_blocks
            .iter()
            .map(|b| facts.end_of(b))
            .max()
            .unwrap_or(exc_start_bci);
        let mut plan_facts: Vec<u32> = owned
            .iter()
            .flat_map(|b| facts.in_block(b).iter().map(SsaInstruction::bci))
            .collect();
        plan_facts.sort_unstable();
        plan_facts.dedup();

        let completion = if primary_rethrow_loads.is_empty() {
            FinallyCompletion::AbruptTerminal {
                dead_save: None,
                drops_caught_with_pop,
            }
        } else {
            FinallyCompletion::Throws {
                throw_bci: body_throw,
            }
        };

        return Ok(Some(Plan {
            shape: Shape::Finally {
                cleanup: (exc_start_bci, cleanup_end),
                completion,
                row_ordinal: row.ordinal,
                structured: true,
            },
            lead,
            body: protected_range,
            owned,
            join: None,
            enclosing: None,
            finally_fallthrough: None,
            nested_finally: Some(NestedFinallyCleanup::Structured(StructuredFinally {
                entry: handler,
                blocks: finally_blocks,
                normal_exit_boundaries,
                elided_bcis,
                skipped_finally_bcis,
                binding_row: binding_row.map(|b| b.ordinal),
            })),
            facts: plan_facts,
        }));
    }

    // Dual-copy `try` (normal copy rooted at `row.end_bci`, exceptional copy rooted after `handler_first`).
    let Some(norm_root) = facts.block_of(row.end_bci).cloned() else {
        return Ok(None);
    };
    if norm_root == handler {
        return Ok(None);
    }
    // Check normal exits of `protected_blocks`: every normal exit must reach `norm_root` (at `row.end_bci`),
    // and blocks with 0 successors must end in `athrow`.
    for block in &protected_blocks {
        if *block == norm_root && block.bci() < row.end_bci && row.end_bci < facts.end_of(block) {
            // Fused across `row.end_bci`: falls directly into `row.end_bci`.
            continue;
        }
        let succs = facts.view.successor_ids(block);
        if succs.is_empty() {
            let last_bci = facts
                .in_block(block)
                .iter()
                .map(SsaInstruction::bci)
                .rfind(|bci| *bci >= protected_range.0 && *bci < protected_range.1);
            if !last_bci.is_some_and(|bci| facts.op(bci) == Some(&Operation::Throw)) {
                return Ok(None);
            }
        } else {
            for succ in succs {
                if !protected_blocks.contains(&succ) && succ != norm_root {
                    return Ok(None);
                }
            }
        }
    }
    // If `norm_root` is a separate block (`norm_root.bci() == row.end_bci`), every normal
    // predecessor of `norm_root` must lie inside `protected_blocks`.
    if norm_root.bci() == row.end_bci {
        let Some(norm_node) = facts.view.index_of(&norm_root) else {
            return Ok(None);
        };
        let preds = facts.view.predecessors(norm_node);
        if preds.is_empty()
            || preds.iter().any(|pred| {
                facts
                    .view
                    .id_of(*pred)
                    .is_none_or(|id| !protected_blocks.contains(id))
            })
        {
            return Ok(None);
        }
    }

    // Check optional save store right before `row.end_bci` (either SavedReturn or AbruptTerminal dead_save).
    let candidate_save = facts
        .previous_bci(row.end_bci)
        .filter(|&prev| {
            protected_range.0 <= prev
                && prev < protected_range.1
                && facts.block_of(prev) == Some(&norm_root)
        })
        .and_then(|prev| {
            local_store_written_value(facts, prev).map(|(slot, val)| (prev, slot, val))
        });

    let ctx = DualCopyContext {
        handler: &handler,
        handler_first,
        primary,
        drops_caught_with_pop,
        candidate_save,
        protected_blocks: &protected_blocks,
        enclosing_rows: &enclosing_rows,
    };
    let mut matcher = DualCopyMatcher::default();
    let mut active_norm = BTreeSet::new();
    if !match_dual_copy_dag(
        facts,
        &ctx,
        &mut matcher,
        &mut active_norm,
        &norm_root,
        row.end_bci,
        &handler,
        exc_start_bci,
        true,
    )? {
        return Ok(None);
    }
    if matcher.abrupt_exit_count == 0 || matcher.norm_blocks.is_empty() {
        return Ok(None);
    }

    // Check internal predecessor closure for normal copy blocks (excluding `norm_root` and external `join`)
    // and exceptional copy blocks (excluding `handler`).
    let norm_owned_set: BTreeSet<CanonicalBlockId> = matcher
        .norm_blocks
        .iter()
        .chain(matcher.owned_normal_exit_blocks.iter())
        .cloned()
        .collect();
    for blk in &norm_owned_set {
        if blk == &norm_root {
            continue;
        }
        let Some(node) = facts.view.index_of(blk) else {
            return Ok(None);
        };
        if facts.view.predecessors(node).iter().any(|pred| {
            facts
                .view
                .id_of(*pred)
                .is_none_or(|id| !norm_owned_set.contains(id))
        }) {
            return Ok(None);
        }
    }
    let exc_set: BTreeSet<CanonicalBlockId> = matcher.exc_blocks.iter().cloned().collect();
    for blk in &exc_set {
        if blk == &handler {
            continue;
        }
        let Some(node) = facts.view.index_of(blk) else {
            return Ok(None);
        };
        if facts.view.predecessors(node).iter().any(|pred| {
            facts
                .view
                .id_of(*pred)
                .is_none_or(|id| !exc_set.contains(id))
        }) {
            return Ok(None);
        }
    }

    // Global primary non-leakage proof across the entire method!
    if let Some((_, primary_val)) = primary {
        let uses = facts.ssa.value(facts.resolve(primary_val)).uses();
        let used_bcis: BTreeSet<u32> = uses.iter().filter_map(|u| u.bci()).collect();
        if uses.len() != matcher.primary_rethrow_loads.len()
            || used_bcis != matcher.primary_rethrow_loads
        {
            return Ok(None);
        }
    } else if !matcher.primary_rethrow_loads.is_empty() {
        return Ok(None);
    }

    // Verify any remapped copy-local temp slots do not escape either copy.
    let norm_bci_set: BTreeSet<u32> = matcher.norm_bci_to_exc_bci.keys().copied().collect();
    let exc_bci_set: BTreeSet<u32> = matcher.norm_bci_to_exc_bci.values().copied().collect();
    for (&s1, &s2) in &matcher.local_map {
        for &bci in &norm_bci_set {
            if let Some((slot, val)) = local_store_written_value(facts, bci)
                && slot == s1
                && facts
                    .ssa
                    .value(facts.resolve(val))
                    .uses()
                    .iter()
                    .any(|u| u.bci().is_none_or(|ub| !norm_bci_set.contains(&ub)))
            {
                return Ok(None);
            }
        }
        for &bci in &exc_bci_set {
            if let Some((slot, val)) = local_store_written_value(facts, bci)
                && slot == s2
                && facts
                    .ssa
                    .value(facts.resolve(val))
                    .uses()
                    .iter()
                    .any(|u| u.bci().is_none_or(|ub| !exc_bci_set.contains(&ub)))
            {
                return Ok(None);
            }
        }
    }

    let mut elided_bcis: Vec<u32> = matcher
        .exc_blocks
        .iter()
        .flat_map(|b| facts.in_block(b).iter().map(SsaInstruction::bci))
        .collect();

    let (completion, plan_join) = if !matcher.saved_return_leaves.is_empty() {
        let Some((save_bci, _, saved_val)) = candidate_save else {
            return Ok(None);
        };
        let load_bcis: BTreeSet<u32> = matcher
            .saved_return_leaves
            .iter()
            .map(|(load, _)| *load)
            .collect();
        let saved_uses = facts.ssa.value(facts.resolve(saved_val)).uses();
        let saved_used_bcis: BTreeSet<u32> = saved_uses.iter().filter_map(|u| u.bci()).collect();
        if saved_uses.len() != load_bcis.len() || saved_used_bcis != load_bcis {
            return Ok(None);
        }
        elided_bcis.push(save_bci);
        elided_bcis.extend(load_bcis);
        let (_, returns_bci) = matcher.saved_return_leaves[0];
        (
            FinallyCompletion::SavedReturn {
                save: save_bci,
                returns: returns_bci,
            },
            None,
        )
    } else if let Some(join_blk) = matcher.join_target.clone() {
        (
            FinallyCompletion::Void {
                binding_row: binding_row.as_ref().map_or(row.ordinal, |b| b.ordinal),
                final_return: join_blk.bci(),
            },
            Some(join_blk),
        )
    } else {
        // Unconditional abrupt `finally`: ZERO normal-completion leaves -> `plan.join == None`!
        let dead_save = candidate_save.and_then(|(save_bci, _, _)| {
            is_dead_return_save(facts, save_bci, &matcher.abrupt_return_opcodes).then_some(save_bci)
        });
        if let Some(save_bci) = dead_save {
            elided_bcis.push(save_bci);
        }
        (
            FinallyCompletion::AbruptTerminal {
                dead_save,
                drops_caught_with_pop,
            },
            None,
        )
    };

    let mut owned: Vec<CanonicalBlockId> = protected_blocks
        .iter()
        .chain(norm_owned_set.iter())
        .chain(exc_set.iter())
        .cloned()
        .collect();
    owned.sort_by_key(CanonicalBlockId::bci);
    owned.dedup();
    if let Some(join_blk) = &plan_join
        && owned.contains(join_blk)
    {
        return Ok(None);
    }

    // No foreign exception-table row or foreign exception edge may target any block in `owned`.
    let own_binding = binding_row.as_ref().map(|b| b.ordinal);
    let owned_set: BTreeSet<&CanonicalBlockId> = owned.iter().collect();
    facts.charge(start)?;
    if facts.handlers.iter().any(|other| {
        other.ordinal != row.ordinal
            && Some(other.ordinal) != own_binding
            && owned.iter().any(|b| {
                b.bci() == other.handler_bci
                    || (b.bci() <= other.handler_bci && other.handler_bci < facts.end_of(b))
            })
    }) || facts.canonical.edges().iter().any(|edge| {
        matches!(
            edge.kind(),
            CanonicalEdgeKind::Exception { handler_ordinal }
                if handler_ordinal != row.ordinal && Some(handler_ordinal) != own_binding
        ) && owned_set.contains(edge.to())
    }) {
        return Ok(None);
    }

    elided_bcis.sort_unstable();
    elided_bcis.dedup();
    matcher.skipped_finally_bcis.sort_unstable();
    matcher.skipped_finally_bcis.dedup();
    matcher
        .normal_exit_boundaries
        .sort_by_key(CanonicalBlockId::bci);
    matcher.normal_exit_boundaries.dedup();
    matcher.norm_blocks.sort_by_key(CanonicalBlockId::bci);
    matcher.norm_blocks.dedup();

    let cleanup_end = matcher
        .norm_blocks
        .iter()
        .map(|b| facts.end_of(b))
        .max()
        .unwrap_or(row.end_bci);
    let mut plan_facts: Vec<u32> = owned
        .iter()
        .flat_map(|b| facts.in_block(b).iter().map(SsaInstruction::bci))
        .collect();
    plan_facts.sort_unstable();
    plan_facts.dedup();

    Ok(Some(Plan {
        shape: Shape::Finally {
            cleanup: (row.end_bci, cleanup_end),
            completion,
            row_ordinal: row.ordinal,
            structured: true,
        },
        lead,
        body: protected_range,
        owned,
        join: plan_join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: Some(NestedFinallyCleanup::Structured(StructuredFinally {
            entry: norm_root,
            blocks: matcher.norm_blocks,
            normal_exit_boundaries: matcher.normal_exit_boundaries,
            elided_bcis,
            skipped_finally_bcis: matcher.skipped_finally_bcis,
            binding_row: binding_row.map(|b| b.ordinal),
        })),
        facts: plan_facts,
    }))
}

#[cfg(test)]
mod finally_copy_tests {
    use super::*;
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::{CancellationToken, Limits};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };

    fn limits() -> Limits {
        Limits {
            input_bytes: 1 << 20,
            archive_entries: 1_000,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 10,
            method_bodies: 10,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 8,
            dependency_depth: 4,
            elapsed_millis: u64::MAX,
        }
    }

    fn proof(class: &[u8], name: &str) -> Option<FinallyCopyProof> {
        proof_with_row(class, name, false)
    }

    fn proof_with_row(class: &[u8], name: &str, competing: bool) -> Option<FinallyCopyProof> {
        probe(class, name, competing, None).unwrap()
    }

    #[test]
    fn branch_throw_return_finally_resources_claims_the_sealed_method() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                let entry = facts.canonical.blocks()[0].id().clone();
                assert_eq!(entry.bci(), 0);
                let Verdict::Claimed(plan) =
                    resources(facts, &crate::pass::JAVA_8, &entry).unwrap()
                else {
                    panic!("the existing resource consumer must claim its complete copy proof");
                };
                assert_eq!(plan.body(), (0, 17));
                assert!(matches!(
                    plan.shape(),
                    Shape::Finally {
                        completion: FinallyCompletion::SavedReturn {
                            save: 16,
                            returns: 26,
                        },
                        cleanup: (17, 25),
                        row_ordinal: 0,
                        structured: true,
                    }
                ));
                assert!(plan.owned().iter().any(|block| block.bci() == 14));
                assert!(plan.owned().iter().any(|block| block.bci() == 27));
            },
        )
        .unwrap()
        .expect("the sealed method's normal and exceptional copies are fully proved");
    }

    fn finthrow_code_start(class: &[u8]) -> usize {
        const CODE: [u8; 38] = [
            0x1a, 0x9c, 0x00, 0x0d, 0xbb, 0x00, 0x26, 0x59, 0x12, 0x28, 0xb7, 0x00, 0x2a, 0xbf,
            0x12, 0x2d, 0x4c, 0xb2, 0x00, 0x2f, 0x12, 0x35, 0xb6, 0x00, 0x37, 0x2b, 0xb0, 0x4d,
            0xb2, 0x00, 0x2f, 0x12, 0x35, 0xb6, 0x00, 0x37, 0x2c, 0xbf,
        ];
        let matches: Vec<_> = class
            .windows(CODE.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == CODE).then_some(at))
            .collect();
        assert_eq!(matches.len(), 1, "the sealed finThrow Code must be unique");
        matches[0]
    }

    fn finthrow_cp_end(class: &[u8]) -> usize {
        let count = u16::from_be_bytes([class[8], class[9]]) as usize;
        let mut at = 10;
        let mut index = 1;
        while index < count {
            let tag = class[at];
            at += 1;
            match tag {
                1 => {
                    let len = u16::from_be_bytes([class[at], class[at + 1]]) as usize;
                    at += 2 + len;
                }
                3 | 4 => at += 4,
                5 | 6 => {
                    at += 8;
                    index += 1;
                }
                7 | 8 | 16 | 19 | 20 => at += 2,
                9 | 10 | 11 | 12 | 17 | 18 => at += 4,
                15 => at += 3,
                other => panic!("unexpected constant pool tag {other}"),
            }
            index += 1;
        }
        at
    }

    fn append_system_err(class: &[u8]) -> (Vec<u8>, u16) {
        let mut changed = class.to_vec();
        let count = u16::from_be_bytes([changed[8], changed[9]]);
        let name = count;
        let name_type = count + 1;
        let field = count + 2;
        let mut entries = vec![1, 0, 3, b'e', b'r', b'r'];
        entries.extend_from_slice(&[12]);
        entries.extend_from_slice(&name.to_be_bytes());
        entries.extend_from_slice(&52_u16.to_be_bytes());
        entries.extend_from_slice(&[9]);
        entries.extend_from_slice(&48_u16.to_be_bytes());
        entries.extend_from_slice(&name_type.to_be_bytes());
        let cp_end = finthrow_cp_end(&changed);
        changed.splice(cp_end..cp_end, entries);
        changed[8..10].copy_from_slice(&(count + 3).to_be_bytes());
        (changed, field)
    }

    fn finthrow_rejects_changed_proof_inputs(label: &str, class: &[u8]) {
        let proof = probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                assert_eq!(
                    facts.ssa.blocks().len(),
                    facts.canonical.blocks().len(),
                    "{label}"
                );
                let entry = facts.canonical.blocks()[0].id().clone();
                assert!(
                    !matches!(
                        resources(facts, &crate::pass::JAVA_8, &entry).unwrap(),
                        Verdict::Claimed(_)
                    ),
                    "{label}: resource routing claimed a changed proof input"
                );
            },
        )
        .unwrap();
        assert!(
            proof.is_none(),
            "{label}: copy proof accepted a changed input"
        );
    }

    #[test]
    fn branch_throw_return_finally_rejects_real_classfile_neighbor_mutations() {
        let original = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        let mut controls = Vec::new();

        let mut argument = original.to_vec();
        let code = finthrow_code_start(original);
        argument[code + 32] = 45; // Handler prints "ok" while normal cleanup prints "ft".
        controls.push(("handler cleanup argument differs", argument));

        let (mut receiver, err_field) = append_system_err(original);
        let code = finthrow_code_start(&receiver);
        receiver[code + 29..code + 31].copy_from_slice(&err_field.to_be_bytes());
        controls.push(("handler cleanup receiver differs", receiver));

        let mut protected_range = original.to_vec();
        let code = finthrow_code_start(original);
        protected_range[code + 42..code + 44].copy_from_slice(&25_u16.to_be_bytes());
        controls.push((
            "protected row covers the normal cleanup call",
            protected_range,
        ));

        let mut wrong_return = original.to_vec();
        let code = finthrow_code_start(original);
        wrong_return[code + 25] = 0x01; // Return null instead of the value saved at BCI16.
        controls.push(("normal completion returns a different value", wrong_return));

        let mut wrong_rethrow = original.to_vec();
        let code = finthrow_code_start(original);
        wrong_rethrow[code + 36] = 0x01; // athrow null changes the thrown identity to NPE.
        controls.push(("handler throws a different value", wrong_rethrow));

        assert_eq!(controls.len(), 5);
        for (label, changed) in controls {
            eprintln!("finThrow analyzed neighbor: {label}");
            finthrow_rejects_changed_proof_inputs(label, &changed);
        }
    }

    #[test]
    fn branch_throw_return_finally_rejects_a_real_extra_normal_exit() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recover-branch-throw-return-finally/boundaries/EXExtraExit.class"
        );
        let proof = probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert_eq!(facts.ssa.blocks().len(), facts.canonical.blocks().len());
                assert!(!facts.ssa.values().is_empty());
            },
        )
        .unwrap();
        assert!(
            proof.is_none(),
            "the extra normal exit must not receive the single-completion copy proof"
        );
    }

    #[test]
    fn branch_throw_return_finally_stops_after_paid_resource_probes() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            delay_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if !matches!(site, LedgerSite::Charge(_)) {
                    return;
                }
                let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(count) {
                    self.token.cancel();
                }
                if self.delay_at == Some(count) {
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }

        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        probe_descriptor(
            class,
            "finThrow",
            b"(I)Ljava/lang/String;",
            false,
            None,
            |facts| {
                let entry = facts.canonical.blocks()[0].id().clone();
                *facts.budget = Budget::new(limits());
                let baseline_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: None,
                    delay_at: None,
                    token: CancellationToken::new(),
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(baseline_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry).unwrap(),
                    Verdict::Claimed(_)
                ));
                let paid = facts.budget.usage().analysis_steps;
                let charges = baseline_observer.charges.load(Ordering::SeqCst);
                assert!(paid > 10 && charges > 10);

                let mut bounded = limits();
                bounded.analysis_steps = paid - 1;
                *facts.budget = Budget::new(bounded);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        written: 0,
                        ..
                    })
                ));
                assert_eq!(facts.budget.usage().analysis_steps, paid - 1);

                let token = CancellationToken::new();
                *facts.budget = Budget::with_cancellation_token(limits(), token.clone());
                let cancel_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: Some(10),
                    delay_at: None,
                    token: token.clone(),
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(cancel_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry),
                    Err(StopReason::Cancelled { at: Some(_) })
                ));
                assert_eq!(cancel_observer.charges.load(Ordering::SeqCst), 10);
                assert_eq!(facts.budget.usage().analysis_steps, 10);

                let mut deadline_limits = limits();
                deadline_limits.elapsed_millis = 100;
                let token = CancellationToken::new();
                *facts.budget = Budget::with_cancellation_token(deadline_limits, token.clone());
                let deadline_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: None,
                    delay_at: Some(10),
                    token,
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(deadline_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                assert!(matches!(
                    resources(facts, &crate::pass::JAVA_8, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                        at: Some(_),
                        ..
                    })
                ));
                assert_eq!(deadline_observer.charges.load(Ordering::SeqCst), 10);
                assert_eq!(facts.budget.usage().analysis_steps, 10);
                *facts.budget = Budget::new(limits());
            },
        )
        .unwrap()
        .expect("the helper's final standalone proof remains complete after each stopped probe");
    }

    fn probe(
        class: &[u8],
        name: &str,
        competing: bool,
        stop: Option<&str>,
    ) -> Result<Option<FinallyCopyProof>, StopReason> {
        probe_descriptor(class, name, b"()I", competing, stop, |_| {})
    }

    fn probe_descriptor(
        class: &[u8],
        name: &str,
        descriptor: &[u8],
        competing: bool,
        stop: Option<&str>,
        inspect: impl FnOnce(&mut Facts<'_>),
    ) -> Result<Option<FinallyCopyProof>, StopReason> {
        let mut budget = Budget::new(limits());
        let snapshot =
            ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget).unwrap();
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed = analyze_method_ir(&[snapshot], &request, &mut budget).unwrap();
        let ir = analyzed.ir();
        if name == "finContinue" || name == "finBreak" {
            println!("{name}: ACTUAL FRAMES {:?}", ir.frames());
        }
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        if name == "finContinue" || name == "finBreak" {
            let mut region_budget = Budget::new(limits());
            let recovered = crate::region::recover(
                crate::region::RegionRecoveryInput {
                    canonical,
                    view: &view,
                    ssa,
                    operations: &ops,
                    pool: ir.constant_pool(),
                    chains: &crate::concat::Plan::empty(),
                    sites: &Sites::empty(),
                    code,
                    method_synchronized: Some(false),
                    return_is_boolean: false,
                    profile: &crate::pass::JAVA_8,
                    guarded_type_switch: None,
                },
                &mut region_budget,
            )
            .unwrap();
            println!("{name}: actual Region result {recovered:#?}");
        }

        let mut rows = code.exception_handlers.clone();
        if competing {
            let mut other = rows[0].clone();
            other.ordinal = rows.len() as u32;
            other.handler_bci += 1;
            rows.push(other);
        }
        let row = rows.first().unwrap();
        let mut proof_limits = limits();
        if stop == Some("budget") {
            proof_limits.analysis_steps = 0;
        }
        let token = CancellationToken::new();
        if stop == Some("cancel") {
            token.cancel();
        }
        let mut proof_budget = Budget::with_cancellation_token(proof_limits, token);
        let sites = crate::init::Sites::empty();
        let mut facts = Facts::new(
            canonical,
            &view,
            ssa,
            &ops,
            ir.constant_pool(),
            &rows,
            &sites,
            &mut proof_budget,
        );
        inspect(&mut facts);
        prove_finally_copy(&mut facts, row, false)
    }

    #[test]
    fn conditional_return_proves_three_copies_and_the_saved_field_value() {
        for class in [
            &include_bytes!(
                "../../../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
            )[..],
            &include_bytes!(
                "../../../../../tests/fixtures/recover-conditional-return-finally-copies/v8-javac8/LooplessFinally.class"
            )[..],
        ] {
            probe_descriptor(class, "loopless", b"([I)I", false, None, |facts| {
                let row = facts.handlers[0].clone();
                let proof = prove_conditional_return_finally(facts, &row)
                    .unwrap()
                    .expect("three copies are proved from actual SSA");
                assert_eq!(proof.protected, (0, 16));
                assert_eq!(proof.saved_return, (15, 25));
                assert_eq!(proof.normal_cleanup, (16, 24));
                assert_eq!(proof.handler_cleanup, (38, 46));
                assert_eq!(proof.primary, (37, 46, 47));
                assert_eq!(proof.owned.len(), 5);
                assert_eq!(proof.origins, facts.order);
                assert!(proof.join.is_none());
                assert_eq!(
                    proof.fallthrough,
                    Some(FinallyFallthrough {
                        cleanup: (26, 34),
                        transfer: 34,
                        continuation: Continuation::Tail { span: (48, 50) },
                        loop_header: None,
                    })
                );
                let mut self_protected = row.clone();
                self_protected.end_bci = 24;
                assert!(
                    prove_conditional_return_finally(facts, &self_protected)
                        .unwrap()
                        .is_none()
                );
            })
            .unwrap();
        }
    }

    /// Compiles one generated source with the toolchain `javac`, so a morph's bytes are the
    /// test's own provenance rather than a frozen sample.
    fn compiled_variant(label: &str, source: &str) -> Vec<u8> {
        let directory = std::env::temp_dir().join(format!(
            "jarde-conditional-finally-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock is after the epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).expect("the test build directory is created");
        let name = source
            .split_once("class ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .expect("the source states its class");
        std::fs::write(directory.join(format!("{name}.java")), source)
            .expect("the test source is written");
        let compiled = std::process::Command::new("javac")
            .args(["--release", "8", "-g:none", "-Xlint:-options"])
            .arg(directory.join(format!("{name}.java")))
            .current_dir(&directory)
            .output()
            .expect("javac runs");
        assert!(
            compiled.status.success(),
            "{label}: {}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let bytes = std::fs::read(directory.join(format!("{name}.class")))
            .expect("the compiled class is read");
        let _ = std::fs::remove_dir_all(&directory);
        bytes
    }

    /// The certificate follows the structure, not a sample: a renamed class and method, other
    /// constants and slots, a lead that moves the protected range, a reference return and a third
    /// condition all prove, and every landmark agrees with the facts of its own body. A binding
    /// store the table protects with a second row is outside this one-row certificate.
    #[test]
    fn conditional_return_certificate_follows_renamed_relocated_and_reshaped_bodies() {
        let variants: [(&str, &str, &str, &[u8]); 6] = [
            (
                "base",
                "calc",
                r#"public class Base {
    static int value;
    static int calc(int[] xs) {
        try {
            if (xs.length > 0 && xs[0] == 3) return value;
        } finally {
            System.out.println("cleanup");
        }
        return -1;
    }
}"#,
                b"([I)I",
            ),
            (
                "renamed",
                "pick",
                r#"public class RenamedGuard {
    static int state;
    static int pick(int[] items) {
        try {
            if (items.length > 0 && items[0] == 7) return state;
        } finally {
            System.out.println("released");
        }
        return -5;
    }
}"#,
                b"([I)I",
            ),
            (
                "slots",
                "calc",
                r#"public class Shifted {
    static int value;
    static int calc(int[] xs, int k) {
        try {
            if (xs.length > 0 && xs[0] == 3) return value;
        } finally {
            System.out.println("cleanup");
        }
        return -1;
    }
}"#,
                b"([II)I",
            ),
            (
                "lead",
                "calc",
                r#"public class Led {
    static int value;
    static int calc(int[] xs) {
        value = 3000;
        try {
            if (xs.length > 0 && xs[0] == 3) return value;
        } finally {
            System.out.println("cleanup");
        }
        return -1;
    }
}"#,
                b"([I)I",
            ),
            (
                "reference",
                "calc",
                r#"public class Referred {
    static String name;
    static String calc(int[] xs) {
        try {
            if (xs.length > 0 && xs[0] == 3) return name;
        } finally {
            System.out.println("cleanup");
        }
        return "none";
    }
}"#,
                b"([I)Ljava/lang/String;",
            ),
            (
                "three",
                "calc",
                r#"public class Thrice {
    static int value;
    static int calc(int[] xs) {
        try {
            if (xs.length > 1 && xs[0] == 3 && xs[1] == 4) return value;
        } finally {
            System.out.println("cleanup");
        }
        return -1;
    }
}"#,
                b"([I)I",
            ),
        ];
        for (label, name, source, descriptor) in variants {
            let class = compiled_variant(label, source);
            probe_descriptor(&class, name, descriptor, false, None, |facts| {
                let [row] = facts.handlers else {
                    panic!("{label}: one catch-all row");
                };
                let proof = prove_conditional_return_finally(facts, row)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{label}: the structure proves"));
                assert_eq!(proof.protected, (row.start_bci, row.end_bci), "{label}");
                assert_eq!(
                    proof.owned.len(),
                    facts.canonical.blocks().len(),
                    "{label}: every block is owned"
                );
                let (store, returns) = proof.saved_return;
                let arm = facts.block_of(returns).unwrap();
                assert_eq!(
                    facts.in_block(arm).last().map(SsaInstruction::bci),
                    Some(returns),
                    "{label}: the arm returns"
                );
                assert!(
                    matches!(facts.op(store), Some(Operation::Store { slot }) if *slot != 0),
                    "{label}: the return value is kept in a local of its own"
                );
                assert_eq!(facts.op(returns), Some(&Operation::Return), "{label}");
                assert_eq!(
                    facts.span_end(store),
                    proof.normal_cleanup.0,
                    "{label}: the copy follows the store"
                );
                assert_eq!(
                    facts.previous_bci(returns),
                    Some(proof.normal_cleanup.1),
                    "{label}: the copy precedes the load"
                );
                assert_eq!(row.end_bci, proof.normal_cleanup.0, "{label}");
                let fallthrough = proof.fallthrough.as_ref().expect("{label}: a fallthrough");
                assert_eq!(
                    facts.op(fallthrough.transfer),
                    Some(&Operation::Transfer),
                    "{label}"
                );
                let Continuation::Tail { span } = fallthrough.continuation else {
                    panic!("{label}: a fused tail");
                };
                // The `goto`'s target is the second original block of its fused node: physically
                // the next instruction is the handler the transfer jumps over.
                let node = facts
                    .canonical
                    .blocks()
                    .iter()
                    .find(|block| block.id() == facts.block_of(fallthrough.transfer).unwrap())
                    .unwrap();
                assert_eq!(
                    node.blocks()[1],
                    span.0,
                    "{label}: the tail follows the goto"
                );
                assert_eq!(
                    facts.end_of(facts.block_of(fallthrough.transfer).unwrap()),
                    span.1,
                    "{label}: the tail ends the block"
                );
                // The statement replaces the range, the copies and the continuation; a lead
                // before the row is the caller's and is no origin of the certificate.
                assert_eq!(
                    proof.origins,
                    facts.bcis((row.start_bci, span.1)),
                    "{label}"
                );
                let sequences = [
                    proof.normal_cleanup,
                    fallthrough.cleanup,
                    proof.handler_cleanup,
                ]
                .map(|span| cleanup_sequence(facts, &facts.bcis(span), false));
                assert!(
                    sequences[0].is_some()
                        && sequences[0] == sequences[1]
                        && sequences[0] == sequences[2],
                    "{label}: three isomorphic copies"
                );
                let primary = proof.primary;
                assert!(
                    caught_value_rethrown(facts, primary.0, primary.1, primary.2),
                    "{label}: the primary is rethrown"
                );
                assert!(proof.join.is_none(), "{label}");
            })
            .unwrap();
        }
        // The store that keeps the pending return sits in a wide slot, and the table protects that
        // store with a second row: not one catch-all row, so this certificate keeps its refusal.
        let wide = compiled_variant(
            "wide",
            r#"public class Wide {
    static int value;
    static int calc(int[] xs, int k, long w) {
        try {
            if (xs.length > 0 && xs[0] == 3) return value;
        } finally {
            System.out.println("cleanup");
        }
        return -1;
    }
}"#,
        );
        probe_descriptor(&wide, "calc", b"([IIJ)I", false, None, |facts| {
            assert_eq!(
                facts.handlers.len(),
                2,
                "the binding store is self-protected"
            );
            assert!(facts.handlers.iter().all(|row| {
                prove_conditional_return_finally(facts, row)
                    .unwrap()
                    .is_none()
            }));
        })
        .unwrap();
    }

    #[test]
    fn conditional_return_rejects_analyzed_copy_value_handler_and_edge_neighbors() {
        let original = include_bytes!(
            "../../../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
        );
        let prefix = [0x2a, 0xbe, 0x9e, 0x00, 0x18, 0x2a, 0x03, 0x2e];
        let starts: Vec<_> = original
            .windows(prefix.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == prefix).then_some(at))
            .collect();
        assert_eq!(starts.len(), 1, "one physical Code mutation site");
        let start = starts[0];
        let mut controls = Vec::new();
        // Append one real String constant to this frozen class's CP, then only change the second
        // cleanup's ldc. Both strings type-check; operation equality, not a decoding failure,
        // must keep different cleanup effects from sharing a finally.
        let mut copy = original.to_vec();
        assert_eq!(&copy[8..10], &[0, 33]);
        assert_eq!(&copy[305..315], &[0, 0x21, 0, 8, 0, 2, 0, 0, 0, 1]);
        copy[8..10].copy_from_slice(&[0, 35]);
        copy.splice(305..305, [1, 0, 1, b'g', 8, 0, 33]);
        copy[start + 7 + 30] = 34;
        controls.push(("different cleanup literal", copy));
        for (label, at, byte) in [
            ("saved value is not consumed", 24, 0x03),
            ("the primary exception is not rethrown", 46, 0x01),
            ("foreign protected edge into the return arm", 4, 0x0a),
        ] {
            let mut changed = original.to_vec();
            changed[start + at] = byte;
            controls.push((label, changed));
        }
        let mut self_protected = original.to_vec();
        let row = start + 50 + 2;
        assert_eq!(&self_protected[row..row + 8], &[0, 0, 0, 16, 0, 37, 0, 0]);
        self_protected[row + 3] = 24;
        controls.push(("cleanup is covered by its own handler", self_protected));
        for (label, class) in controls {
            probe_descriptor(&class, "loopless", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                let row = facts.handlers[0].clone();
                assert!(
                    prove_conditional_return_finally(facts, &row)
                        .unwrap()
                        .is_none(),
                    "{label}"
                );
            })
            .unwrap();
        }
    }

    #[test]
    fn local_increment_loop_finally_late_budget_and_charge_cancellation_publish_no_certificate() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if matches!(site, LedgerSite::Charge(_)) {
                    let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                    if self.cancel_at == Some(count) {
                        self.token.cancel();
                    }
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }
        let class = include_bytes!(
            "../../../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
        );
        probe_descriptor(class, "noCall", b"([I)I", false, None, |facts| {
            let current = facts.starts[&16].clone();
            *facts.budget = Budget::new(limits());
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                token: CancellationToken::new(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(
                prove_local_increment_loop_finally(facts, &current)
                    .unwrap()
                    .is_some()
            );
            let usage = facts.budget.usage().clone();
            let charges = observer.charges.load(Ordering::SeqCst);
            assert!(charges > 200);
            let mut late_limits = limits();
            late_limits.analysis_steps = usage.analysis_steps - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                prove_local_increment_loop_finally(facts, &current),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(61),
                    written: 0,
                    ..
                })
            ));
            assert_eq!(
                facts.budget.usage().analysis_steps,
                usage.analysis_steps - 1
            );
            let token = CancellationToken::new();
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(charges),
                token: token.clone(),
            });
            *facts.budget = Budget::with_cancellation_token(limits(), token);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert_eq!(
                prove_local_increment_loop_finally(facts, &current).unwrap_err(),
                StopReason::Cancelled { at: Some(61) }
            );
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn conditional_return_late_budget_and_charge_cancellation_publish_no_certificate() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if matches!(site, LedgerSite::Charge(_)) {
                    let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                    if self.cancel_at == Some(count) {
                        self.token.cancel();
                    }
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }
        let class = include_bytes!(
            "../../../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
        );
        probe_descriptor(class, "loopless", b"([I)I", false, None, |facts| {
            let row = facts.handlers[0].clone();
            *facts.budget = Budget::new(limits());
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                token: CancellationToken::new(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(
                prove_conditional_return_finally(facts, &row)
                    .unwrap()
                    .is_some()
            );
            let usage = facts.budget.usage().clone();
            let charges = observer.charges.load(Ordering::SeqCst);
            // Every instruction is paid for in each structural pass: the decode, the three
            // saved-value chains, the effects and the protection rows, and the last one is polled.
            let instructions = facts.order.len();
            assert!(
                charges >= 6 * instructions,
                "{charges} charges over {instructions}"
            );
            let last = *facts.order.last().unwrap();
            let mut late_limits = limits();
            late_limits.analysis_steps = usage.analysis_steps - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                prove_conditional_return_finally(facts, &row),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(at),
                    written: 0,
                    ..
                }) if at == last
            ));
            assert_eq!(
                facts.budget.usage().analysis_steps,
                usage.analysis_steps - 1
            );
            let token = CancellationToken::new();
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(charges),
                token: token.clone(),
            });
            *facts.budget = Budget::with_cancellation_token(limits(), token);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert_eq!(
                prove_conditional_return_finally(facts, &row).unwrap_err(),
                StopReason::Cancelled { at: Some(last) }
            );
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn local_increment_loop_finally_rejects_analyzed_copy_value_and_row_variants() {
        let original = include_bytes!(
            "../../../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
        );
        let code = [
            0x03, 0x3c, 0x2a, 0x4d, 0x2c, 0xbe, 0x3e, 0x03, 0x36, 0x04, 0x15, 0x04, 0x1d, 0xa2,
            0x00, 0x2f, 0x2c, 0x15, 0x04, 0x2e, 0x36, 0x05, 0x15, 0x05, 0x06, 0xa0, 0x00, 0x0f,
            0x1b, 0x10, 0x07, 0x60, 0x36, 0x06, 0x84, 0x01, 0x64, 0x15, 0x06, 0xac, 0x84, 0x01,
            0x64, 0xa7, 0x00, 0x0b, 0x3a, 0x07, 0x84, 0x01, 0x64, 0x19, 0x07, 0xbf, 0x84, 0x04,
            0x01, 0xa7, 0xff, 0xd1, 0x1b, 0xac,
        ];
        let starts: Vec<_> = original
            .windows(code.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == code).then_some(at))
            .collect();
        assert_eq!(starts.len(), 1);
        let start = starts[0];
        let mut controls = Vec::new();
        for (label, at, byte) in [
            ("different return cleanup amount", 36, 101),
            ("different exceptional cleanup amount", 50, 99),
            ("cleanup writes the induction slot", 35, 4),
            ("return reloads changed c instead of saved value", 38, 1),
            ("induction step differs", 56, 2),
            ("return expression is throwing division", 31, 0x6c),
        ] {
            let mut changed = original.to_vec();
            changed[start + at] = byte;
            controls.push((label, changed));
        }
        let mut extra = original.to_vec();
        extra[start + 34..start + 37].copy_from_slice(&[0x15, 6, 0x57]);
        controls.push(("extra saved-value consumer replaces cleanup", extra));
        let table = start + code.len() + 2;
        assert_eq!(
            &original[table..table + 16],
            &[0, 22, 0, 34, 0, 46, 0, 0, 0, 46, 0, 48, 0, 46, 0, 0]
        );
        for (label, at, byte) in [
            ("protected range covers normal cleanup", 3, 37),
            ("self row covers handler update", 11, 51),
        ] {
            let mut changed = original.to_vec();
            changed[table + at] = byte;
            controls.push((label, changed));
        }
        for (label, class) in controls {
            probe_descriptor(&class, "noCall", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                let current = facts.starts[&16].clone();
                assert!(
                    prove_local_increment_loop_finally(facts, &current)
                        .unwrap()
                        .is_none(),
                    "{label}"
                );
            })
            .unwrap();
        }
    }

    #[test]
    fn local_increment_loop_finally_proves_actual_carry_and_saved_return() {
        for class in [
            &include_bytes!(
                "../../../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
            )[..],
            &include_bytes!(
                "../../../../../tests/fixtures/recover-local-increment-loop-finally/v8-javac8/NoCallFinally.class"
            )[..],
        ] {
            probe_descriptor(class, "noCall", b"([I)I", false, None, |facts| {
                let current = facts.starts[&16].clone();
                let plan = prove_local_increment_loop_finally(facts, &current)
                    .unwrap()
                    .expect("actual loop/handler phis and all three cleanup copies close");
                assert_eq!(plan.lead(), (16, 22));
                assert_eq!(plan.body(), (22, 34));
                assert_eq!(
                    plan.owned()
                        .iter()
                        .map(CanonicalBlockId::bci)
                        .collect::<Vec<_>>(),
                    [16, 28, 40, 46]
                );
                assert_eq!(plan.join().unwrap().bci(), 10);
                assert_eq!(
                    plan.finally_fallthrough()
                        .unwrap()
                        .loop_header
                        .as_ref()
                        .unwrap()
                        .bci(),
                    10
                );
                assert_eq!(
                    plan.finally_fallthrough().unwrap().continuation,
                    Continuation::Tail { span: (54, 60) }
                );
                assert!(matches!(
                    plan.shape(),
                    Shape::Finally {
                        completion: FinallyCompletion::SavedReturn {
                            save: 32,
                            returns: 39
                        },
                        ..
                    }
                ));
            })
            .unwrap();
        }
    }

    #[test]
    fn loop_transfer_dead_handler_proves_actual_nonthrowing_ranges_and_distinct_targets() {
        for class in [
            &include_bytes!(
                "../../../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
            )[..],
            &include_bytes!(
                "../../../../../tests/fixtures/recover-loop-transfer-finally-handler/v8-javac8/LoopTransferFinally.class"
            )[..],
        ] {
            for name in ["finContinue", "finBreak"] {
                probe_descriptor(class, name, b"([I)I", false, None, |facts| {
                    let proof = loop_transfer::prove(facts)
                        .unwrap()
                        .expect("reachable throw sites do not deliver to the catch-all");
                    let node = facts.view.index_of(&proof.handler).unwrap();
                    assert!(facts.view.predecessors(node).is_empty());
                    assert!(facts.view.successors(node).is_empty());
                    assert_eq!(
                        proof.elided_bcis(),
                        facts
                            .in_block(&proof.handler)
                            .iter()
                            .map(|instruction| instruction.bci())
                            .collect::<Vec<_>>()
                    );
                    assert!(facts.canonical.throw_sites().iter().all(|site| {
                        facts.view.index_of(site.block()) == Some(node)
                            || site.handlers().is_empty()
                    }));
                })
                .unwrap();
            }
        }
    }

    #[test]
    fn loop_transfer_dead_handler_rejects_analyzed_copy_range_and_value_neighbors() {
        let original = include_bytes!(
            "../../../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
        );
        let code = [
            0x03, 0x3c, 0x2a, 0x4d, 0x2c, 0xbe, 0x3e, 0x03, 0x36, 0x04, 0x15, 0x04, 0x1d, 0xa2,
            0x00, 0x2e, 0x2c, 0x15, 0x04, 0x2e, 0x36, 0x05, 0x15, 0x05, 0x06, 0xa0, 0x00, 0x09,
            0x84, 0x01, 0x64, 0xa7, 0x00, 0x16, 0x1b, 0x15, 0x05, 0x60, 0x3c, 0x84, 0x01, 0x64,
            0xa7, 0x00, 0x0b, 0x3a, 0x06, 0x84, 0x01, 0x64, 0x19, 0x06, 0xbf, 0x84, 0x04, 0x01,
            0xa7, 0xff, 0xd2, 0x1b, 0xac,
        ];
        let starts: Vec<_> = original
            .windows(code.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == code).then_some(at))
            .collect();
        assert_eq!(starts.len(), 1);
        let start = starts[0];
        let mut controls = Vec::new();
        for (label, at, byte) in [
            ("transfer cleanup differs", 30, 99),
            ("fallthrough cleanup differs", 41, 99),
            ("exception cleanup differs", 49, 99),
            ("loop step is two", 55, 2),
            ("body subtracts", 37, 0x64),
            ("protected body can divide by zero", 37, 0x6c),
            ("condition is inverted", 25, 0x9f),
            ("body adds induction value", 36, 4),
            ("exception cleanup is negative", 49, 0x9c),
        ] {
            let mut changed = original.to_vec();
            changed[start + at] = byte;
            controls.push((label, changed));
        }
        let mut transfer = original.to_vec();
        transfer[start + 32..start + 34].copy_from_slice(&[0, 3]);
        controls.push(("transfer enters body arm", transfer));
        let mut normal_handler = original.to_vec();
        normal_handler[start + 28..start + 31].copy_from_slice(&[0x01, 0x00, 0x00]);
        normal_handler[start + 32..start + 34].copy_from_slice(&[0, 14]);
        controls.push(("normal transfer supplies null to handler", normal_handler));
        let mut binding = original.to_vec();
        binding[start + 46] = 0;
        binding[start + 51] = 0;
        controls.push(("handler overwrites array argument", binding));
        let table = start + code.len() + 2;
        assert_eq!(
            &original[table..table + 24],
            &[
                0, 22, 0, 28, 0, 45, 0, 0, 0, 34, 0, 39, 0, 45, 0, 0, 0, 45, 0, 47, 0, 45, 0, 0
            ]
        );
        for (label, at, byte) in [
            ("array read enters protection", 1, 19),
            ("transfer cleanup enters protection", 3, 31),
            ("handler increment enters self protection", 19, 50),
        ] {
            let mut changed = original.to_vec();
            changed[table + at] = byte;
            controls.push((label, changed));
        }
        assert_eq!(controls.len(), 15);
        for (label, class) in controls {
            probe_descriptor(&class, "finContinue", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete(), "{label}");
                let dead = loop_transfer::prove(facts).unwrap();
                let rejects = matches!(
                    label,
                    "protected body can divide by zero"
                        | "array read enters protection"
                        | "normal transfer supplies null to handler"
                );
                assert_eq!(dead.is_none(), rejects, "{label}");
            })
            .unwrap();
        }
    }

    #[test]
    fn loop_transfer_dead_handler_late_budget_cancel_and_real_deadline_publish_no_certificate() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            expire_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if matches!(site, LedgerSite::Charge(_)) {
                    let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                    if self.cancel_at == Some(count) {
                        self.token.cancel();
                    }
                    if self.expire_at == Some(count) {
                        // Let the real operation clock expire after the final admitted charge.
                        std::thread::sleep(std::time::Duration::from_millis(1_050));
                    }
                }
            }
            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }
        let class = include_bytes!(
            "../../../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
        );
        probe_descriptor(class, "finContinue", b"([I)I", false, None, |facts| {
            *facts.budget = Budget::new(limits());
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                expire_at: None,
                token: CancellationToken::new(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(loop_transfer::prove(facts).unwrap().is_some());
            let usage = facts.budget.usage().clone();
            let charges = observer.charges.load(Ordering::SeqCst);
            let start = facts.order[0];
            let end = *facts.order.last().unwrap();
            assert!(charges > 1);
            let mut late_limits = limits();
            late_limits.analysis_steps = usage.analysis_steps - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                loop_transfer::prove(facts),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    at: Some(stopped),
                    written: 0,
                    ..
                }) if stopped == end
            ));
            assert_eq!(
                facts.budget.usage().analysis_steps,
                usage.analysis_steps - 1
            );
            let token = CancellationToken::new();
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(charges),
                expire_at: None,
                token: token.clone(),
            });
            *facts.budget = Budget::with_cancellation_token(limits(), token);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert_eq!(
                loop_transfer::prove(facts).unwrap_err(),
                StopReason::Cancelled { at: Some(end) }
            );
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            let mut deadline_limits = limits();
            deadline_limits.elapsed_millis = 0;
            *facts.budget = Budget::new(deadline_limits);
            assert!(matches!(
                loop_transfer::prove(facts),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                    at: Some(stopped),
                    ..
                }) if stopped == start
            ));
            assert_eq!(facts.budget.usage().analysis_steps, 0);
            let observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                expire_at: Some(charges),
                token: CancellationToken::new(),
            });
            let mut deadline_limits = limits();
            deadline_limits.elapsed_millis = 1_000;
            *facts.budget = Budget::new(deadline_limits);
            let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(matches!(
                loop_transfer::prove(facts),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                    at: Some(stopped),
                    ..
                }) if stopped == end
            ));
            assert_eq!(observer.charges.load(Ordering::SeqCst), charges);
            assert_eq!(facts.budget.usage().analysis_steps, usage.analysis_steps);
            assert!(facts.budget.usage().elapsed_millis >= 1_000);
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn loop_transfer_baseline_probes_actual_handler_values_effects_and_loop_scope() {
        for (leg, class) in [
            (
                "javac23",
                &include_bytes!(
                    "../../../../../tests/fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
                )[..],
            ),
            (
                "javac8",
                &include_bytes!(
                    "../../../../../tests/fixtures/recover-loop-transfer-finally-handler/v8-javac8/LoopTransferFinally.class"
                )[..],
            ),
        ] {
            for name in ["finContinue", "finBreak"] {
                println!("BEGIN ACTUAL {leg}/{name}");
                let old = probe_descriptor(class, name, b"([I)I", false, None, |facts| {
                    assert!(facts.canonical.completeness().is_complete());
                    assert_eq!(facts.order.len(), 35);
                    assert_eq!(facts.handlers.len(), 3);
                    println!("{leg}/{name}: actual rows {:?}", facts.handlers);
                    println!("{leg}/{name}: actual canonical edges {:?}", facts.canonical.edges());
                    println!("{leg}/{name}: actual throw_sites {:?}", facts.canonical.throw_sites());
                    for block in facts.canonical.blocks() {
                        let id = block.id();
                        let node = facts.view.index_of(id).unwrap();
                        println!("{leg}/{name}: canonical node={node} block={id:?} end={} normal_predecessors={:?} normal_successors={:?}", block.end_bci(), facts.view.predecessors(node), facts.view.successors(node));
                        if let Some(natural) = facts.view.loop_entered_at(node) {
                            println!("{leg}/{name}: actual natural_loop={natural:?}");
                        }
                        println!("{leg}/{name}: actual entry {:?}", facts.ssa.block(id).unwrap().entry());
                        for instruction in facts.in_block(id) {
                            println!("{leg}/{name}: SSA bci={} op={:?} reads={:?} writes={:?}", instruction.bci(), facts.op(instruction.bci()), instruction.reads(), instruction.writes());
                        }
                    }
                    println!("{leg}/{name}: actual phis {:?}", facts.ssa.phis());
                    for (value, definition) in facts.ssa.values_with_ids() {
                        println!("{leg}/{name}: value {value:?} def={:?} type={:?} uses={:?} replaced_by={:?}", definition.def(), definition.ty(), definition.uses(), definition.replaced_by());
                    }
                    for effect in facts.ssa.effects().instructions() {
                        println!("{leg}/{name}: effect bci={} handlers={:?} may_throw={}", effect.bci(), effect.handlers(), effect.may_throw());
                    }
                }).unwrap();
                assert!(
                    old.is_none(),
                    "the old straight-copy proof does not own this handler"
                );
                println!("END ACTUAL {leg}/{name}");
            }
        }
    }

    #[test]
    fn call_return_baseline_probes_actual_call_cleanup_and_loop_scope() {
        for class in [
            &include_bytes!(
                "../../../../../tests/fixtures/recover-call-return-loop-finally/v8/CallReturnFinally.class"
            )[..],
            &include_bytes!(
                "../../../../../tests/fixtures/recover-call-return-loop-finally/v8-javac8/CallReturnFinally.class"
            )[..],
        ] {
            let old = probe_descriptor(class, "finReturn", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert_eq!(facts.order.len(), 60);
                assert_eq!(facts.canonical.blocks().len(), 7);
                assert_eq!(facts.canonical.edges().len(), 8);
                assert_eq!(facts.handlers.len(), 2);
                assert_eq!(
                    (
                        facts.handlers[0].start_bci,
                        facts.handlers[0].end_bci,
                        facts.handlers[0].handler_bci
                    ),
                    (17, 30, 88)
                );
                let cleanup = facts.bcis((90, 116));
                assert_eq!(cleanup.len(), 10);
                assert!(cleanup_sequence(facts, &cleanup, false).is_none());
                let call = facts
                    .ssa
                    .effects()
                    .instructions()
                    .iter()
                    .find(|effect| effect.bci() == 25)
                    .unwrap();
                assert!(call.may_throw());
                assert_eq!(call.handlers(), &[0]);
                for effect in facts.ssa.effects().instructions().iter().filter(|effect| {
                    (30..56).contains(&effect.bci())
                        || (59..85).contains(&effect.bci())
                        || (90..116).contains(&effect.bci())
                }) {
                    assert!(effect.handlers().is_empty());
                }
            })
            .unwrap();
            assert!(
                old.is_none(),
                "the straight-copy proof does not certify this loop/call cleanup"
            );
        }
    }

    #[test]
    fn no_call_baseline_probes_real_increment_cleanup_and_loop_boundaries() {
        for (leg, class) in [
            (
                "javac23",
                &include_bytes!(
                    "../../../../../tests/fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"
                )[..],
            ),
            (
                "javac8",
                &include_bytes!(
                    "../../../../../tests/fixtures/recover-local-increment-loop-finally/v8-javac8/NoCallFinally.class"
                )[..],
            ),
        ] {
            let old = probe_descriptor(class, "noCall", b"([I)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert_eq!(facts.handlers.len(), 2);
                println!("{leg}: actual rows {:?}", facts.handlers);
                for row in facts.handlers {
                    let handler = facts.row_handler(row).unwrap();
                    println!("{leg}: candidate row={} handler={handler:?} shape={}", row.ordinal, finally_copy_shape(facts, row).is_some());
                    assert!(finally_copy_shape(facts, row).is_none(), "pure Increment is not in the current candidate grammar");
                }
                assert!(matches!(facts.op(48), Some(Operation::Increment { .. })));
                assert!(cleanup_sequence(facts, &[48], false).is_none());
                let row = facts.handlers[0].clone();
                assert!(prove_conditional_return_finally(facts, &row).unwrap().is_none());
                for block in facts.canonical.blocks() {
                    let id = block.id();
                    let node = facts.view.index_of(id).unwrap();
                    println!("{leg}: canonical node={node} block={id:?} end={} normal_predecessors={:?} normal_successors={:?}", block.end_bci(), facts.view.predecessors(node), facts.view.successors(node));
                    if let Some(natural) = facts.view.loop_entered_at(node) {
                        println!("{leg}: actual natural_loop={natural:?}");
                    }
                    println!("{leg}: actual entry {:?}", facts.ssa.block(id).unwrap().entry());
                    for instruction in facts.in_block(id) {
                        println!("{leg}: SSA bci={} op={:?} reads={:?} writes={:?}", instruction.bci(), facts.op(instruction.bci()), instruction.reads(), instruction.writes());
                    }
                }
                println!("{leg}: actual canonical edges {:?}", facts.canonical.edges());
                println!("{leg}: actual phis {:?}", facts.ssa.phis());
                for (value, definition) in facts.ssa.values_with_ids() {
                    println!("{leg}: value {value:?} def={:?} type={:?} uses={:?} replaced_by={:?}", definition.def(), definition.ty(), definition.uses(), definition.replaced_by());
                }
                for effect in facts.ssa.effects().instructions() {
                    println!("{leg}: effect bci={} handlers={:?} may_throw={}", effect.bci(), effect.handlers(), effect.may_throw());
                }
            }).unwrap();
            assert!(
                old.is_none(),
                "old straight-copy certificate is not loop recovery"
            );
        }
    }

    #[test]
    fn conditional_return_baseline_keeps_the_old_first_refusal_and_real_block_graph() {
        for (leg, class) in [
            (
                "javac23",
                &include_bytes!(
                    "../../../../../tests/fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
                )[..],
            ),
            (
                "javac8",
                &include_bytes!(
                    "../../../../../tests/fixtures/recover-conditional-return-finally-copies/v8-javac8/LooplessFinally.class"
                )[..],
            ),
        ] {
            let proof = probe_descriptor(class, "loopless", b"([I)I", false, None, |facts| {
                let row = facts.handlers.first().unwrap();
                assert_eq!((row.start_bci, row.end_bci, row.handler_bci), (0, 16, 37));
                assert!(row.catch_type_index.is_none());
                let handler = facts.row_handler(row).unwrap();
                let before = facts.bcis((row.start_bci, handler.bci()));
                let exceptional: Vec<u32> = facts.in_block(&handler).iter().map(SsaInstruction::bci).collect();
                let (&normal_return, normal_middle) = before.split_last().unwrap();
                let (&return_load, before_load) = normal_middle.split_last().unwrap();
                let (_, handler_tail) = exceptional.split_first().unwrap();
                let (_, handler_middle) = handler_tail.split_last().unwrap();
                let (_, handler_cleanup) = handler_middle.split_last().unwrap();
                let cleanup = &before_load[before_load.len() - handler_cleanup.len()..];
                assert_eq!((normal_return, return_load), (34, 31));
                assert_eq!(cleanup, [25, 26, 29]);
                assert!(cleanup.iter().chain(handler_cleanup).all(|bci| !(row.start_bci..row.end_bci).contains(bci)));
                assert_ne!(row.end_bci, cleanup[0]);
                println!("{leg}: actual straight-copy first mismatch row.end={} normal_cleanup={cleanup:?}; normal_return={normal_return},return_load={return_load},exceptional={exceptional:?}", row.end_bci);
                for block in facts.canonical.blocks() {
                    let bcis: Vec<_> = facts.in_block(block.id()).iter().map(SsaInstruction::bci).collect();
                    println!("{leg}: canonical {:?} end={} bcis={bcis:?} successors={:?}", block.id(), block.end_bci(), facts.view.successor_ids(block.id()));
                }
                for bci in [12, 15, 24, 25, 37, 46, 47] {
                    let step = facts.step(bci).unwrap();
                    println!("{leg}: actual SSA {bci} reads={:?} writes={:?}", step.instruction.reads(), step.instruction.writes());
                }
            }).unwrap();
            assert!(
                proof.is_none(),
                "the original straight-copy proof must keep refusing this different completion"
            );
        }
    }

    fn shared_probe(
        class: &[u8],
        edit_rows: impl FnOnce(&mut Vec<ExceptionHandlerFact>),
        stop: Option<&str>,
    ) -> Result<Option<Plan>, StopReason> {
        shared_probe_method(class, b"handled", b"(Z)Ljava/lang/String;", edit_rows, stop)
    }

    fn shared_probe_method(
        class: &[u8],
        name: &[u8],
        descriptor: &[u8],
        edit_rows: impl FnOnce(&mut Vec<ExceptionHandlerFact>),
        stop: Option<&str>,
    ) -> Result<Option<Plan>, StopReason> {
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("frozen class opens");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed =
            analyze_method_ir(&[snapshot], &request, &mut budget).expect("frozen method analyzes");
        let ir = analyzed.ir();
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let mut chains = crate::concat::plan_four_conditional_strings(
            ssa,
            canonical,
            &ops,
            &crate::build::FieldCopies::default(),
            &mut budget,
        )
        .expect("concat plan");
        if stop == Some("no-chain") {
            chains = crate::concat::Plan::empty();
        }
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let mut rows = code.exception_handlers.clone();
        edit_rows(&mut rows);
        let mut proof_limits = limits();
        if stop == Some("budget") {
            proof_limits.analysis_steps = 0;
        }
        let token = CancellationToken::new();
        if stop == Some("cancel") {
            token.cancel();
        }
        let mut proof_budget = Budget::with_cancellation_token(proof_limits, token);
        shared_finally_candidate(
            canonical,
            &view,
            ssa,
            &ops,
            ir.constant_pool(),
            &chains,
            &rows,
            &crate::pass::JAVA_8,
            canonical.blocks()[0].id(),
            &mut proof_budget,
        )
    }

    /// The fixed CF-16 Tf1 transcription: the two-row nullable local whose cleanup reads the
    /// slot the lead initialised and the body assigned.
    const LOCAL_NULL_TF1: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf1.class"
    );
    const LOCAL_NULL_TF1_DESCRIPTOR: &[u8] = b"(LContext;Ljava/lang/Object;)Ljava/lang/String;";

    #[test]
    fn local_null_certificate_claims_the_fixed_two_row_lowering() {
        let plan = shared_probe_method(
            LOCAL_NULL_TF1,
            b"test",
            LOCAL_NULL_TF1_DESCRIPTOR,
            |_| {},
            None,
        )
        .unwrap()
        .expect("local-null conditional finally certificate");
        let Shape::LocalNullConditionalFinally {
            row_ordinal,
            slot,
            normal_cleanup,
            handler_cleanup,
            saved_return,
        } = plan.shape()
        else {
            panic!("local-null conditional finally shape");
        };
        assert_eq!(*row_ordinal, 0);
        assert_eq!(*slot, 3);
        assert_eq!(*normal_cleanup, (41, 49));
        assert_eq!(*handler_cleanup, (54, 62));
        assert_eq!(*saved_return, (39, 51));
        assert_eq!(plan.lead(), (0, 2));
        assert_eq!(plan.body(), (2, 41));
        assert!(matches!(
            shared_probe_method(
                LOCAL_NULL_TF1,
                b"test",
                LOCAL_NULL_TF1_DESCRIPTOR,
                |_| {},
                Some("budget"),
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe_method(
                LOCAL_NULL_TF1,
                b"test",
                LOCAL_NULL_TF1_DESCRIPTOR,
                |_| {},
                Some("cancel"),
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    /// The fixed CF-16 Tf3 transcription: the segmented two-row null-lead whose gap is the
    /// early return's own unguarded copy.
    const SEGMENTED_NULL_LEAD_TF3: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf3.class"
    );
    const SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR: &[u8] = b"()[B";

    /// The verifier-valid neighbors the task froze: two break one link of the fixed grammar
    /// from source, the rest are same-length bytecode patches (`negatives/patch-tf3.py`) that
    /// rewrite one copy, one completion, one condition, or one exception-table row.
    const SEGMENTED_NULL_LEAD_TF3_NEIGHBORS: [(&str, &[u8]); 9] = [
        (
            "Tf3GapExtra",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3GapExtra/Tf3GapExtra.class"
            ),
        ),
        (
            "Tf3LeadField",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3LeadField/Tf3LeadField.class"
            ),
        ),
        (
            "Tf3TargetMismatch",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3TargetMismatch/Tf3TargetMismatch.class"
            ),
        ),
        (
            "Tf3ArgOtherSlot",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3ArgOtherSlot/Tf3ArgOtherSlot.class"
            ),
        ),
        (
            "Tf3ReturnIdentity",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3ReturnIdentity/Tf3ReturnIdentity.class"
            ),
        ),
        (
            "Tf3SelfRowWidened",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3SelfRowWidened/Tf3SelfRowWidened.class"
            ),
        ),
        (
            "Tf3CondNonNullRewrite",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3CondNonNullRewrite/Tf3CondNonNullRewrite.class"
            ),
        ),
        (
            "Tf3CondIfneRewrite",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3CondIfneRewrite/Tf3CondIfneRewrite.class"
            ),
        ),
        (
            "Tf3RethrowIdentity",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf3RethrowIdentity/Tf3RethrowIdentity.class"
            ),
        ),
    ];

    #[test]
    fn segmented_null_lead_certificate_claims_the_fixed_two_row_lowering() {
        let plan = shared_probe_method(
            SEGMENTED_NULL_LEAD_TF3,
            b"test",
            SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR,
            |_| {},
            None,
        )
        .unwrap()
        .expect("segmented null-lead finally certificate");
        let Shape::SegmentedNullLeadFinally {
            rows,
            slot,
            value_slot,
            segments,
            early_cleanup,
            early_return,
            normal_cleanup,
            returns,
            ..
        } = plan.shape()
        else {
            panic!("segmented null-lead finally shape");
        };
        assert_eq!(*rows, [0, 1]);
        assert_eq!(*slot, 1);
        assert_eq!(*value_slot, 2);
        assert_eq!(*segments, [(2, 18), (24, 47)]);
        assert_eq!(*early_cleanup, (18, 23));
        assert_eq!(*early_return, 23);
        assert_eq!(*normal_cleanup, (47, 51));
        assert_eq!(*returns, [(17, 23), (46, 52)]);
        assert_eq!(plan.lead(), (0, 2));
        assert_eq!(plan.body(), (2, 47));
        assert_eq!(plan.owned().len(), 6);
        assert_eq!(plan.facts().len(), 36);
        assert!(matches!(
            shared_probe_method(
                SEGMENTED_NULL_LEAD_TF3,
                b"test",
                SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR,
                |_| {},
                Some("budget"),
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe_method(
                SEGMENTED_NULL_LEAD_TF3,
                b"test",
                SEGMENTED_NULL_LEAD_TF3_DESCRIPTOR,
                |_| {},
                Some("cancel"),
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn segmented_null_lead_certificate_refuses_every_frozen_neighbor() {
        for (name, class) in SEGMENTED_NULL_LEAD_TF3_NEIGHBORS {
            let plan = shared_probe_method(class, b"test", b"()[B", |_| {}, None).unwrap();
            assert!(plan.is_none(), "{name} was claimed");
        }
    }

    #[test]
    fn segmented_null_lead_certificate_does_not_claim_the_family_neighbors() {
        // The family's own slices keep their own certificates: the flag conditional, the
        // local-null conditional and the null-lead straight finally each only ever answer for
        // their own grammar — a segmented gap, an unguarded copy or two saved returns is not
        // any of them.
        // The family's own entry is the walk's examination: the flag, local-null and straight
        // certificates answer through `examine`, and none of them is the segmented shape.
        let family: [(&str, &[u8], &[u8], &str); 3] = [
            (
                "Tf4",
                include_bytes!(
                    "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf4.class"
                ) as &[u8],
                &b"()Ljava/lang/String;"[..],
                "flag",
            ),
            (
                "Tf1",
                include_bytes!(
                    "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf1.class"
                ) as &[u8],
                &b"(LContext;Ljava/lang/Object;)Ljava/lang/String;"[..],
                "local-null",
            ),
            (
                "Tf2",
                include_bytes!(
                    "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf2.class"
                ) as &[u8],
                NULL_LEAD_TF2_DESCRIPTOR,
                "straight",
            ),
        ];
        for (name, class, descriptor, _) in family {
            let Verdict::Claimed(plan) =
                examine_probe_labelled(name, class, b"test", descriptor, None).unwrap()
            else {
                panic!("{name} lost its own certificate");
            };
            assert!(
                !matches!(plan.shape(), Shape::SegmentedNullLeadFinally { .. }),
                "{name} was claimed by the segmented certificate"
            );
        }
    }

    #[test]
    fn local_null_certificate_does_not_claim_the_flag_or_field_shapes() {
        // The flag conditional's fixed transcription keeps its own certificate; the field
        // conditional keeps Test14's. Each shape only ever answers for its own grammar.
        let flag = shared_probe_method(
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf4.class"
            ),
            b"test",
            b"()Ljava/lang/String;",
            |_| {},
            None,
        )
        .unwrap()
        .expect("flag conditional certificate");
        assert!(matches!(flag.shape(), Shape::FlagConditionalFinally { .. }));
        let field = shared_probe_method(CONDITIONAL_TEST14, b"test", b"()V", |_| {}, None)
            .unwrap()
            .expect("conditional finally certificate");
        assert!(matches!(field.shape(), Shape::ConditionalFinally { .. }));
    }

    /// The fixed CF-16 Tf2 transcription: the two-row straight finally whose lead initialises
    /// the cleanup local with `null`, the body assigns from a call, and whose one saved return
    /// is a construction inside the protected range.
    const NULL_LEAD_TF2: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf2.class"
    );
    const NULL_LEAD_TF2_DESCRIPTOR: &[u8] = b"([B)LTf2$Result;";

    /// The verifier-valid neighbors the task froze: the first five break one link of the fixed
    /// grammar from source, the last four are same-length bytecode patches
    /// (`negatives/patch-tf2.py`) that rewrite one copy, one completion, or one row.
    const NULL_LEAD_TF2_NEIGHBORS: [(&str, &[u8]); 9] = [
        (
            "Tf2LeadField",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2LeadField/Tf2LeadField.class"
            ),
        ),
        (
            "Tf2LeadExtra",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2LeadExtra/Tf2LeadExtra.class"
            ),
        ),
        (
            "Tf2SlotMismatch",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2SlotMismatch/Tf2SlotMismatch.class"
            ),
        ),
        (
            "Tf2ArgOtherSlot",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2ArgOtherSlot/Tf2ArgOtherSlot.class"
            ),
        ),
        (
            "Tf2CleanupExtra",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2CleanupExtra/Tf2CleanupExtra.class"
            ),
        ),
        (
            "Tf2TargetMismatch",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2TargetMismatch/Tf2TargetMismatch.class"
            ),
        ),
        (
            "Tf2ReturnIdentity",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2ReturnIdentity/Tf2ReturnIdentity.class"
            ),
        ),
        (
            "Tf2RethrowIdentity",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2RethrowIdentity/Tf2RethrowIdentity.class"
            ),
        ),
        (
            "Tf2SelfRowWidened",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/negatives/src/Tf2SelfRowWidened/Tf2SelfRowWidened.class"
            ),
        ),
    ];

    /// Drives the whole guarded dispatch — the dedicated certificates first, the finally-copy
    /// claim gate behind them — exactly as the region walk reaches it, which is the order the
    /// families' mutual exclusion lives in.
    fn examine_probe_labelled(
        label: &str,
        class: &[u8],
        name: &[u8],
        descriptor: &[u8],
        stop: Option<&str>,
    ) -> Result<Verdict, StopReason> {
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("frozen class opens");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed =
            analyze_method_ir(&[snapshot], &request, &mut budget).expect("frozen method analyzes");
        let ir = analyzed.ir();
        let Some(canonical) = ir.canonical() else {
            panic!(
                "{label}: no canonical IR (quality {:?})",
                analyzed.report().quality
            );
        };
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let rows = code.exception_handlers.clone();
        let mut proof_limits = limits();
        if stop == Some("budget") {
            proof_limits.analysis_steps = 0;
        }
        let token = CancellationToken::new();
        if stop == Some("cancel") {
            token.cancel();
        }
        let mut proof_budget = Budget::with_cancellation_token(proof_limits, token);
        let sites = crate::init::Sites::empty();
        let current = canonical.blocks()[0].id().clone();
        examine(
            canonical,
            &view,
            ssa,
            &ops,
            ir.constant_pool(),
            &rows,
            &sites,
            &crate::pass::JAVA_8,
            &current,
            &mut proof_budget,
        )
    }

    #[test]
    fn null_lead_straight_certificate_claims_the_fixed_two_row_lowering() {
        let Verdict::Claimed(plan) = examine_probe_labelled(
            "Tf2",
            NULL_LEAD_TF2,
            b"test",
            NULL_LEAD_TF2_DESCRIPTOR,
            None,
        )
        .unwrap() else {
            panic!("the null-lead straight finally certificate claims the fixed class");
        };
        assert_eq!(plan.lead(), (0, 2));
        assert_eq!(plan.body(), (2, 25));
        let Shape::Finally {
            cleanup: normal_cleanup,
            completion,
            row_ordinal,
            structured,
        } = plan.shape()
        else {
            panic!("the straight finally shape: {:?}", plan.shape());
        };
        assert_eq!(*row_ordinal, 0);
        assert_eq!(*normal_cleanup, (25, 30));
        assert!(matches!(
            completion,
            FinallyCompletion::SavedReturn {
                save: 24,
                returns: 31,
            }
        ));
        assert!(*structured);
        // The plan's evidence spans the statement's protected span: the body, both cleanup
        // copies, and the saved/rethrown completions. The lead's own two instructions anchor the
        // artifact's source map directly, the way every lead presentation does.
        for bci in [2, 7, 24, 25, 26, 27, 32, 34, 35, 36, 39, 41] {
            assert!(
                plan.facts().contains(&bci),
                "BCI {bci} carries no origin: {:?}",
                plan.facts()
            );
        }
        assert!(matches!(
            examine_probe_labelled(
                "Tf2",
                NULL_LEAD_TF2,
                b"test",
                NULL_LEAD_TF2_DESCRIPTOR,
                Some("budget"),
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled(
                "Tf2",
                NULL_LEAD_TF2,
                b"test",
                NULL_LEAD_TF2_DESCRIPTOR,
                Some("cancel"),
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    fn nested_fin_code_start(class: &[u8]) -> usize {
        const PREFIX: [u8; 8] = [0x10, 0x0a, 0x1a, 0x6c, 0x3c, 0xb2, 0x00, 0x2f];
        let matches: Vec<_> = class
            .windows(PREFIX.len())
            .enumerate()
            .filter_map(|(at, bytes)| (bytes == PREFIX).then_some(at))
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "sealed EX.nestedFin bytecode must be unique"
        );
        matches[0]
    }

    fn nested_fin_row_field(code: usize, ordinal: u16, field_offset: usize) -> usize {
        // Code: bytecode[0..72], exception_table_length at +72, rows at +74.
        // Row fields are start 0, end 2, handler 4, catch_type 6.
        code + 74 + usize::from(ordinal) * 8 + field_offset
    }

    fn nested_fin_no_nested_certificate(label: &str, class: &[u8]) {
        let _copy_proof = probe_descriptor(class, "nestedFin", b"(I)I", false, None, |facts| {
            assert!(facts.canonical.completeness().is_complete(), "{label}");
            assert_eq!(
                facts.ssa.blocks().len(),
                facts.canonical.blocks().len(),
                "{label}"
            );
        })
        .unwrap_or_else(|stop| panic!("{label}: complete valid method stopped: {stop:?}"));
        let verdict = examine_probe_labelled(label, class, b"nestedFin", b"(I)I", None)
            .unwrap_or_else(|stop| panic!("{label}: complete valid neighbor stopped: {stop:?}"));
        assert!(
            !matches!(verdict, Verdict::Claimed(plan) if plan.nested_finally().is_some()),
            "{label}: altered lowering received the nested-finally certificate"
        );
    }

    fn append_extra_cleanup_handler_edge(class: &[u8]) -> Vec<u8> {
        // Add a fifth, catch-all row for the normal inner cleanup [13, 21), targeting the
        // already-valid inner exceptional-copy handler at 24. This is a verifier-valid additional
        // exceptional edge (not merely an altered row ordinal): the handler's existing stack-map
        // frame already accepts one Throwable. The nested proof must reject this unowned route.
        let mut changed = class.to_vec();
        let code = nested_fin_code_start(&changed);
        assert_eq!(
            u16::from_be_bytes([changed[code + 72], changed[code + 73]]),
            4
        );
        let rows_end = code + 74 + 4 * 8;
        changed.splice(
            rows_end..rows_end,
            [
                0, 13, // start_bci = 13
                0, 21, // end_bci = 21
                0, 24, // handler_bci = 24
                0, 0, // catch-all
            ],
        );
        changed[code + 72..code + 74].copy_from_slice(&5_u16.to_be_bytes());
        // Code attribute_length is the four-byte field twelve bytes before bytecode start:
        // attribute_name_index(2), attribute_length(4), max_stack/max_locals(4), code_length(4).
        let code_attribute_length = code - 12;
        let old_length =
            u32::from_be_bytes(changed[code_attribute_length..code - 8].try_into().unwrap());
        changed[code_attribute_length..code - 8]
            .copy_from_slice(&old_length.checked_add(8).unwrap().to_be_bytes());
        changed
    }

    #[test]
    fn nested_finally_rejects_complete_verifier_valid_classfile_neighbors() {
        const EX: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        let code = nested_fin_code_start(EX);
        let mut controls: Vec<(&str, Vec<u8>)> = Vec::new();

        // All four `out` copies matter independently. Replace each String argument with the
        // existing same-typed "in" constant, including the previously easy-to-miss BCI 49 copy.
        for (label, ldc_bci) in [
            ("normal inner out-copy argument differs", 16),
            ("inner handler out-copy argument differs", 28),
            ("outer handler out-copy argument differs", 49),
            ("nested outer-handler out-copy argument differs", 62),
        ] {
            let mut changed = EX.to_vec();
            assert_eq!(changed[code + ldc_bci], 0x12, "{label}: expected ldc");
            assert_eq!(
                changed[code + ldc_bci + 1],
                0x3e,
                "{label}: expected CP #62 ('out')"
            );
            changed[code + ldc_bci + 1] = 0x3c; // CP #60 is the same-typed String "in".
            controls.push((label, changed));
        }

        // Change one call receiver from System.out to the valid same-typed System.err field. Reuse
        // the existing `append_system_err` helper from `finally_copy_tests`; it already appends the
        // correct sealed-EX CP entries (#98..#100, Fieldref #100).
        let (mut receiver, err_field) = append_system_err(EX);
        let moved_code = nested_fin_code_start(&receiver);
        assert_eq!(receiver[moved_code + 13], 0xb2);
        receiver[moved_code + 14..moved_code + 16].copy_from_slice(&err_field.to_be_bytes());
        controls.push(("normal inner out-copy receiver differs", receiver));

        // Widen each cleanup-adjacent catch-all to a valid instruction boundary so it covers a full
        // normal `out` call. These are changed handler-coverage sets, even where canonical edges to
        // the existing handler remain coalesced at the block level.
        for (label, ordinal, old_end, new_end) in [
            (
                "inner row covers the normal out-copy",
                0_u16,
                13_u16,
                21_u16,
            ),
            ("outer-cleanup row covers the normal out-copy", 2, 46, 54),
        ] {
            let mut changed = EX.to_vec();
            let end = nested_fin_row_field(code, ordinal, 2);
            assert_eq!(
                u16::from_be_bytes([changed[end], changed[end + 1]]),
                old_end
            );
            changed[end..end + 2].copy_from_slice(&new_end.to_be_bytes());
            controls.push((label, changed));
        }

        // The outer row no longer covers the saved-result store at BCI 4, or no longer catches every
        // Throwable. Both remain valid table entries with valid instruction boundaries/CP references.
        let mut missing_store_coverage = EX.to_vec();
        let end = nested_fin_row_field(code, 1, 2);
        assert_eq!(
            u16::from_be_bytes([missing_store_coverage[end], missing_store_coverage[end + 1]]),
            5
        );
        missing_store_coverage[end..end + 2].copy_from_slice(&4_u16.to_be_bytes());
        controls.push((
            "outer row misses the saved-result store",
            missing_store_coverage,
        ));

        let mut named_outer_row = EX.to_vec();
        let catch_type = nested_fin_row_field(code, 1, 6);
        assert_eq!(
            u16::from_be_bytes([named_outer_row[catch_type], named_outer_row[catch_type + 1]]),
            0
        );
        named_outer_row[catch_type..catch_type + 2].copy_from_slice(&38_u16.to_be_bytes()); // RuntimeException.
        controls.push(("outer row is not catch-all", named_outer_row));

        // Same verifier type, wrong producer: return the argument instead of the quotient saved by
        // the protected body. Both are Int, so this is a value-identity proof negative, not a bad type.
        let mut wrong_saved_value = EX.to_vec();
        assert_eq!(wrong_saved_value[code + 35], 0x1b); // iload_1, quotient saved at BCI 4.
        wrong_saved_value[code + 35] = 0x1a; // iload_0, method argument.
        controls.push((
            "saved return reload reads another Int producer",
            wrong_saved_value,
        ));

        // The three handler reloads become null before athrow. `athrow null` is verifier-valid but
        // raises a new NullPointerException instead of preserving the caught throwable identity.
        for (label, bci, expected) in [
            ("inner handler rethrows another value", 33, 0x2c),
            ("outer handler rethrows another value", 70, 0x2d),
        ] {
            let mut changed = EX.to_vec();
            assert_eq!(
                changed[code + bci],
                expected,
                "{label}: expected local reload"
            );
            changed[code + bci] = 0x01; // aconst_null
            controls.push((label, changed));
        }
        let mut wrong_nested_rethrow = EX.to_vec();
        assert_eq!(&wrong_nested_rethrow[code + 67..code + 69], &[0x19, 0x04]); // aload 4
        wrong_nested_rethrow[code + 67..code + 69].copy_from_slice(&[0x01, 0x00]); // aconst_null; nop
        controls.push((
            "nested outer handler rethrows another value",
            wrong_nested_rethrow,
        ));

        // Remove one exceptional `out` invocation but retain the empty stack expected at BCI 54.
        let mut missing_static_copy = EX.to_vec();
        assert_eq!(
            &missing_static_copy[code + 51..code + 54],
            &[0xb6, 0x00, 0x37]
        );
        missing_static_copy[code + 51..code + 54].copy_from_slice(&[0x57, 0x57, 0x00]);
        controls.push((
            "outer cleanup omits one out invocation",
            missing_static_copy,
        ));

        // Keep the bytecode and stack maps unchanged: this adds one independent exception-table
        // route from the normal cleanup to the inner catch-copy handler, with Code attribute_length adjusted.
        controls.push((
            "extra cleanup exception edge reaches the inner handler",
            append_extra_cleanup_handler_edge(EX),
        ));

        assert_eq!(controls.len(), 15);
        for (label, changed) in controls {
            nested_fin_no_nested_certificate(label, &changed);
        }
    }

    #[test]
    fn nested_saved_return_finally_stops_after_most_paid_proof_charges() {
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            delay_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if !matches!(site, LedgerSite::Charge(_)) {
                    return;
                }
                let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(count) {
                    self.token.cancel();
                }
                if self.delay_at == Some(count) {
                    std::thread::sleep(Duration::from_millis(150));
                }
            }

            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }

        const EX: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        probe_descriptor(EX, "nestedFin", b"(I)I", false, None, |facts| {
            let entry = facts.canonical.blocks()[0].id().clone();

            *facts.budget = Budget::new(limits());
            let baseline_observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                delay_at: None,
                token: CancellationToken::new(),
            });
            let ledger =
                OperationLedger::new(facts.budget).with_observer(baseline_observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            let Verdict::Claimed(plan) = resources(facts, &crate::pass::JAVA_8, &entry).unwrap()
            else {
                panic!("the complete nested saved-return proof claims its entry");
            };
            assert!(plan.nested_finally().is_some());
            let paid = facts.budget.usage().analysis_steps;
            let charges = baseline_observer.charges.load(Ordering::SeqCst);
            assert!(paid > 10 && charges > 11);
            assert_eq!(paid, u64::try_from(charges).unwrap());

            let mut late_limits = limits();
            late_limits.analysis_steps = paid - 1;
            *facts.budget = Budget::new(late_limits);
            assert!(matches!(
                resources(facts, &crate::pass::JAVA_8, &entry),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                    written: 0,
                    ..
                })
            ));
            assert_eq!(facts.budget.usage().analysis_steps, paid - 1);

            let cancel_at = charges - 1;
            assert!(cancel_at > 10);
            let token = CancellationToken::new();
            *facts.budget = Budget::with_cancellation_token(limits(), token.clone());
            let cancel_observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: Some(cancel_at),
                delay_at: None,
                token: token.clone(),
            });
            let ledger = OperationLedger::new(facts.budget).with_observer(cancel_observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(matches!(
                resources(facts, &crate::pass::JAVA_8, &entry),
                Err(StopReason::Cancelled { at: Some(_) })
            ));
            assert_eq!(cancel_observer.charges.load(Ordering::SeqCst), cancel_at);
            assert_eq!(facts.budget.usage().analysis_steps, cancel_at as u64);

            let mut deadline_limits = limits();
            deadline_limits.elapsed_millis = 100;
            let deadline_token = CancellationToken::new();
            *facts.budget =
                Budget::with_cancellation_token(deadline_limits, deadline_token.clone());
            let deadline_observer = Arc::new(Observer {
                charges: AtomicUsize::new(0),
                cancel_at: None,
                delay_at: Some(cancel_at),
                token: deadline_token,
            });
            let ledger =
                OperationLedger::new(facts.budget).with_observer(deadline_observer.clone());
            facts.budget.with_ledger(ledger, UsageOwner::Methods);
            assert!(matches!(
                resources(facts, &crate::pass::JAVA_8, &entry),
                Err(StopReason::Budget {
                    dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                    at: Some(_),
                    ..
                })
            ));
            assert_eq!(deadline_observer.charges.load(Ordering::SeqCst), cancel_at);
            assert_eq!(facts.budget.usage().analysis_steps, cancel_at as u64);
            assert!(facts.budget.usage().elapsed_millis >= 100);

            // The helper runs its ordinary first-row probe after this inspection closure.
            // Restore an open local budget so the deliberate stops above do not change that helper.
            *facts.budget = Budget::new(limits());
        })
        .unwrap();
    }

    #[test]
    fn nested_finally_saved_return_claims_the_complete_four_row_lowering() {
        const EX: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-05/exception-shape-family-patrol/fixture/EX.class"
        );
        let Verdict::Claimed(plan) =
            examine_probe_labelled("EX", EX, b"nestedFin", b"(I)I", None).unwrap()
        else {
            panic!("the complete nested saved-return finally is claimed");
        };
        let Shape::Finally {
            cleanup: normal_cleanup,
            completion,
            row_ordinal,
            structured,
        } = plan.shape()
        else {
            panic!(
                "the public finally shape stays reusable: {:?}",
                plan.shape()
            );
        };
        assert_eq!(*normal_cleanup, (5, 21));
        assert_eq!(*row_ordinal, 1);
        assert!(!structured);
        assert!(matches!(
            completion,
            FinallyCompletion::SavedReturn {
                save: 4,
                returns: 36,
            }
        ));
        let nested = plan
            .nested_finally()
            .expect("the fused entry block carries one bounded inner finally");
        assert_eq!(nested.inner_body(), (5, 13));
        assert_eq!(nested.normal_cleanup(), (13, 21));
        assert_eq!(plan.body(), (0, 5));
        assert_eq!(
            plan.facts(),
            &[
                0, 2, 3, 4, 5, 8, 10, 13, 16, 18, 21, 24, 25, 28, 30, 33, 34, 35, 36, 37, 38, 41,
                43, 46, 49, 51, 54, 57, 59, 62, 64, 67, 69, 70, 71,
            ]
        );
        assert_eq!(
            plan.owned()
                .iter()
                .map(CanonicalBlockId::bci)
                .collect::<Vec<_>>(),
            [0, 24, 35, 37, 57, 70]
        );
        assert!(matches!(
            examine_probe_labelled("EX", EX, b"nestedFin", b"(I)I", Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled("EX", EX, b"nestedFin", b"(I)I", Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));

        // Same-length classfile mutation: only the outer-handler normal out-copy's string
        // operand changes from the `out` constant to `in`; the physical method remains valid.
        let mut wrong_outer_copy = EX.to_vec();
        assert_eq!(&wrong_outer_copy[1388..1391], &[0x12, 0x3e, 0xb6]);
        wrong_outer_copy[1389] = 0x3c;
        assert!(!matches!(
            examine_probe_labelled("EX-wrong-outer-copy", &wrong_outer_copy, b"nestedFin", b"(I)I", None)
                .unwrap(),
            Verdict::Claimed(plan) if plan.nested_finally().is_some()
        ));
    }

    #[test]
    fn null_lead_straight_certificate_refuses_the_verifier_valid_neighbors() {
        for (name, class) in NULL_LEAD_TF2_NEIGHBORS {
            let mut descriptor = b"([B)L".to_vec();
            descriptor.extend_from_slice(name.as_bytes());
            descriptor.extend_from_slice(b"$Result;");
            let verdict = examine_probe_labelled(name, class, b"test", &descriptor, None)
                .unwrap_or_else(|stop| panic!("{name} stopped: {stop:?}"));
            match verdict {
                // No guarded shape answers here at all — the broken link is one the shape
                // readers decline before any rule claims the block.
                Verdict::NotGuarded => {}
                // The finally-copy claim gate reached its own refusal: it answers outside any
                // registered rule's claim, anchored at the class's own handler entry.
                Verdict::Refused { pass, .. } => {
                    assert_eq!(pass, None, "{name} refused by another rule");
                }
                Verdict::Claimed(_) => panic!("{name} claimed a finally"),
            }
        }
    }

    #[test]
    fn null_lead_straight_extension_leaves_the_family_certificates_their_own_shapes() {
        let flag = examine_probe_labelled(
            "Tf4",
            include_bytes!(
                "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/testfinally-patrol/fixture/Tf4.class"
            ),
            b"test",
            b"()Ljava/lang/String;",
            None,
        )
        .unwrap();
        let Verdict::Claimed(plan) = flag else {
            panic!("the flag conditional certificate claims Tf4");
        };
        assert!(matches!(plan.shape(), Shape::FlagConditionalFinally { .. }));
        let local_null = examine_probe_labelled(
            "Tf1",
            LOCAL_NULL_TF1,
            b"test",
            LOCAL_NULL_TF1_DESCRIPTOR,
            None,
        )
        .unwrap();
        let Verdict::Claimed(plan) = local_null else {
            panic!("the local-null conditional certificate claims Tf1");
        };
        assert!(matches!(
            plan.shape(),
            Shape::LocalNullConditionalFinally { .. }
        ));
    }

    const CALL: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyCall.class"
    );
    const EMPTY_CATCH_TEST16: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/Test16.class"
    );
    const EMPTY_CATCH_TEST16_NEIGHBORS: [&[u8]; 5] = [
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/different-target.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/cleanup-covered.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/rows-swapped.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/throwable-rewritten.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test16-empty-catch/classes/near/external-cleanup-entry.class"
        ),
    ];

    const NESTED_CLEANUP_TEST4: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test4-nested-cleanup/classes/jadx/tests/integration/trycatch/TestTryCatchFinally4$TestCls.class"
    );

    #[test]
    fn pinned_test4_nested_cleanup_has_one_four_row_certificate() {
        let probe = |class, stop| shared_probe_method(class, b"test", b"()V", |_| {}, stop);
        let plan = probe(NESTED_CLEANUP_TEST4, None)
            .unwrap()
            .expect("four-row nested cleanup certificate");
        let Shape::NestedCleanupFinally {
            rows,
            catch_type,
            normal_handler,
            catch_parameter,
            cleanup,
        } = plan.shape()
        else {
            panic!("wrong finally certificate")
        };
        assert_eq!(*rows, [0, 1, 2, 3]);
        assert_eq!(*catch_type, 35);
        assert_eq!((normal_handler.bci(), *catch_parameter), (34, 3));
        assert_eq!(*cleanup, (22, 31));
        assert_eq!(plan.body(), (17, 22));
        assert_eq!(plan.lead(), (0, 17));
        // The join's own `return` is the continuation's statement: the certificate's anchors are
        // the thirty instructions of its five owned blocks.
        assert_eq!(plan.facts().len(), 30);
        assert_eq!(
            plan.owned()
                .iter()
                .map(CanonicalBlockId::bci)
                .collect::<Vec<_>>(),
            [0, 34, 38, 52, 54]
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(57));
        assert!(matches!(
            probe(NESTED_CLEANUP_TEST4, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(NESTED_CLEANUP_TEST4, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    /// Change the one physical site `old` names in the fixed class.
    fn test4_mutated(old: &[u8], new: &[u8]) -> Vec<u8> {
        let mut changed = NESTED_CLEANUP_TEST4.to_vec();
        let offsets = changed
            .windows(old.len())
            .enumerate()
            .filter_map(|(at, window)| (window == old).then_some(at))
            .collect::<Vec<_>>();
        assert_eq!(offsets.len(), 1, "mutation has one physical site");
        changed[offsets[0]..offsets[0] + old.len()].copy_from_slice(new);
        changed
    }

    /// Each difference the certificate reads structurally, and each one it must refuse: a
    /// `close` the source's receiver class only inherits (whose declaration's `throws` it cannot
    /// read), a checked class no call of the cleanup declares, a second typed row naming another
    /// class, a body row that covers only part of the normal copy, and a handler copy whose
    /// first read names the other resource (the WrongReceiver control's difference, which only
    /// the receivers' SSA values tell). (A rethrow of another handler's binding reads an
    /// unassigned local, so the frame analysis refuses the class before any certificate is
    /// asked; the rethrow link itself is `caught_value_rethrown`'s, pinned by the
    /// nested-return finally's own neighbors.)
    #[test]
    fn test4_unreached_catch_and_broken_links_cannot_merge_cleanup() {
        let cases: &[(&[u8], &[u8])] = &[
            (b"\0\x05close", b"\0\x05flush"),
            (b"\0\x13java/io/IOException", b"\0\x13java/sql/SQLWarning"),
            (b"\0\x28\0\x31\0\x34\0\x23", b"\0\x28\0\x31\0\x34\0\x31"),
            (b"\0\x16\0\x1f\0\x22\0\x23", b"\0\x1a\0\x1f\0\x22\0\x23"),
            (b"\x3a\x04\x2c", b"\x3a\x04\x2b"),
        ];
        for (old, new) in cases {
            let proved =
                shared_probe_method(&test4_mutated(old, new), b"test", b"()V", |_| {}, None)
                    .unwrap_or_else(|stop| panic!("{old:?} -> {new:?} stopped: {stop:?}"));
            assert!(
                !matches!(
                    proved,
                    Some(Plan {
                        shape: Shape::NestedCleanupFinally { .. },
                        ..
                    })
                ),
                "{old:?} -> {new:?}"
            );
        }
    }

    /// The same statement under another spelling: the discarded call's member is the copies' own
    /// business, and a clause both typed rows widen to `Throwable` is one every body may catch.
    #[test]
    fn test4_other_discard_and_throwable_catch_are_the_same_statement() {
        let cases: &[(&[u8], &[u8], u16)] = &[
            (b"\0\x06delete", b"\0\x06exists", 35),
            (
                b"\0\x13java/io/IOException",
                b"\0\x13java/lang/Throwable",
                35,
            ),
        ];
        for (old, new, catch_type) in cases {
            let plan = shared_probe_method(&test4_mutated(old, new), b"test", b"()V", |_| {}, None)
                .unwrap()
                .unwrap_or_else(|| panic!("{old:?} -> {new:?} is the same statement"));
            let Shape::NestedCleanupFinally {
                catch_type: stated,
                cleanup,
                ..
            } = plan.shape()
            else {
                panic!("{old:?} -> {new:?}: wrong certificate")
            };
            assert_eq!((*stated, *cleanup), (*catch_type, (22, 31)));
        }
    }

    /// The transcribed rows themselves: the two `close()V` declarations of the release-8
    /// `java.io` family the evidence exercises, each stating `IOException`, and nothing else.
    #[test]
    fn close_contracts_state_the_two_transcribed_declarations() {
        let expected: &[(&[u8], &str, &str, &[u8])] = &[
            (
                b"java/io/OutputStream",
                "close",
                "()V",
                b"java/io/IOException",
            ),
            (
                b"java/io/FileOutputStream",
                "close",
                "()V",
                b"java/io/IOException",
            ),
        ];
        assert_eq!(CLOSE_CONTRACTS, expected);
    }

    #[test]
    fn empty_catch_test16_two_real_rows_three_call_copies() {
        let probe = |class, stop| shared_probe_method(class, b"test", b"()V", |_| {}, stop);
        let plan = probe(EMPTY_CATCH_TEST16, None)
            .unwrap()
            .expect("two-row certificate");
        let Shape::EmptyCatchCallFinally {
            rows,
            cleanup_target,
            catch_handler,
            catch_type,
            catch_parameter,
            cleanup,
            transfers,
        } = plan.shape()
        else {
            panic!("wrong certificate")
        };
        assert_eq!(*rows, [0, 1]);
        assert_eq!(
            (catch_handler.bci(), *catch_type, *catch_parameter),
            (9, 15, 1)
        );
        assert_eq!(*cleanup, [(3, 6), (10, 13), (17, 20)]);
        assert_eq!(*transfers, [6, 13]);
        assert_eq!(cleanup_target.kind(), InvokeKind::Static);
        assert_eq!(
            cleanup_target.owner(),
            "jadx/tests/integration/trycatch/TestTryCatchFinally16$TestCls$TCls"
        );
        assert_eq!(
            (cleanup_target.name(), cleanup_target.descriptor()),
            ("doFinally", "()V")
        );
        assert_eq!(plan.body(), (0, 3));
        assert_eq!(plan.facts(), &[0, 3, 6, 9, 10, 13, 16, 17, 20, 21, 22]);
        assert_eq!(
            plan.owned()
                .iter()
                .map(CanonicalBlockId::bci)
                .collect::<Vec<_>>(),
            [0, 9, 16]
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(22));
        for neighbor in EMPTY_CATCH_TEST16_NEIGHBORS {
            assert!(probe(neighbor, None).unwrap().is_none());
        }
        assert!(matches!(
            probe(EMPTY_CATCH_TEST16, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(EMPTY_CATCH_TEST16, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }
    #[test]
    fn two_catch_test17_four_real_rows_four_call_copies() {
        const CLASS: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test17-two-catches/classes/Test17.class"
        );
        let probe = |stop| shared_probe_method(CLASS, b"test", b"()I", |_| {}, stop);
        let plan = probe(None).unwrap().expect("four-row certificate");
        let Shape::TwoCatchReturnFinally {
            rows,
            catches,
            cleanup,
            saved_return,
        } = plan.shape()
        else {
            panic!("wrong certificate")
        };
        assert_eq!(*rows, [0, 1, 2, 3]);
        assert_eq!(
            catches
                .iter()
                .map(|(block, _, _)| block.bci())
                .collect::<Vec<_>>(),
            [9, 16]
        );
        assert_eq!(*cleanup, [(3, 6), (10, 13), (19, 22), (25, 28)]);
        assert_eq!(*saved_return, (18, 23));
        assert_eq!(
            plan.facts(),
            &[
                0, 3, 6, 9, 10, 13, 16, 17, 18, 19, 22, 23, 24, 25, 28, 29, 30, 31
            ]
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(30));
        assert!(matches!(
            probe(Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }
    const CONCAT_SAVED: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-27/cf16-finally/original/FinallyOnce.class"
    );
    const CONDITIONAL_TEST14: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/TestTryCatchFinally14$TestCls.class"
    );
    const CONDITIONAL_TEST14_NEGATIVES: [&[u8]; 6] = [
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-field.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-call.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-predicate.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-self-protected.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-external-entry.class"
        ),
        include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test14-conditional-cleanup/negatives/Test14-throwable.class"
        ),
    ];
    const CONDITIONAL_TEST14_SLOT0: &[u8] =
        include_bytes!("../../../../../tests/fixtures/p3-conditional-finally/Test14-slot0.class");
    const CONDITIONAL_TEST14_SECOND_FIELD: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-conditional-finally/Test14-second-field.class"
    );
    const CONDITIONAL_TEST14_HANDLER_CALL: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-conditional-finally/Test14-handler-call.class"
    );
    const FIELD: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinally.class"
    );
    const JOIN: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoin.class"
    );
    const NESTED_TEST_CLS: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-nested-finally/TestTryCatchFinally12$TestCls.class"
    );
    const SEGMENTED_TEST_CLS: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/TestTryCatchFinally13$TestCls.probe.class"
    );
    const SEGMENTED_NEGATIVE_TARGET: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/cleanup-target.class"
    );
    const SEGMENTED_NEGATIVE_BRANCH: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/branch-bypass.class"
    );
    const SEGMENTED_NEGATIVE_RANGE: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/range-expanded.class"
    );
    const SEGMENTED_NEGATIVE_THROW: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/negatives/rethrow-changed.class"
    );
    const SEGMENTED_EXTERNAL_ENTRY: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test13-multisegment/acceptance/external-entry.class"
    );

    #[test]
    fn segmented_test13_certificate_and_verifier_valid_neighbors() {
        let probe = |class, edit_rows: fn(&mut Vec<ExceptionHandlerFact>), stop| {
            shared_probe_method(class, b"test", b"(I)V", edit_rows, stop)
        };
        let plan = probe(SEGMENTED_TEST_CLS, |_| {}, None)
            .unwrap()
            .expect("the five-row certificate is complete");
        let Shape::SegmentedFinally {
            rows,
            segments,
            catch_body,
            cleanup,
            early_return,
            transfers,
            ..
        } = plan.shape()
        else {
            panic!("segmented finally shape");
        };
        assert_eq!(*rows, [0, 1, 2, 3, 4]);
        assert_eq!(*segments, [(0, 10), (15, 37)]);
        assert_eq!(*catch_body, (44, 49));
        assert_eq!(*cleanup, [(10, 14), (37, 41), (49, 53), (57, 61)]);
        assert_eq!(*early_return, 14);
        assert_eq!(*transfers, [41, 53]);
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(63));
        assert!(!plan.owned().iter().any(|block| block.bci() == 63));
        for class in [
            SEGMENTED_NEGATIVE_TARGET,
            SEGMENTED_NEGATIVE_BRANCH,
            SEGMENTED_NEGATIVE_RANGE,
            SEGMENTED_NEGATIVE_THROW,
            SEGMENTED_EXTERNAL_ENTRY,
        ] {
            assert!(probe(class, |_| {}, None).unwrap().is_none());
        }
        for edit in [
            (|rows: &mut Vec<ExceptionHandlerFact>| {
                rows.pop();
            }) as fn(&mut Vec<ExceptionHandlerFact>),
            |rows| rows.swap(0, 1),
            |rows| rows[3].end_bci = 38,
        ] {
            assert!(probe(SEGMENTED_TEST_CLS, edit, None).unwrap().is_none());
        }
        assert!(matches!(
            probe(SEGMENTED_TEST_CLS, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(SEGMENTED_TEST_CLS, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn nested_test1_and_test2_have_exclusive_joined_certificates() {
        for (method, protected_end, normal, handler, join) in [
            (b"test1".as_slice(), 29, (29, 39), 42, 55),
            (b"test2".as_slice(), 19, (19, 29), 32, 45),
        ] {
            let plan = shared_probe_method(NESTED_TEST_CLS, method, b"(I)V", |_| {}, None)
                .unwrap()
                .expect("the two-copy joined finally is proved");
            let Shape::Finally {
                cleanup: normal_cleanup,
                completion,
                row_ordinal,
                structured,
            } = plan.shape()
            else {
                panic!("outer finally shape");
            };
            assert_eq!(plan.body(), (0, protected_end));
            assert_eq!(*normal_cleanup, normal);
            assert_eq!(*row_ordinal, 1);
            assert!(*structured);
            assert!(matches!(
                completion,
                FinallyCompletion::Joined { named_row: 0, continuation, .. } if *continuation == join
            ));
            assert_eq!(
                plan.join().map(CanonicalBlockId::bci),
                (method == b"test1").then_some(join)
            );
            assert!(!plan.owned().iter().any(|block| block.bci() == join));
            assert!(plan.facts().contains(&handler));
        }
    }

    #[test]
    fn nested_test3_append_copies_have_one_shared_join_certificate() {
        let plan = shared_probe_method(
            NESTED_TEST_CLS,
            b"test3",
            b"(I)V",
            |rows| {
                assert_eq!(
                    rows.iter()
                        .map(|row| (
                            row.ordinal,
                            row.start_bci,
                            row.end_bci,
                            row.handler_bci,
                            row.catch_type_index
                        ))
                        .collect::<Vec<_>>(),
                    [
                        (0, 0, 5, 18, Some(13)),
                        (1, 0, 5, 42, None),
                        (2, 18, 29, 42, None)
                    ]
                );
            },
            None,
        )
        .unwrap()
        .expect("all three append copies are proved");
        let Shape::SharedFinally {
            named_rows,
            any_rows,
            normal_cleanup,
            catch_cleanup,
            completion,
            ..
        } = plan.shape()
        else {
            panic!("shared finally shape");
        };
        assert_eq!(named_rows.as_slice(), &[0]);
        assert_eq!(*any_rows, [1, 2]);
        assert_eq!((*normal_cleanup, *catch_cleanup), ((5, 15), (29, 39)));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::Joined {
                transfers: [15, 39]
            }
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(55));
        assert!(!plan.owned().iter().any(|block| block.bci() == 55));
        assert_eq!(
            plan.facts(),
            &(vec![
                0, 1, 2, 5, 6, 9, 11, 14, 15, 18, 19, 20, 23, 25, 28, 29, 30, 33, 35, 38, 39, 42,
                43, 44, 47, 49, 52, 53, 54,
            ])
        );
        assert!(
            shared_probe_method(NESTED_TEST_CLS, b"test3", b"(I)V", |_| {}, Some("budget"))
                .is_err()
        );
        assert!(
            shared_probe_method(NESTED_TEST_CLS, b"test3", b"(I)V", |_| {}, Some("cancel"))
                .is_err()
        );
    }
    const JOIN_VALUE_MISMATCH: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinValueMismatch.class"
    );
    const JOIN_ROW: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinRow.class"
    );
    const JOIN_EDGE: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/p3-shared-catchall-finally/v8/SharedFinallyJoinEdge.class"
    );

    #[test]
    fn shared_join_certificate_owns_copies_and_preserves_continuation() {
        let plan = shared_probe_method(JOIN, b"test", b"(Ljava/lang/Object;)Z", |_| {}, None)
            .unwrap()
            .expect("shared join certificate");
        let Shape::SharedFinally {
            named_rows,
            any_rows,
            catch_body,
            normal_cleanup,
            catch_cleanup,
            completion,
            ..
        } = plan.shape()
        else {
            panic!("shared finally shape");
        };
        assert_eq!(named_rows.as_slice(), &[0]);
        assert_eq!(*any_rows, [1, 2]);
        assert_eq!(plan.lead(), (0, 5));
        assert_eq!(plan.body(), (5, 10));
        assert_eq!(*catch_body, (18, 23));
        assert_eq!((*normal_cleanup, *catch_cleanup), ((10, 15), (23, 28)));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::Joined {
                transfers: [15, 28]
            }
        );
        assert_eq!(plan.join().map(CanonicalBlockId::bci), Some(39));
        assert!(!plan.owned().iter().any(|block| block.bci() == 39));
        assert_eq!(
            plan.facts(),
            &(vec![
                0, 1, 2, 5, 6, 9, 10, 11, 12, 15, 18, 19, 20, 23, 24, 25, 28, 31, 32, 33, 34, 37,
                38
            ])
        );
    }

    #[test]
    fn shared_join_refuses_changed_rows_or_field_value_and_propagates_stops() {
        let probe = |class, edit_rows: fn(&mut Vec<ExceptionHandlerFact>), stop| {
            shared_probe_method(class, b"test", b"(Ljava/lang/Object;)Z", edit_rows, stop)
        };
        assert!(probe(JOIN_VALUE_MISMATCH, |_| {}, None).unwrap().is_none());
        assert!(probe(JOIN_ROW, |_| {}, None).unwrap().is_none());
        assert!(probe(JOIN_EDGE, |_| {}, None).unwrap().is_none());
        assert!(
            probe(JOIN, |rows| rows[1].end_bci = 9, None)
                .unwrap()
                .is_none()
        );
        assert!(probe(JOIN, |rows| rows.swap(0, 1), None).unwrap().is_none());
        assert!(
            probe(JOIN, |rows| rows[2].handler_bci = 18, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            probe(JOIN, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(JOIN, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn shared_call_certificate_owns_three_rows_and_two_returns() {
        let plan = shared_probe(CALL, |_| {}, None)
            .unwrap()
            .expect("one complete certificate");
        let Shape::SharedFinally {
            named_rows,
            any_rows,
            catch_body,
            completion,
            normal_cleanup,
            catch_cleanup,
            ..
        } = plan.shape()
        else {
            panic!("the shared call shape is distinct from the single-return proof");
        };
        assert_eq!(named_rows.as_slice(), &[0]);
        assert_eq!(*any_rows, [1, 2]);
        assert_eq!(plan.body(), (4, 21));
        assert_eq!(*catch_body, (26, 30));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::SavedReturns([(20, 25), (29, 34)])
        );
        assert_eq!((*normal_cleanup, *catch_cleanup), ((21, 24), (30, 33)));
        assert!(plan.owned().iter().any(|block| block.bci() == 35));
        assert!(plan.facts().contains(&36) && plan.facts().contains(&40));
    }

    #[test]
    fn concat_saved_return_uses_the_same_complete_chain_certificate() {
        let plan = shared_probe(CONCAT_SAVED, |_| {}, None)
            .unwrap()
            .expect("the protected concat is one saved-return value");
        let Shape::SharedFinally {
            named_rows,
            any_rows,
            catch_body,
            completion,
            normal_cleanup,
            catch_cleanup,
            ..
        } = plan.shape()
        else {
            panic!("the three-row saved-return shape");
        };
        assert_eq!(named_rows.as_slice(), &[0]);
        assert_eq!(*any_rows, [1, 2]);
        assert_eq!(*catch_body, (31, 55));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::SavedReturns([(20, 30), (54, 64)])
        );
        assert_eq!((*normal_cleanup, *catch_cleanup), ((21, 29), (55, 63)));
        assert!(
            [32, 35, 36, 39, 41, 44, 45, 48, 51]
                .iter()
                .all(|bci| plan.facts().contains(bci))
        );
        assert!(
            shared_probe(CONCAT_SAVED, |_| {}, Some("no-chain"))
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(CONCAT_SAVED, |rows| rows[2].end_bci = 51, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            shared_probe(CONCAT_SAVED, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe(CONCAT_SAVED, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn conditional_test14_two_copies_and_verifier_valid_neighbors() {
        let probe = |class, stop| shared_probe_method(class, b"test", b"()V", |_| {}, stop);
        let plan = probe(CONDITIONAL_TEST14, None)
            .unwrap()
            .expect("conditional finally certificate");
        let Shape::ConditionalFinally {
            row_ordinal,
            normal_cleanup,
            handler_cleanup,
            normal_return,
        } = plan.shape()
        else {
            panic!("conditional finally shape");
        };
        assert_eq!(*row_ordinal, 0);
        assert_eq!(*normal_cleanup, (14, 31));
        assert_eq!(*handler_cleanup, (31, 48));
        assert_eq!(*normal_return, 48);
        assert_eq!(plan.body(), (0, 14));
        assert_eq!(
            plan.facts(),
            &[
                0, 1, 4, 7, 8, 11, 14, 15, 18, 21, 22, 25, 28, 31, 32, 33, 36, 39, 40, 43, 46, 47,
                48
            ]
        );
        for class in CONDITIONAL_TEST14_NEGATIVES {
            assert!(probe(class, None).unwrap().is_none());
        }
        assert!(probe(CONDITIONAL_TEST14_SLOT0, None).unwrap().is_none());
        assert!(
            probe(CONDITIONAL_TEST14_SECOND_FIELD, None)
                .unwrap()
                .is_none()
        );
        assert!(
            probe(CONDITIONAL_TEST14_HANDLER_CALL, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            probe(CONDITIONAL_TEST14, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(CONDITIONAL_TEST14, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn shared_call_certificate_refuses_row_changes_and_propagates_stops() {
        assert!(
            shared_probe(CALL, |rows| rows.swap(0, 1), None)
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(CALL, |rows| rows[1].end_bci = 24, None)
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(CALL, |rows| rows[2].handler_bci = 26, None)
                .unwrap()
                .is_none()
        );
        assert!(
            shared_probe(
                CALL,
                |rows| {
                    let mut extra = rows[2].clone();
                    extra.ordinal = 3;
                    rows.push(extra);
                },
                None
            )
            .unwrap()
            .is_none()
        );
        assert!(matches!(
            shared_probe(CALL, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe(CALL, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn shared_field_certificate_owns_full_spans_and_propagates_stops() {
        let plan = shared_probe(FIELD, |_| {}, None)
            .unwrap()
            .expect("field certificate");
        let Shape::SharedFinally {
            named_rows,
            any_rows,
            catch_body,
            completion,
            normal_cleanup,
            catch_cleanup,
            ..
        } = plan.shape()
        else {
            panic!("shared finally shape");
        };
        assert_eq!(named_rows.as_slice(), &[0]);
        assert_eq!(*any_rows, [1, 2]);
        assert_eq!(plan.body(), (4, 21));
        assert_eq!(*catch_body, (31, 35));
        assert_eq!(
            *completion,
            SharedFinallyCompletion::SavedReturns([(20, 30), (34, 44)])
        );
        assert_eq!((*normal_cleanup, *catch_cleanup), ((21, 29), (35, 43)));
        assert!(plan.owned().iter().any(|block| block.bci() == 45));
        assert!(plan.facts().contains(&46) && plan.facts().contains(&55));
        assert!(
            shared_probe(FIELD, |rows| rows[1].end_bci = 29, None)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            shared_probe(FIELD, |_| {}, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            shared_probe(FIELD, |_| {}, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    fn resource_plan(class: &[u8], name: &str) -> Result<Plan, String> {
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .map_err(|error| format!("snapshot: {error:?}"))?;
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(name.as_bytes().to_vec()),
            descriptor: JvmBytes(b"(I)I".to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed = analyze_method_ir(&[snapshot], &request, &mut budget)
            .map_err(|error| format!("analysis: {error:?}"))?;
        let ir = analyzed.ir();
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let current = canonical
            .blocks()
            .iter()
            .find(|block| block.id().bci() == 0)
            .map(|block| block.id())
            .ok_or_else(|| "entry block missing".to_string())?;
        let rows = code.exception_handlers.clone();
        let sites = crate::init::Sites::empty();
        let mut facts = Facts::new(
            canonical,
            &view,
            ssa,
            &ops,
            ir.constant_pool(),
            &rows,
            &sites,
            &mut budget,
        );
        let row = rows
            .first()
            .ok_or_else(|| "resource row missing".to_string())?;
        super::twr::twr(&mut facts, &crate::pass::JAVA_8, current, row)
            .map_err(|_| "TWR refused".to_string())
    }

    #[test]
    fn constructor_resource_requires_its_verified_site() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/multi-resource-twr/release8/MultiResourceTwr.class"
        );
        let mut budget = Budget::new(limits());
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("the frozen fixture opens");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(class).to_hex().to_string()),
                length: class.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        let method = PhysicalMethodId {
            owner: definition,
            name: JvmBytes(b"run".to_vec()),
            descriptor: JvmBytes(b"()I".to_vec()),
        };
        let domain = LoadDomain {
            loader: LoaderId("app".to_string()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let request = MethodAnalysisRequest {
            environment: ResolutionEnvironment {
                runtime: RuntimeView {
                    physical: PhysicalView {
                        snapshot: snapshot.id().clone(),
                        scope: PhysicalScope::SnapshotAll,
                    },
                    profile: RuntimeProfile {
                        java_release: 8,
                        multi_release: MultiReleasePolicy::Disabled,
                        layout: LayoutMode::Generic,
                    },
                    load_domain: domain.clone(),
                },
                domains: vec![domain],
                providers: Vec::new(),
            },
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analyzed = analyze_method_ir(&[snapshot], &request, &mut budget)
            .expect("the frozen run method analyzes");
        let ir = analyzed.ir();
        let canonical = ir.canonical().unwrap();
        let ssa = ir.ssa().unwrap();
        let code = ir.code().unwrap();
        let ops = Operations::of(code, ir.constant_pool());
        let chains = crate::concat::plan(ssa, &ops, &crate::build::FieldCopies::default());
        let view = NormalFlowView::build(canonical, &mut budget).unwrap();
        let rows = code.exception_handlers.clone();

        for (reserved, expected) in [
            (BTreeSet::new(), [Some(((0, 10), 0)), Some(((10, 20), 1))]),
            (BTreeSet::from([0]), [None, Some(((10, 20), 1))]),
            (BTreeSet::from([10]), [Some(((0, 10), 0)), None]),
        ] {
            let fields = crate::field::Plan::empty();
            let arrays = crate::build::ArrayInitializers::default();
            let sites = crate::init::sites(
                crate::init::SitesContext {
                    ssa,
                    operations: &ops,
                    chains: &chains,
                    reserved: &reserved,
                    fields: &fields,
                    member_targets: &[],
                    method: &crate::facts::MethodFacts::new("run", "()V", 0),
                    code,
                },
                &arrays,
            );
            for (index, (store, floor, end)) in [(9, 0, 10), (19, 10, 20)].into_iter().enumerate() {
                let mut case_budget = Budget::new(limits());
                let facts = Facts::new(
                    canonical,
                    &view,
                    ssa,
                    &ops,
                    ir.constant_pool(),
                    &rows,
                    &sites,
                    &mut case_budget,
                );
                let expected = expected[index]
                    .map(Ok)
                    .unwrap_or(Err((Unproven::ResourceInit, store)));
                assert_eq!(
                    initialisation(&facts, end, floor),
                    expected,
                    "store at BCI {store}, reserved allocations {reserved:?}"
                );
            }
        }

        let empty_sites = crate::init::Sites::empty();
        let mut case_budget = Budget::new(limits());
        let facts = Facts::new(
            canonical,
            &view,
            ssa,
            &ops,
            ir.constant_pool(),
            &rows,
            &empty_sites,
            &mut case_budget,
        );
        assert_eq!(
            initialisation(&facts, 10, 0),
            Err((Unproven::ResourceInit, 9))
        );
        assert_eq!(
            initialisation(&facts, 20, 10),
            Err((Unproven::ResourceInit, 19))
        );

        let arrays = crate::build::ArrayInitializers::default();
        let sites = crate::init::sites(
            crate::init::SitesContext {
                ssa,
                operations: &ops,
                chains: &chains,
                reserved: &BTreeSet::new(),
                fields: &crate::field::Plan::empty(),
                member_targets: &[],
                method: &crate::facts::MethodFacts::new("run", "()V", 0),
                code,
            },
            &arrays,
        );
        let mut case_budget = Budget::new(limits());
        let facts = Facts::new(
            canonical,
            &view,
            ssa,
            &ops,
            ir.constant_pool(),
            &rows,
            &sites,
            &mut case_budget,
        );
        assert_eq!(
            super::twr::constructed_initialisation(&facts, 19, 10, 19),
            Err(19)
        );
    }

    #[test]
    fn a_terminal_saved_return_is_part_of_the_resource_plan() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/p3-multi-resource-twr/TwrReturnTail.class"
        );
        let plan = resource_plan(class, "runSaved").expect("the TWR structure is recognized");
        let Shape::Resources {
            returns: Some(20),
            cleanup,
            ..
        } = plan.shape()
        else {
            panic!("the body store/load/return tail is proved")
        };
        assert!(cleanup.contains(&21), "the proved primary handler is owned");
        assert!(
            !cleanup.contains(&19) && !cleanup.contains(&20),
            "the source return tail remains live"
        );
    }

    #[test]
    fn implicit_cleanup_has_a_physical_copy_certificate() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
        );
        let proved = proof(class, "run").expect("the straight call copies match");
        assert_eq!(proved.protected, (0, 20));
        assert_eq!(proved.normal_cleanup, (20, 23));
        assert_eq!(proved.handler_cleanup, (26, 29));
        assert_eq!(proved.saved_return, (19, 24));
        assert_eq!(proved.primary, (25, 29, 30));
        assert_eq!(proved.row_ordinal, 0);
        assert!(proved.join.is_none());
        assert!(proved.owned.iter().any(|block| block.bci() == 25));
        assert!(proved.origins.contains(&20) && proved.origins.contains(&26));
    }

    #[test]
    fn widened_range_cannot_reenter_the_proved_cleanup() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-24/finally-range-widened/ImplicitCleanup.class"
        );
        assert!(proof(class, "run").is_none());
    }

    #[test]
    fn a_competing_row_refuses_the_same_otherwise_proved_copy() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
        );
        assert!(proof(class, "run").is_some());
        assert!(proof_with_row(class, "run", true).is_none());
    }

    #[test]
    fn changed_argument_or_missing_coverage_refuses_the_copy() {
        let baseline = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/baseline/CleanupBoundaries.class"
        );
        let divergent = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/copy-divergence/CleanupBoundaries.class"
        );
        let narrowed = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/snapshot-boundaries/range-narrowed/CleanupBoundaries.class"
        );
        let proved = proof(baseline, "snapshotReturn").expect("the matching snapshot copies prove");
        assert_eq!(proved.protected, (5, 14));
        assert_eq!(proved.normal_cleanup, (14, 24));
        assert_eq!(proved.handler_cleanup, (27, 37));
        assert_eq!(proved.saved_return, (13, 25));
        assert!(proof(divergent, "snapshotReturn").is_none());
        assert!(proof(narrowed, "snapshotReturn").is_none());
    }

    #[test]
    fn different_cleanup_member_refuses_the_copy() {
        let baseline =
            include_bytes!("../../../../../tests/fixtures/p3-finally-proof/TargetCopies.class");
        let changed = include_bytes!(
            "../../../../../tests/fixtures/p3-finally-proof/TargetCopiesDifferentTarget.class"
        );
        assert!(proof(baseline, "run").is_some());
        assert!(proof(changed, "run").is_none());
    }

    #[test]
    fn repeated_cleanup_calls_stay_outside_the_single_call_slice() {
        let class =
            include_bytes!("../../../../../tests/fixtures/p3-finally-proof/RepeatedCopies.class");
        assert!(proof(class, "run").is_none());
    }

    #[test]
    fn an_extra_cleanup_result_consumer_is_refused() {
        let class =
            include_bytes!("../../../../../tests/fixtures/p3-finally-proof/ExtraConsumer.class");
        assert!(
            probe_descriptor(class, "run", b"()I", false, None, |facts| {
                let row = facts.handlers[0].clone();
                assert!(
                    prove_conditional_return_finally(facts, &row)
                        .unwrap()
                        .is_none()
                );
            })
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn proof_propagates_the_existing_budget_and_cancellation_stops() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/finally-completion/implicit-cleanup/ImplicitCleanup.class"
        );
        assert!(matches!(
            probe(class, "run", false, Some("budget")),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            probe(class, "run", false, Some("cancel")),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn the_inner_finally_composite_propagates_the_budget_and_cancellation_stops() {
        // The compound guard shape (`recover-twr-inner-finally`): the examination of the TWR
        // whose body holds an inner explicit `finally` obeys the same stops every other proof
        // does — a stopped run claims nothing.
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-02/compound-guard-patrol/twrfin/fixture/TF.class"
        );
        assert!(matches!(
            examine_probe_labelled(
                "TF",
                class,
                b"nested",
                b"()Ljava/lang/String;",
                Some("budget")
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled(
                "TF",
                class,
                b"nested",
                b"()Ljava/lang/String;",
                Some("cancel")
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }

    #[test]
    fn the_trailing_finally_composite_propagates_the_budget_and_cancellation_stops() {
        // The direct clause shape (`recover-twr-direct-finally`): the examination of the TWR
        // that itself carries a `finally` obeys the same stops every other proof does — a
        // stopped run claims nothing.
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-10-02/twr-clause-patrol/direct/fixture/PD.class"
        );
        assert!(matches!(
            examine_probe_labelled(
                "PD",
                class,
                b"soloFin",
                b"()Ljava/lang/String;",
                Some("budget")
            ),
            Err(StopReason::Budget { .. })
        ));
        assert!(matches!(
            examine_probe_labelled(
                "PD",
                class,
                b"soloFin",
                b"()Ljava/lang/String;",
                Some("cancel")
            ),
            Err(StopReason::Cancelled { .. })
        ));
    }
    // Canonical source and JVM-verified neighbors exercise the private proof on complete IR.

    const EXCEPTION_ONLY_BCIS: &[u32] = &[0, 2, 5, 6, 9, 10, 11, 13, 16, 17, 18];
    const EXCEPTION_ONLY_THROW_SITES: &[u32] = &[2, 6, 9, 13, 18];
    const EXTRA_ENTRY_BCIS: &[u32] = &[0, 2, 5, 6, 7, 10, 11, 13, 16, 17, 18];

    const CANONICAL_JAVAC8: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/sealed/javac8/FinallyCompletion.class"
    );
    const CANONICAL_JAVAC23: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/sealed/javac23/FinallyCompletion.class"
    );
    const INDEPENDENT_JAVAC23: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/v8/ExceptionOnlyFinally.class"
    );
    const INDEPENDENT_JAVAC8: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/v8-javac8/ExceptionOnlyFinally.class"
    );
    const BINDING_UNPROTECTED: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/binding-unprotected.class"
    );
    const ROW_SHRUNK: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/row-shrunk.class"
    );
    const CLEANUP_PROTECTED: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/cleanup-protected.class"
    );
    const COMPETING_ROW: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/competing-row.class"
    );
    const WRONG_RETHROW_VALUE: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/wrong-rethrow-value.class"
    );
    const EXTRA_NORMAL_HANDLER_ENTRY: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/extra-normal-handler-entry.class"
    );
    const FINALLY_EXPLICIT_RETURN: &[u8] = include_bytes!(
        "../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/finally-explicit-return.class"
    );

    fn assert_exception_only_complete_facts(facts: &Facts<'_>, expected_bcis: &[u32]) {
        use jarde_reader::model::OriginMember;

        assert!(facts.canonical.completeness().is_complete());
        assert_eq!(facts.order, expected_bcis);
        let effects = facts.ssa.effects().instructions();
        assert_eq!(effects.len(), expected_bcis.len());
        assert_eq!(
            effects
                .iter()
                .map(|instruction| instruction.bci())
                .collect::<Vec<_>>(),
            expected_bcis
        );

        // Only may-throw effects carry an instruction origin in SSA; the complete physical
        // instruction inventory is checked independently above and again in the public source map.
        let mut method_identity = None;
        for instruction in effects {
            if !instruction.may_throw() {
                assert!(instruction.origin().members.is_empty());
                continue;
            }
            assert_eq!(instruction.origin().members.len(), 1);
            let OriginMember::MethodPoint { method, bci } = &instruction.origin().members[0] else {
                panic!("the throw site keeps its exact physical method origin");
            };
            assert_eq!(instruction.bci(), *bci);
            assert_eq!(method.name.0, b"tryThrowsFinallyRuns");
            assert_eq!(method.descriptor.0, b"()I");
            if let Some(expected) = method_identity {
                assert_eq!(expected, method);
            } else {
                method_identity = Some(method);
            }
        }
        assert!(method_identity.is_some());
    }

    fn assert_exception_only_plan(plan: &Plan) {
        let Shape::Finally {
            cleanup,
            completion,
            row_ordinal,
            structured,
        } = plan.shape()
        else {
            panic!(
                "the exception-only lowering keeps the existing Finally shape: {:?}",
                plan.shape()
            );
        };
        assert_eq!(*row_ordinal, 0);
        assert!(!*structured);
        assert_eq!(*cleanup, (11, 17));
        assert!(matches!(
            completion,
            FinallyCompletion::Throws { throw_bci: 9 }
        ));

        // The certificate owns the entry and catch-copy handler blocks. Its complete physical bytecode
        // support is the sorted fact set; canonical block IDs do not pretend to enumerate their members.
        let mut owned_starts: Vec<u32> = plan.owned().iter().map(CanonicalBlockId::bci).collect();
        owned_starts.sort_unstable();
        assert_eq!(owned_starts, [0, 10]);
        let mut plan_facts = plan.facts().to_vec();
        plan_facts.sort_unstable();
        plan_facts.dedup();
        assert_eq!(plan_facts, EXCEPTION_ONLY_BCIS);
    }

    #[test]
    fn exception_only_finally_proves_independent_compilers_and_both_binding_row_boundaries() {
        for (label, class, binding_protected) in [
            ("independent javac23", INDEPENDENT_JAVAC23, true),
            ("independent javac8", INDEPENDENT_JAVAC8, true),
            ("sealed javac8", CANONICAL_JAVAC8, true),
            ("sealed javac23", CANONICAL_JAVAC23, true),
            ("binding-unprotected", BINDING_UNPROTECTED, false),
        ] {
            probe_descriptor(
                class,
                "tryThrowsFinallyRuns",
                b"()I",
                false,
                None,
                |facts| {
                    assert_exception_only_complete_facts(facts, EXCEPTION_ONLY_BCIS);
                    assert_eq!(facts.handlers.len(), 1);
                    let row = &facts.handlers[0];
                    assert_eq!(
                        (row.ordinal, row.start_bci, row.end_bci, row.handler_bci),
                        (0, 0, if binding_protected { 11 } else { 10 }, 10)
                    );
                    assert_eq!(row.catch_type_index, None);
                    assert_eq!(
                        facts
                            .canonical
                            .throw_sites()
                            .iter()
                            .map(|site| site.bci())
                            .collect::<Vec<_>>(),
                        EXCEPTION_ONLY_THROW_SITES,
                    );
                    assert_eq!(
                        facts
                            .ssa
                            .effects()
                            .instructions()
                            .iter()
                            .filter(|instruction| instruction.may_throw())
                            .map(|instruction| instruction.bci())
                            .collect::<Vec<_>>(),
                        EXCEPTION_ONLY_THROW_SITES,
                    );
                    for bci in [2, 6, 9] {
                        assert_eq!(
                            facts
                                .canonical
                                .throw_sites()
                                .iter()
                                .find(|site| site.bci() == bci)
                                .unwrap()
                                .handlers(),
                            &[0]
                        );
                    }
                    for bci in [13, 18] {
                        assert_eq!(
                            facts
                                .canonical
                                .throw_sites()
                                .iter()
                                .find(|site| site.bci() == bci)
                                .unwrap()
                                .handlers(),
                            &[] as &[u32]
                        );
                    }
                    let entry = facts.canonical.blocks()[0].id().clone();
                    assert_eq!(entry.bci(), 0);
                    let plan = prove_exception_only_finally(facts, &entry)
                        .unwrap_or_else(|stop| {
                            panic!("{label}: complete proof does not stop: {stop:?}")
                        })
                        .unwrap_or_else(|| panic!("{label}: complete semantic match is claimed"));
                    assert_exception_only_plan(&plan);
                },
            )
            .unwrap_or_else(|stop| panic!("{label}: helper completes: {stop:?}"));
        }
    }

    #[test]
    fn exception_only_finally_refuses_only_complete_canonical_semantic_neighbors() {
        for (label, class) in [
            ("row shrunk before explicit throw BCI 9", ROW_SHRUNK),
            ("cleanup call protected by own catch-all", CLEANUP_PROTECTED),
            ("competing typed Throwable row", COMPETING_ROW),
            ("wrong rethrow value", WRONG_RETHROW_VALUE),
            ("extra normal handler entry", EXTRA_NORMAL_HANDLER_ENTRY),
            ("explicit return from finally", FINALLY_EXPLICIT_RETURN),
        ] {
            probe_descriptor(
                class,
                "tryThrowsFinallyRuns",
                b"()I",
                false,
                None,
                |facts| {
                    // Completeness and the neighbor's actual decoded/table property are asserted
                    // before calling the semantic proof. These are not parser-invalid stop controls.
                    let expected_bcis = if label == "extra normal handler entry" {
                        EXTRA_ENTRY_BCIS
                    } else {
                        EXCEPTION_ONLY_BCIS
                    };
                    assert_exception_only_complete_facts(facts, expected_bcis);
                    match label {
                        "row shrunk before explicit throw BCI 9" => {
                            assert_eq!(facts.handlers[0].end_bci, 9);
                            assert_eq!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .find(|site| site.bci() == 9)
                                    .unwrap()
                                    .handlers(),
                                &[] as &[u32]
                            );
                        }
                        "cleanup call protected by own catch-all" => assert_eq!(
                            facts
                                .canonical
                                .throw_sites()
                                .iter()
                                .find(|site| site.bci() == 13)
                                .unwrap()
                                .handlers(),
                            &[0]
                        ),
                        "competing typed Throwable row" => {
                            assert_eq!(facts.handlers.len(), 2);
                            assert!(facts.handlers[0].catch_type_index.is_some());
                            assert_eq!(facts.handlers[0].start_bci, 0);
                            assert_eq!(facts.handlers[0].end_bci, 11);
                            assert_eq!(facts.handlers[0].handler_bci, 10);
                            assert_eq!(facts.handlers[0].ordinal, 0);
                            assert_eq!(facts.handlers[1].catch_type_index, None);
                            assert_eq!(facts.handlers[1].handler_bci, 10);
                            assert!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .filter(|site| matches!(site.bci(), 2 | 6 | 9))
                                    .all(|site| site.handlers() == [0, 1])
                            );
                        }
                        "wrong rethrow value" => assert_eq!(
                            facts
                                .ssa
                                .effects()
                                .instructions()
                                .iter()
                                .find(|instruction| instruction.bci() == 17)
                                .unwrap()
                                .opcode(),
                            0x01,
                        ),
                        "extra normal handler entry" => {
                            assert!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .all(|site| site.bci() != 6)
                            );
                            let source = facts
                                .block_of(7)
                                .expect("the new goto instruction has a block");
                            let handler = facts
                                .block_of(10)
                                .expect("the catch-copy binding has a block");
                            assert!(facts.canonical.edges().iter().any(|edge| {
                                edge.from() == source
                                    && edge.to() == handler
                                    && edge.kind()
                                        == jarde_jvm::method_ir::CanonicalEdgeKind::Normal
                            }));
                        }
                        "explicit return from finally" => {
                            assert!(
                                facts
                                    .canonical
                                    .throw_sites()
                                    .iter()
                                    .all(|site| site.bci() != 18)
                            );
                            let effects = facts.ssa.effects().instructions();
                            assert_eq!(
                                effects
                                    .iter()
                                    .find(|instruction| instruction.bci() == 17)
                                    .unwrap()
                                    .opcode(),
                                0x03
                            );
                            assert_eq!(
                                effects
                                    .iter()
                                    .find(|instruction| instruction.bci() == 18)
                                    .unwrap()
                                    .opcode(),
                                0xac
                            );
                        }
                        _ => unreachable!(),
                    }
                    let entry = facts.canonical.blocks()[0].id().clone();
                    assert!(
                        matches!(prove_exception_only_finally(facts, &entry), Ok(None)),
                        "{label}: complete but semantically different lowering must refuse"
                    );
                    if matches!(
                        label,
                        "explicit return from finally" | "wrong rethrow value"
                    ) {
                        // Both forms explicitly terminate `finally` (`return 0;` / `throw null;`)
                        // without reading `primary`, so `prove_abrupt_finally` claims them strictly
                        // as `AbruptTerminal` (never as normal-completing `Throws`).
                        let plan = prove_abrupt_finally(facts, &entry)
                            .expect("abrupt finally proof completes")
                            .expect("explicit abrupt finally is proved as AbruptTerminal");
                        assert!(matches!(
                            plan.shape(),
                            Shape::Finally {
                                completion: FinallyCompletion::AbruptTerminal {
                                    dead_save: None,
                                    drops_caught_with_pop: false,
                                },
                                structured: true,
                                ..
                            }
                        ));
                        assert!(plan.join().is_none());
                    } else {
                        assert!(
                            matches!(prove_abrupt_finally(facts, &entry), Ok(None)),
                            "{label}: negative control must also be refused by prove_abrupt_finally"
                        );
                    }
                },
            )
            .unwrap_or_else(|stop| {
                panic!("{label}: complete canonical analysis must not stop: {stop:?}")
            });
        }
    }

    #[test]
    fn exception_only_finally_stops_at_real_budget_cancel_and_deadline_checkpoints() {
        use jarde_reader::budget::CancellationToken;
        use jarde_reader::ledger::{
            LedgerEntryTiming, LedgerObserver, LedgerSite, OperationLedger, UsageOwner,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        #[derive(Debug)]
        struct Observer {
            charges: AtomicUsize,
            cancel_at: Option<usize>,
            delay_at: Option<usize>,
            token: CancellationToken,
        }
        impl LedgerObserver for Observer {
            fn entry(&self, site: LedgerSite, _: Option<LedgerEntryTiming>) {
                if !matches!(site, LedgerSite::Charge(_)) {
                    return;
                }
                let count = self.charges.fetch_add(1, Ordering::SeqCst) + 1;
                if self.cancel_at == Some(count) {
                    self.token.cancel();
                }
                if self.delay_at == Some(count) {
                    std::thread::sleep(Duration::from_millis(150));
                }
            }

            fn refusal(&self, _: LedgerSite, _: Option<jarde_reader::budget::BudgetDimension>) {}
        }

        probe_descriptor(
            CANONICAL_JAVAC8,
            "tryThrowsFinallyRuns",
            b"()I",
            false,
            None,
            |facts| {
                let entry = facts.canonical.blocks()[0].id().clone();
                assert_exception_only_complete_facts(facts, EXCEPTION_ONLY_BCIS);
                assert_eq!(facts.handlers.len(), 1);
                assert_eq!(facts.handlers[0].end_bci, 11);

                *facts.budget = Budget::new(limits());
                let baseline_observer = Arc::new(Observer {
                    charges: AtomicUsize::new(0),
                    cancel_at: None,
                    delay_at: None,
                    token: CancellationToken::new(),
                });
                let ledger =
                    OperationLedger::new(facts.budget).with_observer(baseline_observer.clone());
                facts.budget.with_ledger(ledger, UsageOwner::Methods);
                let plan = prove_exception_only_finally(facts, &entry)
                    .expect("complete proof does not stop")
                    .expect("canonical exception-only finally is proved");
                assert_exception_only_plan(&plan);
                let paid = facts.budget.usage().analysis_steps;
                let charges = baseline_observer.charges.load(Ordering::SeqCst);
                assert!(paid > 10 && charges > 10);
                assert_eq!(paid, u64::try_from(charges).unwrap());

                // Refuse before the first proof charge.
                let mut early_limits = limits();
                early_limits.analysis_steps = 0;
                *facts.budget = Budget::new(early_limits);
                assert!(matches!(
                    prove_exception_only_finally(facts, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        ..
                    })
                ));
                assert_eq!(facts.budget.usage().analysis_steps, 0);

                // Admit every measured charge but the last one; no partially assembled plan escapes.
                let mut late_limits = limits();
                late_limits.analysis_steps = paid - 1;
                *facts.budget = Budget::new(late_limits);
                assert!(matches!(
                    prove_exception_only_finally(facts, &entry),
                    Err(StopReason::Budget {
                        dimension: jarde_reader::budget::BudgetDimension::AnalysisSteps,
                        ..
                    })
                ));
                assert_eq!(facts.budget.usage().analysis_steps, paid - 1);

                // Cancellation is triggered from a real ledger charge, including near the final one.
                for cancel_at in [1, charges - 1] {
                    let token = CancellationToken::new();
                    *facts.budget = Budget::with_cancellation_token(limits(), token.clone());
                    let observer = Arc::new(Observer {
                        charges: AtomicUsize::new(0),
                        cancel_at: Some(cancel_at),
                        delay_at: None,
                        token: token.clone(),
                    });
                    let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
                    facts.budget.with_ledger(ledger, UsageOwner::Methods);
                    assert!(matches!(
                        prove_exception_only_finally(facts, &entry),
                        Err(StopReason::Cancelled { .. })
                    ));
                    assert_eq!(observer.charges.load(Ordering::SeqCst), cancel_at);
                    assert_eq!(facts.budget.usage().analysis_steps, cancel_at as u64);
                }

                // A real elapsed deadline expires after proof entry: first at its first charge, then
                // close to the measured final charge. The 150 ms observer delay exceeds the 100 ms cap.
                for delay_at in [1, charges - 1] {
                    let mut deadline_limits = limits();
                    deadline_limits.elapsed_millis = 100;
                    let token = CancellationToken::new();
                    *facts.budget = Budget::with_cancellation_token(deadline_limits, token.clone());
                    let observer = Arc::new(Observer {
                        charges: AtomicUsize::new(0),
                        cancel_at: None,
                        delay_at: Some(delay_at),
                        token,
                    });
                    let ledger = OperationLedger::new(facts.budget).with_observer(observer.clone());
                    facts.budget.with_ledger(ledger, UsageOwner::Methods);
                    assert!(matches!(
                        prove_exception_only_finally(facts, &entry),
                        Err(StopReason::Budget {
                            dimension: jarde_reader::budget::BudgetDimension::ElapsedMillis,
                            ..
                        })
                    ));
                    assert_eq!(observer.charges.load(Ordering::SeqCst), delay_at);
                    assert_eq!(facts.budget.usage().analysis_steps, delay_at as u64);
                    assert!(facts.budget.usage().elapsed_millis >= 100);
                }

                // The enclosing legacy probe executes after this closure and needs its own open budget.
                *facts.budget = Budget::new(limits());
            },
        )
        .expect("the target helper analysis completes before proof-specific stops");
    }

    #[test]
    fn exception_only_finally_accepts_only_eliminated_entry_parameter_phis() {
        for (class, admitted) in [
            (include_bytes!("../../../../../tests/fixtures/recover-exception-only-finally-completion/v8/ExceptionOnlyLocal.class").as_slice(), true),
            (include_bytes!("../../../../../tests/fixtures/recover-exception-only-finally-completion/neighbors/parameter-reassigned.class").as_slice(), false),
        ] {
            probe_descriptor(class, "run", b"(Ljava/lang/RuntimeException;)I", false, None, |facts| {
                assert!(facts.canonical.completeness().is_complete());
                assert!(facts.canonical.unreachable().is_empty());
                assert_eq!(facts.canonical.blocks().len(), 2);
                assert_eq!(facts.ssa.phis().len(), 2);
                let phi = facts.ssa.phis().iter().find(|phi| phi.slot() == Slot::Local(0)).unwrap();
                assert!(facts.ssa.value(phi.value()).uses().is_empty());
                assert_eq!(facts.ssa.value(phi.value()).replaced_by().is_some(), admitted);
                let entry = facts.canonical.blocks()[0].id().clone();
                let plan = prove_exception_only_finally(facts, &entry).unwrap();
                assert_eq!(plan.is_some(), admitted);
                if let Some(plan) = plan {
                    assert!(matches!(plan.shape(), Shape::Finally { completion: FinallyCompletion::Throws { .. }, structured: false, .. }));
                    assert_eq!(plan.facts(), facts.order);
                    assert_eq!(plan.owned().len(), 2);
                    assert!(plan.join().is_none());
                }
            }).unwrap();
        }
    }
}
