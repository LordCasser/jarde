//! Synchronized monitor-guard proof rules (`D.1` split of `region::guard`).

use super::*;

/// One `synchronized` handler, as the monitor proof reads it.
pub(super) struct MonitorHandler {
    /// The handler's own instruction range.
    span: (u32, u32),
    /// The block the handler's instructions are in.
    entry: CanonicalBlockId,
    /// The BCI of the exit the handler performs.
    exit_bci: u32,
}

/// Proves that the row's handler leaves the monitor before it rethrows what it caught.
pub(super) fn monitor_handler(
    facts: &Facts<'_>,
    row: &ExceptionHandlerFact,
    lock: u16,
) -> Result<MonitorHandler, Cause> {
    let entry = facts
        .row_handler(row)
        .ok_or((Unproven::Handler, row.handler_bci))?;
    let sequence = facts.sequence(&entry);
    let [
        (_, Some(Operation::Store { slot: primary })),
        (_, Some(Operation::Load { slot: loaded })),
        (exit_bci, Some(Operation::Monitor { enter: false })),
        (_, Some(Operation::Load { slot: rethrown })),
        (_, Some(Operation::Throw)),
    ] = sequence.as_slice()
    else {
        return Err((Unproven::Monitor, entry.bci()));
    };
    if *loaded != lock || *rethrown != *primary {
        return Err((Unproven::Monitor, entry.bci()));
    }
    if !facts.view.successor_ids(&entry).is_empty() {
        return Err((Unproven::Monitor, entry.bci()));
    }
    let last = facts
        .in_block(&entry)
        .last()
        .ok_or((Unproven::Monitor, entry.bci()))?;
    Ok(MonitorHandler {
        span: (entry.bci(), facts.span_end(last.bci())),
        entry,
        exit_bci: *exit_bci,
    })
}

/// The `synchronized` shape: one `monitorenter`, one `monitorexit` on each path out of the region.
pub(super) fn monitor(
    facts: &mut Facts<'_>,
    profile: &crate::pass::SourceTarget,
    current: &CanonicalBlockId,
) -> Result<Option<Verdict>, StopReason> {
    let start = current.bci();
    let Some(enter) = facts
        .in_block(current)
        .iter()
        .map(|instruction| instruction.bci())
        .find(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: true })))
    else {
        return Ok(None);
    };
    facts.charge(enter)?;
    let refuse = |unproven: Unproven, at: u32| Verdict::refused(Some(&MONITOR), unproven, at);
    if !MONITOR.admits(profile) {
        return Ok(Some(refuse(Unproven::Profile, enter)));
    }
    // The whole body holds one `monitorenter` — or two, the second the **inner** synchronized a
    // source `synchronized (outer) { … synchronized (inner) { … } … }` writes inside the outer's
    // region. Anything else (three or more, a second enter before this one) is not a shape this
    // rule presents, and the pair itself is proved below the header checks the outer passes.
    let enters: Vec<u32> = facts
        .order
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: true })))
        .collect();
    let nested_enter = match enters.as_slice() {
        [only] if *only == enter => None,
        [outer, inner] if *outer == enter && *inner > enter => Some(*inner),
        _ => return Ok(Some(refuse(Unproven::Monitor, enter))),
    };
    let Some(store_bci) = facts.previous_bci(enter) else {
        return Ok(Some(refuse(Unproven::Monitor, enter)));
    };
    let Some(Operation::Store { slot: lock }) = facts.op(store_bci) else {
        return Ok(Some(refuse(Unproven::Monitor, store_bci)));
    };
    let lock = *lock;
    if !facts.one_expression((start, store_bci), enter) {
        return Ok(Some(refuse(Unproven::Monitor, start)));
    }
    // The enter locks the value the header's own store filled: the `dup; astore slot;
    // monitorenter` idiom javac emits. The tie is the same one the inner pair below is proved
    // by, stated once in [`header_lock_ties`].
    if !header_lock_ties(facts, store_bci, enter) {
        return Ok(Some(refuse(Unproven::Monitor, enter)));
    }
    let monitor_exits: Vec<u32> = facts
        .order
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: false })))
        .collect();
    if nested_enter.is_none() && monitor_exits.len() == 3 {
        return Ok(Some(
            match monitor_branches(facts, start, enter, lock, &monitor_exits)? {
                Ok(plan) => Verdict::Claimed(Box::new(plan)),
                Err((unproven, at)) => refuse(unproven, at),
            },
        ));
    }
    // The row: its range begins right after the enter.
    let Some(after) = facts.next_bci(enter) else {
        return Ok(Some(refuse(Unproven::Monitor, enter)));
    };
    let covering = facts.covering(after);
    let Some(row) = facts.innermost(after).cloned() else {
        return Ok(Some(refuse(
            if covering.is_empty() {
                Unproven::Handler
            } else {
                Unproven::RowsOverlap
            },
            after,
        )));
    };
    if row.start_bci != after {
        return Ok(Some(refuse(Unproven::RangeStart, after)));
    }
    // The exits of the whole body: exactly two, the normal path's and the handler's — or, where a
    // nested pair was found, four, of which the inner pair proved below takes its two and the
    // outer's own remain.
    let exits: Vec<u32> = facts
        .order
        .iter()
        .copied()
        .filter(|bci| matches!(facts.op(*bci), Some(Operation::Monitor { enter: false })))
        .collect();
    let (normal_exit, handler_exit, mut nested, nested_facts) = match nested_enter {
        None => {
            let [normal_exit, handler_exit] = exits.as_slice() else {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            };
            (*normal_exit, *handler_exit, None, Vec::new())
        }
        Some(inner_enter) => {
            // The inner pair's own proof: the header idiom, the slot its exits read, the row that
            // protects its body, and the handler that leaves its monitor before rethrowing — the
            // same pairing the outer's own pair is proved by, read inside the outer's region.
            let Some(pair) = inner_monitor_pair(facts, &row, after, lock, inner_enter, &exits)?
            else {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            };
            let remaining: Vec<u32> = exits
                .iter()
                .copied()
                .filter(|bci| *bci != pair.normal_exit_bci && *bci != pair.handler_exit_bci)
                .collect();
            let [normal_exit, handler_exit] = remaining.as_slice() else {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            };
            // The inner synchronized completes inside the outer's own body: its normal exit
            // precedes the outer's, so the outer never leaves first on the path both take. The
            // inner handler may lie past the outer's own exit — the `return` shape's layout puts
            // every handler after the return — exactly as the outer's own handler does.
            if pair.normal_exit_bci >= *normal_exit {
                return Ok(Some(refuse(Unproven::Monitor, enter)));
            }
            let nested_facts = vec![
                inner_enter,
                pair.exit_load,
                pair.normal_exit_bci,
                pair.handler_entry.bci(),
                pair.handler_exit_bci,
            ];
            let nested = Box::new(InnerMonitor {
                span: (pair.header_start, pair.handler_end),
                enter_bci: inner_enter,
                normal_exit_bci: pair.normal_exit_bci,
                body: (pair.body_start, pair.exit_load),
                handler_entry: pair.handler_entry.clone(),
                returns: None,
            });
            (*normal_exit, *handler_exit, Some(nested), nested_facts)
        }
    };
    let Some(exit_load) = facts.previous_bci(normal_exit) else {
        return Ok(Some(refuse(Unproven::Monitor, normal_exit)));
    };
    if facts.op(exit_load) != Some(&Operation::Load { slot: lock }) {
        return Ok(Some(refuse(Unproven::Monitor, exit_load)));
    }
    // The instruction after the normal exit: `javac` writes either the `goto` that carries the run
    // on after the statement or — where the statement's body returns — the `return` itself. The
    // range a monitor's row declares ends between the exit and that instruction in both shapes: the
    // exit is protected (it may raise), the instruction after it is not. Any other instruction, and
    // a `return` whose own links the proof below cannot read, is a shape this rule does not present.
    let Some(after) = facts.next_bci(normal_exit) else {
        return Ok(Some(refuse(Unproven::Monitor, normal_exit)));
    };
    let mut returned: Option<(ValueId, u32)> = None;
    let returns: Option<u32> = match facts.op(after) {
        // Today's shape: the statement's run continues at the transfer's own target.
        Some(Operation::Transfer) => None,
        // The `return` shape: the method ends with the value the region's own instructions left on
        // the stack. That value is read off the stack — not out of a local, and not a second read of
        // anything — and what proves it is the **definition** of the value the return reads: it has
        // to be an instruction inside the guarded body, which is where the statement's own run is.
        Some(Operation::Return) => {
            let Some(instruction) = facts.step(after).map(|step| step.instruction) else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            let operands = stack_operands(instruction);
            // A void `return` reads no stack value, and one that reads several is not a return this
            // subset writes: both are refused rather than presented.
            let [(_slot, value)] = operands.as_slice() else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            let Definition::Instruction { bci: produced, .. } =
                facts.ssa.value(facts.resolve(*value)).def()
            else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            // A value produced before the `monitorenter` (the header's own load of `this`, say) is
            // outside the region the statement guards, and writing the statement would move where it
            // is read from: it stays refused.
            if *produced < row.start_bci || *produced >= exit_load {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            }
            returned = Some((facts.resolve(*value), *produced));
            Some(after)
        }
        _ => return Ok(Some(refuse(Unproven::Monitor, after))),
    };
    // The nested pair's own `return`, where the normal path returns: the value's own production
    // decides which braces the statement's `return` belongs to. It belongs **inside** the inner
    // braces exactly where the value and every instruction the expression under it evaluates lie in
    // the inner body's own range — the order the bytecode already has, so the presented text moves
    // no evaluation across the inner `monitorexit` (sync-return-timing patrol: `NL`'s
    // `synchronized (LOCK) { synchronized (NL.class) { return "n" + o; } }`, whose evaluation the
    // exit follows). Every other reading keeps the single-monitor placement: the `return` written
    // after the inner block, inside the outer braces, where the outer shape's own `returns` puts it.
    let inner_returns = match (nested.as_deref(), returns, returned) {
        (Some(pair), Some(return_bci), Some((value, produced)))
            if pair.body.0 <= produced
                && produced < pair.body.1
                && expression_inside(facts, value, pair.body)? =>
        {
            Some(return_bci)
        }
        _ => None,
    };
    if let (Some(pair), Some(return_bci)) = (nested.as_deref_mut(), inner_returns) {
        pair.returns = Some(return_bci);
    }
    if row.end_bci != after {
        return Ok(Some(refuse(Unproven::RangeEnd, row.end_bci)));
    }
    // Where the statement's claim ends: the join the run continues at, or — where the normal path
    // returns — the instruction after the return, which is the end of the method. The handler's own
    // range lies between the transfer and that join in the `goto` shape, and *after* the return in
    // the `return` shape, which is why it is claimed explicitly below.
    let (end, join): (u32, Option<CanonicalBlockId>) = match returns {
        Some(return_bci) => (facts.span_end(return_bci), None),
        None => {
            let join_bci = facts.block_of(after).and_then(|block| {
                facts
                    .view
                    .successor_ids(block)
                    .first()
                    .map(|joins| joins.bci())
            });
            let Some(join_bci) = join_bci else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            let Some(join) = facts.block_at(join_bci) else {
                return Ok(Some(refuse(Unproven::Monitor, after)));
            };
            (join_bci, Some(join))
        }
    };
    // The handler leaves the same monitor, and its own exit is protected by itself: a `monitorexit`
    // may raise, and an exit outside every range would leave the monitor held.
    let handler = match monitor_handler(facts, &row, lock) {
        Ok(handler) => handler,
        Err((unproven, at)) => return Ok(Some(refuse(unproven, at))),
    };
    if handler.exit_bci != handler_exit {
        return Ok(Some(refuse(Unproven::Monitor, handler_exit)));
    }
    let guarded_rows: BTreeSet<u32> = facts
        .covering(handler_exit)
        .iter()
        .filter_map(|row| {
            (row.catch_type_index.is_none()
                && facts.row_handler(row).as_ref() == Some(&handler.entry))
            .then_some(row.ordinal)
        })
        .collect();
    if guarded_rows.is_empty() {
        return Ok(Some(refuse(Unproven::Monitor, handler_exit)));
    }
    let mut cleanup_rows = guarded_rows;
    cleanup_rows.insert(row.ordinal);
    // The body: the instructions the region protects, between the enter and the normal exit's
    // load. The single-monitor body is the straight run of statements this subset carries. A
    // nested pair's body is a **structured** one — it may hold the loop or branch that surrounds
    // or fills the inner block — and the region tree the walk builds from it is its presentation,
    // bounded exactly the way a proved `finally` body's is.
    let body = (row.start_bci, exit_load);
    if body.0 >= body.1 || (nested.is_none() && !facts.statement_free(body)) {
        return Ok(Some(refuse(Unproven::Body, body.0)));
    }
    // Everything between the statement's own start and where it ends belongs to it: its own run,
    // from the enter through the instruction after the exit's transfer or return, and the handler's
    // range beside it.
    let mut pieces: Vec<(u32, u32)> = vec![(start, facts.span_end(after)), handler.span];
    if let Err(cause) = explained(facts, start, end, &pieces) {
        return Ok(Some(refuse(cause.0, cause.1)));
    }
    let mut owned: Vec<CanonicalBlockId> = facts.blocks_in((start, end));
    // The handler's block is claimed even where it lies *outside* the statement's own range — after
    // a `return` that ends the method — because the statement writes the handler's exit: a block the
    // statement claimed and did not write would drop the statements it holds, and one it does not
    // claim at all is quoted as an uncovered block. The inner pair's handler is claimed for the same
    // reason: the inner statement took its place.
    if let Some(nested) = nested.as_deref() {
        let entry = nested.handler_entry.clone();
        if !owned.contains(&entry) {
            owned.push(entry);
        }
    }
    if !owned.contains(&handler.entry) {
        owned.push(handler.entry.clone());
    }
    owned.sort_by_key(|block| block.bci());
    pieces.clear();
    let mut facts_read: Vec<u32> = vec![
        enter,
        exit_load,
        normal_exit,
        handler.entry.bci(),
        handler.exit_bci,
    ];
    // The inner pair's own readings are anchors of the inner statement's text the same way: the
    // header, the exits and the handler it took the place of.
    facts_read.extend(nested_facts);
    if let Some(return_bci) = returns {
        // The `return` the normal path ends in is an instruction the proof read, and an anchor of
        // the statement's own text: the value it returns is the one the body's read produced.
        facts_read.push(return_bci);
    }
    facts_read.sort_unstable();
    Ok(Some(Verdict::Claimed(Box::new(Plan {
        shape: Shape::Monitor {
            enter_bci: enter,
            normal_exit_bci: normal_exit,
            cleanup_rows,
            returns,
            nested,
        },
        lead: (start, start),
        body,
        owned,
        join,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    }))))
}

/// The inner pair a nested `synchronized` body holds, as the proof read it: the exits and anchors
/// the outer proof pairs on, beside the record the shape itself carries.
struct ProvedInnerPair {
    /// The inner pair's unique normal-path `monitorexit`.
    normal_exit_bci: u32,
    /// The load in front of it: the instruction that names the slot the header stored.
    exit_load: u32,
    /// The inner pair's handler exit, proved by the handler's own sequence.
    handler_exit_bci: u32,
    /// The inner handler's entry block, and the end of its rethrow.
    handler_entry: CanonicalBlockId,
    handler_end: u32,
    /// The first instruction of the inner header's own expression.
    header_start: u32,
    /// The first instruction of the inner body: where the inner row begins.
    body_start: u32,
}

/// Proves the one paired inner monitor pair an outer `synchronized` body may hold: the inner
/// `synchronized (inner) { … }` of `synchronized (outer) { … synchronized (inner) { … } … }`.
///
/// The pairing is the outer's own, read inside the outer's region:
///
/// * the inner header is the one idiom — the value the inner `monitorenter` locks is the one the
///   header's own `dup; astore slot` produced, and the header expression begins where the last
///   statement of the outer body ends, derived backwards over exactly the instructions whose
///   written values the header consumes;
/// * the inner row begins right after the inner enter and stays inside the outer's own row — the
///   inner region never crosses out of the outer's protected range;
/// * the inner pair's normal exit is the one `monitorexit` whose load reads the inner slot inside
///   the inner row, and its handler leaves the inner monitor before rethrowing, protected by its
///   own catch-all row.
///
/// `None` is every way this reading falls short; the caller keeps the refusal it had.
fn inner_monitor_pair(
    facts: &mut Facts<'_>,
    row: &ExceptionHandlerFact,
    outer_after: u32,
    outer_lock: u16,
    inner_enter: u32,
    exits: &[u32],
) -> Result<Option<ProvedInnerPair>, StopReason> {
    // The header's own store, on its own slot: two monitors one slot shares is not a shape this
    // rule can pair — the exits' loads could not tell the pair's apart.
    let Some(inner_store) = facts.previous_bci(inner_enter) else {
        return Ok(None);
    };
    let Some(Operation::Store { slot: inner_lock }) = facts.op(inner_store) else {
        return Ok(None);
    };
    let inner_lock = *inner_lock;
    if inner_lock == outer_lock {
        return Ok(None);
    }
    if !header_lock_ties(facts, inner_store, inner_enter) {
        return Ok(None);
    }
    // The header is one expression that begins where the outer body's last statement ends. The
    // start is derived backwards from the store: an instruction joins the header only by a value
    // it writes that the header consumes, so a store, a branch or a discarded call's `pop` — a
    // statement of the body — ends the walk, and the header never reaches behind the outer's own
    // protected range.
    let header_end = facts.span_end(inner_enter);
    let mut header_start = inner_store;
    while header_start > outer_after {
        let Some(previous) = facts.previous_bci(header_start) else {
            break;
        };
        facts.charge(previous)?;
        let Some(step) = facts.step(previous) else {
            break;
        };
        if matches!(
            facts.op(previous),
            Some(Operation::Store { .. }) | Some(Operation::Increment { .. })
        ) || step.instruction.writes().is_empty()
        {
            break;
        }
        let consumed = step.instruction.writes().iter().all(|(_, written)| {
            facts.bcis((previous, header_end)).iter().any(|reader| {
                facts.step(*reader).is_some_and(|read| {
                    read.instruction
                        .reads()
                        .iter()
                        .any(|(_, value)| facts.same(*value, *written))
                })
            })
        });
        if !consumed {
            break;
        }
        header_start = previous;
    }
    if !facts.one_expression((header_start, inner_store), inner_enter) {
        return Ok(None);
    }
    // The inner row: it begins right after the inner enter, as the outer's own does, and it lies
    // wholly inside the outer's protected range.
    let Some(inner_after) = facts.next_bci(inner_enter) else {
        return Ok(None);
    };
    let Some(inner_row) = facts.innermost(inner_after) else {
        return Ok(None);
    };
    if inner_row.start_bci != inner_after
        || inner_row.start_bci <= row.start_bci
        || inner_row.end_bci > row.end_bci
    {
        return Ok(None);
    }
    // The inner pair's normal exit: the one exit inside the inner row whose load reads the slot
    // the inner header stored. Exits the outer row also covers stay the outer's own to pair.
    let mut normal: Option<(u32, u32)> = None;
    for exit in exits {
        let Some(load) = facts.previous_bci(*exit) else {
            continue;
        };
        facts.charge(*exit)?;
        if facts.op(load) == Some(&Operation::Load { slot: inner_lock })
            && inner_row.start_bci <= *exit
            && *exit < inner_row.end_bci
        {
            if normal.is_some() {
                return Ok(None);
            }
            normal = Some((*exit, load));
        }
    }
    let Some((normal_exit_bci, exit_load)) = normal else {
        return Ok(None);
    };
    // The inner handler: it leaves the inner monitor before rethrowing, and its own exit is one
    // of the body's — protected by its own catch-all row, the way the outer's handler is. Its
    // block lies past its protected range, where javac writes it: inside the outer's region in
    // the `goto` shape, past the shared `return` in the `return` shape, beside the outer's own.
    let Ok(handler) = monitor_handler(facts, inner_row, inner_lock) else {
        return Ok(None);
    };
    if !exits.contains(&handler.exit_bci)
        || handler.span.0 < inner_row.end_bci
        || facts
            .covering(handler.exit_bci)
            .iter()
            .filter(|guard| {
                guard.catch_type_index.is_none()
                    && facts.row_handler(guard).as_ref() == Some(&handler.entry)
            })
            .count()
            == 0
    {
        return Ok(None);
    }
    // The inner body begins where the inner row does and ends at the normal exit's load: the
    // instructions between the inner braces. An empty body is not a region the walk can recover,
    // and the pair keeps the refusal rather than present a block that holds nothing.
    if inner_row.start_bci >= exit_load {
        return Ok(None);
    }
    Ok(Some(ProvedInnerPair {
        normal_exit_bci,
        exit_load,
        handler_exit_bci: handler.exit_bci,
        handler_entry: handler.entry.clone(),
        handler_end: handler.span.1,
        header_start,
        body_start: inner_row.start_bci,
    }))
}

/// Whether every instruction the expression one value evaluates lies inside one half-open BCI
/// range.
///
/// The walk is the renderer's own chain (`render_value`): the value's definition and, under it, the
/// definitions of the operand-stack values its instruction reads. A read of a local slot is the
/// name of a local — the text reads that name and does not evaluate the instruction that filled the
/// slot — so the walk stops there, exactly as the renderer's does; a verified construction site's
/// own instructions join the chain, because the text writes the whole `new` expression where the
/// instance is consumed. A definition that is an entry is the method's own input, no bytecode of
/// the expression; a merge or a caught exception is a control-flow boundary whose place in the text
/// this reading does not prove, and the walk answers "no" rather than assume. Every visited value
/// is charged, so a deep chain cannot turn the reading into unaccounted work.
fn expression_inside(
    facts: &mut Facts<'_>,
    value: ValueId,
    range: (u32, u32),
) -> Result<bool, StopReason> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        let value = facts.resolve(value);
        if !seen.insert(value) {
            continue;
        }
        let definition = facts.ssa.value(value).def().clone();
        let at = match &definition {
            Definition::Instruction { bci, .. } | Definition::Caught { bci, .. } => *bci,
            Definition::Entry { block, .. } | Definition::Phi { block, .. } => block.bci(),
        };
        facts.charge(at)?;
        match definition {
            Definition::Instruction { bci, .. } => {
                if !(range.0 <= bci && bci < range.1) {
                    return Ok(false);
                }
                let Some(step) = facts.step(bci) else {
                    return Ok(false);
                };
                if let Some(site) = facts.sites.site_of(bci) {
                    let owned = site.owned.iter().chain(site.expression.iter());
                    if owned
                        .into_iter()
                        .any(|owned| !(range.0 <= *owned && *owned < range.1))
                    {
                        return Ok(false);
                    }
                }
                for (slot, operand) in step.instruction.reads() {
                    if matches!(slot, Slot::Stack(_)) {
                        pending.push(*operand);
                    }
                }
            }
            Definition::Entry { .. } => {}
            Definition::Phi { .. } | Definition::Caught { .. } => return Ok(false),
        }
    }
    Ok(true)
}

/// The tie every `synchronized` header states, outer or inner: the value the `monitorenter` locks
/// is the one the header's own store filled — either the very value that store wrote, or, the
/// idiom javac emits (`dup; astore slot; monitorenter`), the other output of the duplication that
/// produced both. Without that tie, "the exits leave the monitor the body entered" would be a
/// guess, and a `synchronized` block that leaves another object is a different program.
fn header_lock_ties(facts: &Facts<'_>, store_bci: u32, enter: u32) -> bool {
    let Some(entered_read) = facts.step(enter).map(|step| {
        step.instruction
            .reads()
            .iter()
            .map(|(_, value)| *value)
            .collect::<Vec<ValueId>>()
    }) else {
        return false;
    };
    let [entered] = entered_read.as_slice() else {
        return false;
    };
    let produced = facts.ssa.value(*entered).def().clone();
    let Some(store) = facts.step(store_bci).map(|step| step.instruction) else {
        return false;
    };
    let filled = store
        .writes()
        .iter()
        .any(|(_, written)| facts.same(*written, *entered))
        || store.reads().iter().any(|(_, read)| {
            facts.same(*read, *entered) || *facts.ssa.value(*read).def() == produced
        });
    let duplicated = match &produced {
        Definition::Instruction { bci, .. } => matches!(facts.op(*bci), Some(Operation::Duplicate)),
        _ => false,
    };
    filled && duplicated
}

/// Proves the one bounded two-return monitor shape carried by `Shape::MonitorBranches`.
/// Each arm is a straight expression ending in `monitorexit; return`; the two exceptional rows
/// cover the condition/first arm and second arm respectively and name the same exact cleanup.
fn monitor_branches(
    facts: &mut Facts<'_>,
    start: u32,
    enter: u32,
    lock: u16,
    exits: &[u32],
) -> Result<Result<Plan, Cause>, StopReason> {
    let refuse = |cause| Err(cause);
    let [then_exit, else_exit, handler_exit] = exits else {
        return Ok(refuse((Unproven::Monitor, enter)));
    };
    let mut branch_bci = None;
    for bci in facts.bcis((facts.next_bci(enter).unwrap_or(enter), *then_exit)) {
        facts.charge(bci)?;
        if matches!(facts.op(bci), Some(Operation::Comparison { .. })) {
            branch_bci = Some(bci);
            break;
        }
    }
    let Some(branch_bci) = branch_bci else {
        return Ok(refuse((Unproven::Monitor, enter)));
    };
    let Some(Operation::Comparison { target, .. }) = facts.op(branch_bci) else {
        unreachable!("the selected operation is a comparison")
    };
    let Some(then_start) = facts.next_bci(branch_bci) else {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    };
    let else_start = *target;
    if then_start >= *then_exit
        || else_start != facts.block_at(else_start).map_or(u32::MAX, |b| b.bci())
        || else_start <= then_start
        || else_start >= *else_exit
    {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    }
    let Some(then_exit_load) = facts.previous_bci(*then_exit) else {
        return Ok(refuse((Unproven::Monitor, *then_exit)));
    };
    let Some(else_exit_load) = facts.previous_bci(*else_exit) else {
        return Ok(refuse((Unproven::Monitor, *else_exit)));
    };
    if facts.op(then_exit_load) != Some(&Operation::Load { slot: lock })
        || facts.op(else_exit_load) != Some(&Operation::Load { slot: lock })
    {
        return Ok(refuse((Unproven::Monitor, then_exit_load)));
    }
    let Some(then_return) = facts.next_bci(*then_exit) else {
        return Ok(refuse((Unproven::Monitor, *then_exit)));
    };
    let Some(else_return) = facts.next_bci(*else_exit) else {
        return Ok(refuse((Unproven::Monitor, *else_exit)));
    };
    if !matches!(facts.op(then_return), Some(Operation::Return))
        || !matches!(facts.op(else_return), Some(Operation::Return))
    {
        return Ok(refuse((Unproven::Monitor, then_return)));
    }
    for (arm_start, exit_load, return_bci) in [
        (then_start, then_exit_load, then_return),
        (else_start, else_exit_load, else_return),
    ] {
        let Some(instruction) = facts.step(return_bci).map(|step| step.instruction) else {
            return Ok(refuse((Unproven::Monitor, return_bci)));
        };
        let operands = stack_operands(instruction);
        let [(_, value)] = operands.as_slice() else {
            return Ok(refuse((Unproven::Monitor, return_bci)));
        };
        let Definition::Instruction { bci: produced, .. } =
            facts.ssa.value(facts.resolve(*value)).def()
        else {
            return Ok(refuse((Unproven::Monitor, return_bci)));
        };
        let arm_span = (arm_start, exit_load);
        let mut checked_span = true;
        for bci in facts.bcis(arm_span) {
            facts.charge(bci)?;
            checked_span &= facts.op(bci).is_some();
        }
        if *produced < arm_start
            || *produced >= exit_load
            || !checked_span
            || !facts.statement_free(arm_span)
            || !facts.one_expression_bounded(arm_span, return_bci)?
        {
            return Ok(refuse((Unproven::Body, arm_start)));
        }
        // The compact arm emitter places the sole returned expression at `ireturn`. It may not
        // silently discard an independent invocation, local write, field write, or array write.
        // For this bounded shape, admit at most the direct value-producing invocation.
        for bci in facts.bcis((arm_start, exit_load)) {
            facts.charge(bci)?;
            match facts.op(bci) {
                Some(Operation::Invoke(_)) if bci == *produced => {}
                Some(
                    Operation::Invoke(_)
                    | Operation::Store { .. }
                    | Operation::Increment { .. }
                    | Operation::ArrayStore { .. },
                ) => {
                    return Ok(refuse((Unproven::Body, bci)));
                }
                Some(Operation::Field {
                    access: crate::facts::FieldAccess::Write,
                    ..
                }) => {
                    return Ok(refuse((Unproven::Body, bci)));
                }
                _ => {}
            }
        }
    }
    let Some(branch_block) = facts.block_of(branch_bci).cloned() else {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    };
    if facts
        .in_block(&branch_block)
        .last()
        .map(SsaInstruction::bci)
        != Some(branch_bci)
    {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    }
    if facts.in_block(&branch_block).iter().any(|instruction| {
        let bci = instruction.bci();
        bci > enter
            && bci < branch_bci
            && !matches!(
                facts.op(bci),
                Some(Operation::Load { .. } | Operation::Push(_))
            )
    }) {
        return Ok(refuse((Unproven::Body, branch_bci)));
    }
    let successors = facts.view.successor_ids(&branch_block);
    let Some(then_block) = facts.block_at(then_start) else {
        return Ok(refuse((Unproven::Monitor, then_start)));
    };
    let Some(else_block) = facts.block_at(else_start) else {
        return Ok(refuse((Unproven::Monitor, else_start)));
    };
    if successors.len() != 2
        || !successors.contains(&then_block)
        || !successors.contains(&else_block)
    {
        return Ok(refuse((Unproven::Monitor, branch_bci)));
    }
    // Do not accept hidden jumps, nested tests, or extra reachable arms in either body.
    for (arm_start, exit, ret) in [
        (then_start, *then_exit, then_return),
        (else_start, *else_exit, else_return),
    ] {
        let blocks = facts.blocks_in((arm_start, facts.span_end(ret)));
        if blocks.is_empty() {
            return Ok(refuse((Unproven::Span, arm_start)));
        }
        for (index, block) in blocks.iter().enumerate() {
            facts.charge(block.bci())?;
            let successors = facts.view.successor_ids(block);
            if index + 1 == blocks.len() {
                if !successors.is_empty() {
                    return Ok(refuse((Unproven::Monitor, block.bci())));
                }
            } else if successors.len() != 1 || successors[0] != blocks[index + 1] {
                return Ok(refuse((Unproven::Monitor, block.bci())));
            }
        }
        if !matches!(facts.op(exit), Some(Operation::Monitor { enter: false })) {
            return Ok(refuse((Unproven::Monitor, exit)));
        }
    }
    let Some(first_end) = facts.next_bci(*then_exit) else {
        return Ok(refuse((Unproven::Monitor, *then_exit)));
    };
    let Some(second_end) = facts.next_bci(*else_exit) else {
        return Ok(refuse((Unproven::Monitor, *else_exit)));
    };
    let mut rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if (row.start_bci, row.end_bci) == (facts.next_bci(enter).unwrap_or(enter), first_end)
            || (row.start_bci, row.end_bci) == (else_start, second_end)
        {
            rows.push(row.clone());
        }
    }
    let [then_row, else_row] = rows.as_slice() else {
        return Ok(refuse((Unproven::Handler, enter)));
    };
    if then_row.catch_type_index.is_some()
        || else_row.catch_type_index.is_some()
        || facts.row_handler(then_row) != facts.row_handler(else_row)
        || facts
            .covering(branch_bci)
            .iter()
            .any(|row| row.ordinal != then_row.ordinal)
    {
        return Ok(refuse((Unproven::Handler, branch_bci)));
    }
    for (span, expected) in [
        ((then_start, first_end), then_row.ordinal),
        ((else_start, second_end), else_row.ordinal),
    ] {
        for bci in facts.bcis(span) {
            facts.charge(bci)?;
            if facts
                .covering(bci)
                .iter()
                .any(|row| row.ordinal != expected)
            {
                return Ok(refuse((Unproven::Handler, bci)));
            }
        }
    }
    let handler = match monitor_handler(facts, then_row, lock) {
        Ok(handler) => handler,
        Err(cause) => return Ok(Err(cause)),
    };
    if handler.exit_bci != *handler_exit
        || facts.row_handler(else_row) != Some(handler.entry.clone())
    {
        return Ok(refuse((Unproven::Monitor, *handler_exit)));
    }
    let mut handler_rows = Vec::new();
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if facts.row_handler(row).as_ref() == Some(&handler.entry) {
            handler_rows.push(row);
        }
    }
    let self_rows = handler_rows
        .iter()
        .filter(|row| {
            (row.start_bci, row.end_bci) == (handler.entry.bci(), facts.span_end(handler.exit_bci))
                && row.catch_type_index.is_none()
        })
        .count();
    if self_rows != 1
        || handler_rows.len() != 3
        || handler_rows
            .iter()
            .any(|row| row.catch_type_index.is_some())
    {
        return Ok(refuse((Unproven::Handler, handler.exit_bci)));
    }
    let end = facts.span_end(else_return);
    if handler.entry.bci() != end {
        return Ok(refuse((Unproven::Span, end)));
    }
    let mut owned = facts.blocks_in((start, end));
    if !owned.contains(&handler.entry) {
        owned.push(handler.entry.clone());
    }
    owned.sort_by_key(CanonicalBlockId::bci);
    let mut facts_read = vec![
        enter,
        branch_bci,
        *then_exit,
        then_exit_load,
        then_return,
        *else_exit,
        else_exit_load,
        else_return,
        handler.entry.bci(),
        handler.exit_bci,
    ];
    // The `synchronized` statement replaces every instruction in its certified cleanup, including
    // loading and rethrowing the original exception object; retain the complete handler slice as
    // provenance rather than anchoring only its entry and monitor exit.
    facts_read.extend(facts.bcis(handler.span));
    facts_read.sort_unstable();
    facts_read.dedup();
    Ok(Ok(Plan {
        shape: Shape::MonitorBranches {
            enter_bci: enter,
            branch_bci,
            then_exit_bci: *then_exit,
            then_return_bci: then_return,
            else_exit_bci: *else_exit,
            else_return_bci: else_return,
        },
        lead: (start, start),
        body: (then_start, else_exit_load),
        owned,
        join: None,
        enclosing: None,
        finally_fallthrough: None,
        nested_finally: None,
        facts: facts_read,
    }))
}

#[cfg(test)]
mod monitor_branch_tests {
    use super::*;
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };

    fn plans(class: &[u8], name: &str, descriptor: &str) -> Vec<Verdict> {
        let mut budget = Budget::new(Limits {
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
        });
        let snapshot = ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), &mut budget)
            .expect("the frozen class opens");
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
        let domain = LoadDomain {
            loader: LoaderId("app".into()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let analyzed = analyze_method_ir(
            std::slice::from_ref(&snapshot),
            &MethodAnalysisRequest {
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
                method: PhysicalMethodId {
                    owner: definition,
                    name: JvmBytes(name.as_bytes().to_vec()),
                    descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
                },
                stages: AnalysisStage::ALL.to_vec(),
            },
            &mut budget,
        )
        .expect("the frozen method analyzes");
        let ir = analyzed.ir();
        let canonical = ir.canonical().expect("canonical CFG");
        let ssa = ir.ssa().expect("SSA");
        let code = ir.code().expect("Code attribute");
        let operations = Operations::of(code, ir.constant_pool());
        let view = NormalFlowView::build(canonical, &mut budget).expect("normal-flow view");
        let sites = crate::init::Sites::empty();
        let mut verdicts = Vec::new();
        for block in canonical.blocks() {
            verdicts.push(
                examine(
                    canonical,
                    &view,
                    ssa,
                    &operations,
                    ir.constant_pool(),
                    &code.exception_handlers,
                    &sites,
                    &crate::pass::JAVA_8,
                    block.id(),
                    &mut budget,
                )
                .expect("guard examination is bounded"),
            );
        }
        verdicts
    }

    #[test]
    fn completed_instance_field_prefix_is_not_a_resource_header() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-switch-catch/TestTryCatchFinally12$TestCls.class"
        );
        assert!(matches!(
            plans(class, "runTest", "(II)Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let resource = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-switch-catch/variants/TwrSwitchCatch.class"
        );
        assert!(matches!(
            plans(resource, "runTest", "(II)Ljava/lang/String;").first(),
            Some(Verdict::Refused { pass: Some(_), .. })
        ));
    }

    /// A statement that is no store — a `getstatic`-consuming call, a plain `void` call — is no
    /// resource's initialisation, so the named row behind it is not examined as one: the walk is
    /// left its own `NotGuarded`, which is what lets [`catches`] present the clause.
    #[test]
    fn a_non_store_statement_prefix_is_not_examined_as_a_resource_header() {
        let getstatic = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/near/P2GetstaticRead.class"
        );
        assert!(matches!(
            plans(getstatic, "run", "()Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let void_call = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/M5.class"
        );
        assert!(matches!(
            plans(void_call, "main", "([Ljava/lang/String;)V").first(),
            Some(Verdict::NotGuarded)
        ));
    }

    /// A named row one **completed store** precedes — the CF-15 crossing answer — is no resource
    /// header either: the store is one statement the walk reads, the range begins where it ends,
    /// and neither the row's end nor its handler closes anything, so no lowering of this shape
    /// could own the row. The construction store of `C1.five`, the same store in
    /// `C4.constructNamed` and the call store of N1's `main` are the three frozen shapes; the walk
    /// is left its own `NotGuarded`, which is what lets [`catches`] present the clauses.
    #[test]
    fn a_named_row_a_completed_store_precedes_is_not_examined_as_a_resource_header() {
        let five = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/C1.class"
        );
        assert!(matches!(
            plans(five, "five", "()Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let construct = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/C4.class"
        );
        assert!(matches!(
            plans(construct, "constructNamed", "()Ljava/lang/String;").first(),
            Some(Verdict::NotGuarded)
        ));
        let call = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/N1.class"
        );
        assert!(matches!(
            plans(call, "main", "([Ljava/lang/String;)V").first(),
            Some(Verdict::NotGuarded)
        ));
    }

    /// The crossing answer's own boundaries: a catch-all row, a row that splits the construction,
    /// a store whose run the walk cannot read and a construction the store does not follow keep
    /// the examination whose proof refuses — each fixture's verifier-valid neighbor is refused as
    /// a resource of this shape, never handed to [`catches`].
    #[test]
    fn the_crossing_answer_keeps_every_unreadable_or_unowned_store_refused() {
        const X1: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X1Catchall.class"
        );
        const X2: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X2Split.class"
        );
        const X3: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X3Between.class"
        );
        const X4: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X4DoubleUse.class"
        );
        const X5: &[u8] = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/crossing/X5CrossBlock.class"
        );
        for (name, class) in [
            ("X1Catchall", X1),
            ("X2Split", X2),
            ("X3Between", X3),
            ("X4DoubleUse", X4),
            ("X5CrossBlock", X5),
        ] {
            let verdicts = plans(class, "main", "([Ljava/lang/String;)V");
            assert!(
                verdicts
                    .iter()
                    .any(|verdict| matches!(verdict, Verdict::Refused { pass: Some(_), .. })),
                "{name} keeps its resource refusal: {verdicts:?}"
            );
            assert!(
                !verdicts
                    .iter()
                    .any(|verdict| matches!(verdict, Verdict::Claimed(_))),
                "{name} claims no header of this shape: {verdicts:?}"
            );
        }
    }

    /// A lowering's own row keeps its examination: `twrNamed`'s `Throwable` row one store precedes
    /// is refused by the proof its shape owes (the body this build cannot state), and the proved
    /// two-resource header of P5TwoResources keeps its certificate — neither is touched by the
    /// crossing answer.
    #[test]
    fn a_twr_lowering_row_a_completed_store_precedes_keeps_its_examination() {
        let twr_named = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/cf15-crossing-patrol/fixture/C4.class"
        );
        assert!(matches!(
            plans(twr_named, "twrNamed", "()Ljava/lang/String;").first(),
            Some(Verdict::Refused { pass: Some(_), .. })
        ));
        let two = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/near/P5TwoResources.class"
        );
        let verdicts = plans(two, "two", "()Ljava/lang/String;");
        assert!(verdicts.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::Resources { .. })
        )));
    }

    /// A provable two-resource header keeps its certificate: its resource stores are the ranges'
    /// own neighbours, so the no-store answer never touches them.
    #[test]
    fn a_two_resource_header_keeps_its_certificate() {
        let class = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-30/finallyonce-main-catches/fixture/near/P5TwoResources.class"
        );
        let verdicts = plans(class, "two", "()Ljava/lang/String;");
        assert!(verdicts.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::Resources { .. })
        )));
    }

    #[test]
    fn frozen_two_arm_fixture_is_one_monitor_plan_and_three_arm_control_is_refused() {
        let accepted = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/synchronized-multi-exit/SynchronizedMultiExit.class"
        );
        let refused = include_bytes!(
            "../../../../../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-22/synchronized-multi-exit/negative-three-arm/SynchronizedThreeWay.class"
        );
        let accepted = plans(accepted, "choose", "(Ljava/lang/Object;Z)I");
        assert!(accepted.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::MonitorBranches {
                branch_bci: 5,
                then_exit_bci: 13,
                then_return_bci: 14,
                else_exit_bci: 20,
                else_return_bci: 21,
                ..
            })
        )));
        let certified = accepted.iter().find_map(|verdict| match verdict {
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::MonitorBranches { .. }) => {
                Some(plan)
            }
            _ => None,
        });
        let facts = certified.expect("one certified two-arm monitor").facts();
        for bci in [12, 13, 14, 19, 20, 21, 22, 23, 24, 25, 26] {
            assert!(
                facts.contains(&bci),
                "monitor source provenance misses BCI {bci}"
            );
        }
        let refused = plans(refused, "choose", "(Ljava/lang/Object;I)I");
        assert!(!refused.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::MonitorBranches { .. })
        )));
    }

    #[test]
    fn existing_single_exit_monitor_plan_is_unchanged() {
        let class = include_bytes!("../../../../../tests/fixtures/p3-sync-return/v8/Locked.class");
        let verdicts = plans(class, "locked", "()I");
        assert!(verdicts.iter().any(|verdict| matches!(
            verdict,
            Verdict::Claimed(plan) if matches!(plan.shape(), Shape::Monitor {
                returns: Some(_), ..
            })
        )));
    }
}
