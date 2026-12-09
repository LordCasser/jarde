//! Removes one proved-dead handler quote once the ordinary tree already owns every normal block.
use super::*;
use crate::normal_flow::NormalFlowView;
use crate::region::Recovered;

/// The walk keeps the handler fallback until the single counted `for` explains every normal
/// instruction the statements themselves did not emit. A missing instruction that is not one of
/// that loop's transfers stays quoted.
pub(crate) fn project_dead_loop_transfer_handler(
    recovered: &mut Recovered,
    program: &mut Program,
    proof: &guard::DeadLoopTransferHandler,
    view: &NormalFlowView,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let at = proof.handler.bci();
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        inspection_steps(recovered, program, proof),
        Some(at),
    )?;
    if program.stmts.is_empty() {
        return Ok(false);
    }
    let Some(fallback_region) = only_handler_fallback(recovered, proof) else {
        return Ok(false);
    };
    let Some(owner_nodes) = normal_owners(recovered, proof, view, fallback_region) else {
        return Ok(false);
    };
    let Some(counted) = counted_for(recovered) else {
        return Ok(false);
    };
    if !loop_matches_view(view, &counted, &owner_nodes) {
        return Ok(false);
    }
    let Some(fallback_stmt) = program.stmts.iter().position(|statement| {
        matches!(&statement.kind, StmtKind::Fallback { bcis, .. } if bcis.as_slice() == proof.elided_bcis())
            && statement.origin.bcis() == BTreeSet::from_iter(proof.elided_bcis().iter().copied())
    }) else {
        return Ok(false);
    };
    if program.stmts.iter().enumerate().any(|(index, statement)| {
        index != fallback_stmt && contains_fallback(std::slice::from_ref(statement))
    }) {
        return Ok(false);
    }
    let Some(for_index) = for_statement(&program.stmts, &counted, fallback_stmt) else {
        return Ok(false);
    };
    let mut bcis = Vec::new();
    let mut names = Vec::new();
    for (index, statement) in program.stmts.iter().enumerate() {
        if index == fallback_stmt {
            continue;
        }
        stated_by_statement(statement, &mut names, &mut bcis);
    }
    let emitted: BTreeSet<u32> = bcis.into_iter().collect();
    let physical: BTreeSet<u32> = proof.normal_bcis().iter().copied().collect();
    let elided: BTreeSet<u32> = proof.elided_bcis().iter().copied().collect();
    if !emitted.is_subset(&physical) || !emitted.is_disjoint(&elided) {
        return Ok(false);
    }
    let missing: BTreeSet<u32> = physical.difference(&emitted).copied().collect();
    let Some(transfers) = explained_transfers(view, &counted, proof, &missing) else {
        return Ok(false);
    };
    let mut accounted = transfers;
    accounted.extend(elided.iter().copied());
    if accounted.is_empty() {
        return Ok(false);
    }
    let Some(statements) = program.statements.checked_sub(1) else {
        return Ok(false);
    };
    let origin = accounted
        .iter()
        .fold(program.stmts[for_index].origin.clone(), |origin, bci| {
            origin.plus_derived(Origin::derived(*bci))
        });
    let Some(handler_node) = view.index_of(&proof.handler) else {
        return Ok(false);
    };
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(accounted.len()).unwrap_or(u64::MAX),
        Some(at),
    )?;
    poll(budget, Some(at))?;
    program.stmts[for_index].origin = origin;
    program.stmts.remove(fallback_stmt);
    program.statements = statements;
    program.ragged = contains_fallback(&program.stmts);
    recovered.regions.remove(fallback_region);
    recovered.claimed = owner_nodes;
    recovered.claimed.insert(handler_node);
    Ok(true)
}

fn inspection_steps(
    recovered: &Recovered,
    program: &Program,
    proof: &guard::DeadLoopTransferHandler,
) -> u64 {
    u64::try_from(recovered.regions.len())
        .unwrap_or(u64::MAX)
        .saturating_add(u64::try_from(program.stmts.len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(proof.normal_bcis().len()).unwrap_or(u64::MAX))
        .saturating_add(u64::try_from(proof.elided_bcis().len()).unwrap_or(u64::MAX))
}

struct CountedFor {
    header: CanonicalBlockId,
    update_block: CanonicalBlockId,
    exit: Option<CanonicalBlockId>,
    init_bci: u32,
    update_bci: u32,
    test_bci: u32,
    members: BTreeSet<CanonicalBlockId>,
}

fn only_handler_fallback(
    recovered: &Recovered,
    proof: &guard::DeadLoopTransferHandler,
) -> Option<usize> {
    let mut found = None;
    for (index, region) in recovered.regions.iter().enumerate() {
        if !matches!(region, Region::Fallback { .. }) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let Region::Fallback { blocks, reason } = region else {
            return None;
        };
        let FallbackReason::UncoveredBlocks { blocks: missing } = reason else {
            return None;
        };
        if blocks.len() != 1
            || blocks[0] != proof.handler
            || missing.len() != 1
            || missing[0] != proof.handler.bci()
        {
            return None;
        }
        found = Some(index);
    }
    found
}

fn normal_owners(
    recovered: &Recovered,
    proof: &guard::DeadLoopTransferHandler,
    view: &NormalFlowView,
    fallback: usize,
) -> Option<BTreeSet<usize>> {
    let mut blocks = BTreeSet::new();
    for (index, region) in recovered.regions.iter().enumerate() {
        if index == fallback {
            continue;
        }
        if !region.is_structured() {
            return None;
        }
        for block in region.blocks() {
            if block == &proof.handler || !blocks.insert(block.clone()) {
                return None;
            }
        }
    }
    let mut nodes = BTreeSet::new();
    for block in &blocks {
        nodes.insert(view.index_of(block)?);
    }
    if nodes.len() + 1 != recovered.blocks || nodes != recovered.claimed {
        return None;
    }
    let handler_node = view.index_of(&proof.handler)?;
    if nodes.contains(&handler_node)
        || !view.predecessors(handler_node).is_empty()
        || !view.successors(handler_node).is_empty()
    {
        return None;
    }
    Some(nodes)
}

fn counted_for(recovered: &Recovered) -> Option<CountedFor> {
    let mut found = None;
    for region in &recovered.regions {
        if !walk_for(region, &mut found) {
            return None;
        }
    }
    found
}

fn walk_for(region: &Region, found: &mut Option<CountedFor>) -> bool {
    match region {
        Region::Sequence { regions } => regions.iter().all(|region| walk_for(region, found)),
        Region::If {
            then_arm, else_arm, ..
        }
        | Region::CompoundIf {
            then_arm, else_arm, ..
        } => walk_for(then_arm, found) && walk_for(else_arm, found),
        Region::Loop {
            header,
            tests,
            test_operator: None,
            form: LoopForm::While,
            for_header: Some(counted),
            body,
            exit,
            ..
        } => {
            let [(test_block, test_bci, _)] = tests.as_slice() else {
                return false;
            };
            if found.is_some() || test_block != header {
                return false;
            }
            if !body.iter().all(|region| walk_for(region, found)) || found.is_some() {
                return false;
            }
            let mut members = BTreeSet::new();
            for block in region.blocks() {
                if !members.insert(block.clone()) {
                    return false;
                }
            }
            *found = Some(CountedFor {
                header: header.clone(),
                update_block: counted.update_block.clone(),
                exit: exit.clone(),
                init_bci: counted.init_bci,
                update_bci: counted.update_bci,
                test_bci: *test_bci,
                members,
            });
            true
        }
        Region::Loop { .. }
        | Region::GuardedTypeSwitch { .. }
        | Region::EntrySplitLoop { .. }
        | Region::Try { .. }
        | Region::Guard { .. }
        | Region::ShortCircuitValue { .. } => false,
        Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
            groups.iter().all(|group| walk_for(&group.arm, found))
        }
        Region::Straight { .. }
        | Region::Fallback { .. }
        | Region::LoopBreak { .. }
        | Region::LoopContinue { .. }
        | Region::SwitchBreak { .. }
        | Region::TwoExitReturn { .. }
        | Region::SharedTailEarlyReturn { .. } => true,
    }
}

fn loop_matches_view(
    view: &NormalFlowView,
    counted: &CountedFor,
    owners: &BTreeSet<usize>,
) -> bool {
    if view.loops() != 1 {
        return false;
    }
    let Some(header) = view.index_of(&counted.header) else {
        return false;
    };
    let Some(natural) = view.loop_entered_at(header) else {
        return false;
    };
    if natural.is_irreducible() || !owners.contains(&header) {
        return false;
    }
    natural.blocks().iter().all(|node| {
        view.id_of(*node)
            .is_some_and(|block| counted.members.contains(block))
    })
}

fn for_statement(statements: &[Stmt], counted: &CountedFor, skip: usize) -> Option<usize> {
    let mut found = None;
    for (index, statement) in statements.iter().enumerate() {
        if index == skip {
            continue;
        }
        if let StmtKind::For {
            init, update, body, ..
        } = &statement.kind
        {
            if found.is_some()
                || statement.origin.primary().bci() != counted.test_bci
                || init.origin.primary().bci() != counted.init_bci
                || update.origin.primary().bci() != counted.update_bci
                || !statement_tree_holds(init)
                || !statement_tree_holds(update)
                || !body.iter().all(statement_tree_holds)
            {
                return None;
            }
            found = Some(index);
        } else if !statement_tree_holds(statement) {
            return None;
        }
    }
    found
}

fn statement_tree_holds(statement: &Stmt) -> bool {
    match &statement.kind {
        StmtKind::For { .. }
        | StmtKind::While { .. }
        | StmtKind::DoWhile { .. }
        | StmtKind::ForEach { .. }
        | StmtKind::Try { .. }
        | StmtKind::Fallback { .. }
        | StmtKind::Synchronized { .. }
        | StmtKind::Switch { .. } => false,
        StmtKind::If {
            then_body,
            else_body,
            ..
        } => then_body.iter().chain(else_body).all(statement_tree_holds),
        StmtKind::Declare { .. }
        | StmtKind::Assign { .. }
        | StmtKind::Return { .. }
        | StmtKind::Expr(_)
        | StmtKind::Break { .. }
        | StmtKind::Continue { .. } => true,
        _ => false,
    }
}

fn explained_transfers(
    view: &NormalFlowView,
    counted: &CountedFor,
    proof: &guard::DeadLoopTransferHandler,
    missing: &BTreeSet<u32>,
) -> Option<Vec<u32>> {
    let mut claimed = Vec::new();
    for transfer in proof.transfers() {
        if !missing.contains(&transfer.bci) {
            continue;
        }
        if !counted.members.contains(&transfer.from) {
            return None;
        }
        let successors = view.successor_ids(&transfer.from);
        let [target] = successors.as_slice() else {
            return None;
        };
        if target != &transfer.to {
            return None;
        }
        let loop_edge = target == &counted.header
            || target == &counted.update_block
            || counted.exit.as_ref() == Some(target);
        if !loop_edge {
            return None;
        }
        claimed.push(transfer.bci);
    }
    let claimed_set: BTreeSet<u32> = claimed.iter().copied().collect();
    (claimed_set == *missing).then_some(claimed)
}
