//! A dead catch-all beside one normal method: nothing that can run is delivered to its handler.
//! Eligibility is each throw site's handler list, not a conservative protected-range edge.
use super::*;

/// One unconditional normal transfer the ordinary builder may have folded into a loop.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NormalTransfer {
    pub(crate) bci: u32,
    pub(crate) from: CanonicalBlockId,
    pub(crate) to: CanonicalBlockId,
}

/// The handler block the normal projection may drop, plus the physical instructions that decision
/// was checked against. Nothing here is a sample offset table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeadLoopTransferHandler {
    pub(crate) handler: CanonicalBlockId,
    elided: Vec<u32>,
    normal_bcis: Vec<u32>,
    transfers: Vec<NormalTransfer>,
}

impl DeadLoopTransferHandler {
    pub(crate) fn elided_bcis(&self) -> &[u32] {
        &self.elided
    }

    pub(crate) fn normal_bcis(&self) -> &[u32] {
        &self.normal_bcis
    }

    pub(crate) fn transfers(&self) -> &[NormalTransfer] {
        &self.transfers
    }
}

/// The catch-all is dead when every row names that one empty-path handler, every other block is
/// reached from the normal entry, and no reachable throw site is delivered to a handler.
pub(super) fn prove(facts: &mut Facts<'_>) -> Result<Option<DeadLoopTransferHandler>, StopReason> {
    if !facts.canonical.completeness().is_complete()
        || facts.handlers.is_empty()
        || facts.order.is_empty()
        || facts.ssa.effects().instructions().len() != facts.order.len()
        || facts.canonical.handler_rows().len() != facts.handlers.len()
    {
        return Ok(None);
    }
    let entry_bci = facts.order[0];
    facts.charge(entry_bci)?;
    let Some(handler) = one_handler(facts)? else {
        return Ok(None);
    };
    let Some(handler_node) = facts.view.index_of(&handler) else {
        return Ok(None);
    };
    facts.charge(handler.bci())?;
    if !facts.view.predecessors(handler_node).is_empty()
        || !facts.view.successors(handler_node).is_empty()
        || facts.view.loop_entered_at(handler_node).is_some()
    {
        return Ok(None);
    }
    for edge in facts.canonical.edges() {
        facts.charge(edge.from().bci())?;
        if edge.from() == &handler && edge.to() != &handler {
            return Ok(None);
        }
    }
    let Some(entry) = facts.step(entry_bci).map(|step| step.block.clone()) else {
        return Ok(None);
    };
    let Some(entry_node) = facts.view.index_of(&entry) else {
        return Ok(None);
    };
    if entry_node == handler_node {
        return Ok(None);
    }
    let reachable = reachable_from(facts, entry_node)?;
    if reachable.contains(&handler_node) {
        return Ok(None);
    }
    for block in facts.canonical.blocks() {
        facts.charge(block.id().bci())?;
        if !block.id().path().is_empty() {
            return Ok(None);
        }
        let Some(node) = facts.view.index_of(block.id()) else {
            return Ok(None);
        };
        if (node == handler_node) == reachable.contains(&node) {
            return Ok(None);
        }
    }
    if !throw_sites_retained(facts)? {
        return Ok(None);
    }
    let mut elided = Vec::new();
    for instruction in facts.in_block(&handler) {
        facts.charge(instruction.bci())?;
        elided.push(instruction.bci());
    }
    if elided.is_empty() {
        return Ok(None);
    }
    let mut normal_bcis = Vec::new();
    let mut transfers = Vec::new();
    for block in facts.canonical.blocks() {
        let id = block.id().clone();
        let Some(node) = facts.view.index_of(&id) else {
            return Ok(None);
        };
        if node == handler_node {
            continue;
        }
        let successors = facts.view.successor_ids(&id);
        for instruction in facts.in_block(&id) {
            let bci = instruction.bci();
            facts.charge(bci)?;
            normal_bcis.push(bci);
            if !matches!(facts.op(bci), Some(Operation::Transfer)) {
                continue;
            }
            let [to] = successors.as_slice() else {
                return Ok(None);
            };
            transfers.push(NormalTransfer {
                bci,
                from: id.clone(),
                to: to.clone(),
            });
        }
    }
    let end = *facts.order.last().expect("the empty body already returned");
    facts.charge(end)?;
    poll(facts.budget, Some(end))?;
    Ok(Some(DeadLoopTransferHandler {
        handler,
        elided,
        normal_bcis,
        transfers,
    }))
}

fn one_handler(facts: &mut Facts<'_>) -> Result<Option<CanonicalBlockId>, StopReason> {
    let mut handler = None;
    for row in facts.handlers {
        facts.charge(row.start_bci)?;
        if row.catch_type_index.is_some() {
            return Ok(None);
        }
        let Some(canon) = facts
            .canonical
            .handler_rows()
            .iter()
            .find(|entry| entry.ordinal() == row.ordinal)
        else {
            return Ok(None);
        };
        facts.charge(row.handler_bci)?;
        if canon.handler_bci() != row.handler_bci || canon.catch_type_index().is_some() {
            return Ok(None);
        }
        let Some(block) = canon.handler().cloned() else {
            return Ok(None);
        };
        if !block.path().is_empty() || block.bci() != row.handler_bci {
            return Ok(None);
        }
        if handler.get_or_insert_with(|| block.clone()) != &block {
            return Ok(None);
        }
    }
    Ok(handler)
}

fn reachable_from(facts: &mut Facts<'_>, entry: usize) -> Result<BTreeSet<usize>, StopReason> {
    let mut seen = BTreeSet::new();
    let mut work = vec![entry];
    while let Some(node) = work.pop() {
        if !seen.insert(node) {
            continue;
        }
        let Some(id) = facts.view.id_of(node) else {
            return Ok(BTreeSet::new());
        };
        facts.charge(id.bci())?;
        work.extend(facts.view.successors(node));
    }
    Ok(seen)
}

fn throw_sites_retained(facts: &mut Facts<'_>) -> Result<bool, StopReason> {
    let mut sites = BTreeMap::<(u32, CanonicalBlockId), Vec<u32>>::new();
    for site in facts.canonical.throw_sites() {
        facts.charge(site.bci())?;
        if sites
            .insert((site.bci(), site.block().clone()), site.handlers().to_vec())
            .is_some()
        {
            return Ok(false);
        }
    }
    let mut throwing = 0usize;
    for effect in facts.ssa.effects().instructions() {
        facts.charge(effect.bci())?;
        if !effect.may_throw() {
            continue;
        }
        throwing += 1;
        let Some(handlers) = sites.get(&(effect.bci(), effect.block().clone())) else {
            return Ok(false);
        };
        if handlers.as_slice() != effect.handlers() || !handlers.is_empty() {
            return Ok(false);
        }
    }
    Ok(sites.len() == throwing)
}
