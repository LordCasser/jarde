//! The per-candidate consolidation of the facts a recovered [`Region`] tree states (A4.1).
//!
//! [`RegionSummary`] is a **derived view**, not a second ownership ledger. Its owned set is
//! [`Region::blocks`]' own folded semantics, its boundaries are the continuation fields the
//! variants already carry (`If`'s join, `Loop`'s exit, `Guard`'s plan, `SwitchBreak`'s join), and
//! the method-level account stays the walk's own enforced check ([`super::overlapping_owner`] plus
//! the uncovered-blocks closure of [`super::recover`]). The view is computed and then *proved*
//! against the canonical CFG/SSA the same run produced: the proof's failures come back as
//! [`RegionSummaryMismatch`] values, and the recovery publishes them as a whole-body refusal
//! ([`super::FallbackReason::SummaryAccountMismatch`]) — a tree whose own account contradicts the
//! graph of its run may not be presented as that run's Java. The composition contracts of the next
//! increments consume the view; the sweeps in [`super::summary_corpus_tests`] pin the proof over
//! the fixture corpus and the fixed real package.

use jarde_jvm::method_ir::{
    CanonicalBlockId, CanonicalCfg, CanonicalEdge, CanonicalEdgeKind, Definition, PhiInput, Slot,
    SsaTable, ValueId,
};
use jarde_reader::budget::{Budget, CountedBudgetDimension};

use crate::decode::Operations;
use crate::facts::Operation;
use crate::stop::{StopReason, charge, poll};

pub(crate) use super::composition::RegionTransfer;

pub(crate) use super::composition::RegionTransferKind;

use super::{LoopForm, Region};

#[cfg(test)]
use super::Recovered;

use std::collections::BTreeSet;

/// What one candidate region consolidates, as its tree states it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegionSummary {
    /// The blocks the candidate claims, in the order the method runs them — exactly
    /// [`Region::blocks`]' own semantics, aliases folded the way the completed tree is checked.
    pub(crate) owned: Vec<CanonicalBlockId>,
    /// Where control enters the candidate: the first owned block. `None` for a pure-edge
    /// candidate (`LoopBreak`/`LoopContinue`/`SwitchBreak`) or an empty run.
    pub(crate) entry: Option<CanonicalBlockId>,
    /// The normal continuations the candidate's own variant states — an `if`'s or switch's join,
    /// a loop's exit, a guard's plan join. The per-edge handoff between sibling candidates is
    /// composition, which the next increments own; this is the boundary the tree itself names.
    pub(crate) exits: Vec<CanonicalBlockId>,
    /// Every structure transfer the subtree holds, with the destination its edge names.
    pub(crate) transfers: Vec<RegionTransfer>,
    /// Every owned block whose last instruction leaves the method or raises, in method order.
    pub(crate) terminals: Vec<RegionTerminal>,
    /// Every exception clause the subtree binds, in binding order: a `try`'s clauses in
    /// exception-table order, a guard's own whole-statement clause.
    pub(crate) exceptions: Vec<RegionExceptionBoundary>,
    /// What the SSA states at the candidate's own boundary.
    pub(crate) boundary: RegionBoundaryValues,
    /// The effects the candidate's own presentation performs implicitly, as its variant states
    /// them.
    pub(crate) effects: RegionEffects,
}

/// One terminal block and how it leaves the method.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegionTerminal {
    pub(crate) block: CanonicalBlockId,
    pub(crate) kind: RegionTerminalKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RegionTerminalKind {
    /// The block's last instruction is a `return`: the method exits here.
    Return,
    /// The block's last instruction is an `athrow`: control raises here.
    Throw,
}

/// One exception clause the tree binds, as its own statement records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegionExceptionBoundary {
    /// The canonical block the clause's handler entry is.
    pub(crate) handler: CanonicalBlockId,
    /// The types the clause names, or the proved single catch-all.
    pub(crate) types: crate::guard::CatchTypes,
    /// The slot the handler's first instruction stores the caught exception into.
    pub(crate) parameter: u16,
}

/// The SSA facts at one candidate's boundary, read from the same run's table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegionBoundaryValues {
    /// The bindings control arrives at the entry block with — the declarations that must exist
    /// when the candidate begins.
    pub(crate) entry: Vec<(Slot, ValueId)>,
    /// Per stated exit target: what the target is entered with, and the entry phis that merge
    /// the boundary's edges.
    pub(crate) exits: Vec<RegionExitValues>,
}

/// The SSA state at one stated exit target, outside the candidate's ownership.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegionExitValues {
    pub(crate) target: CanonicalBlockId,
    /// The bindings control arrives at the target with.
    pub(crate) arrival: Vec<(Slot, ValueId)>,
    /// The target's entry phis: the merges this boundary performs, one operand per participating
    /// predecessor — the copies the boundary's edges must hand over.
    pub(crate) merges: Vec<RegionPhiMerge>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegionPhiMerge {
    pub(crate) slot: Slot,
    pub(crate) value: ValueId,
    pub(crate) inputs: Vec<PhiInput>,
}

/// The effects the candidate's own presentation performs implicitly, as its variant states them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegionEffects {
    /// The physical cleanup a guard's source construct replaced: the statement performs these
    /// instructions' effects (the closes, the monitor exit) by being what it is.
    pub(crate) elided_cleanup_bcis: Vec<u32>,
    /// The transfers the structure itself represents instead of a statement (a loop's gateways).
    pub(crate) gateway_origin_bcis: Vec<u32>,
}

/// One way the derived view failed to match the canonical CFG/SSA or the walk's own accounts.
///
/// How one completed tree's own account disagrees with the canonical CFG/SSA of the same run.
///
/// Every variant is a fact about the tree the recovery was about to publish, so the recovery
/// publishes none of it: the mismatches become a whole-body refusal
/// ([`super::FallbackReason::SummaryAccountMismatch`]) whose BCIs are these values' own. The
/// sweeps in [`super::summary_corpus_tests`] pin the empty list over whole corpora.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RegionSummaryMismatch {
    /// One candidate's `owned` names the same physical block twice.
    DuplicateOwned { block: CanonicalBlockId },
    /// Two top-level candidates claim one physical block.
    OverlappingOwned { block: CanonicalBlockId },
    /// A live canonical block no candidate owns.
    MissingOwnership { block: CanonicalBlockId },
    /// The walk's claim record names an index no candidate owns.
    ClaimedOutsideOwned { index: usize },
    /// The candidate owner counts disagree with the derived owned sets.
    OwnerCountsDisagree,
    /// A stated exit is not a live canonical block.
    ExitNotLive { exit: CanonicalBlockId },
    /// A stated exit is inside the candidate's own ownership.
    ExitOwnedByCandidate { exit: CanonicalBlockId },
    /// No owned block transfers normally to the stated exit.
    ExitUnreached { exit: CanonicalBlockId },
    /// The transfer's source instruction is not the origin of exactly one owned block.
    TransferSourceUnresolved { source_bci: u32 },
    /// No normal edge leaves the transfer's source block.
    TransferEdgeMissing { source_bci: u32 },
    /// The transfer names a loop the tree does not hold.
    TransferLoopMissing { loop_header: CanonicalBlockId },
    /// The transfer's stated destination is not among its source block's normal successors.
    TransferDestinationMissing {
        source_bci: u32,
        destination: CanonicalBlockId,
    },
    /// A terminal block's outgoing edges contradict how it leaves: a `return` or a raise whose
    /// edges are not exception edges.
    ///
    /// Neither a `return` nor an `athrow` can itself raise, so no *normal* edge may leave the
    /// block. An exception edge still can: the block's last instruction ends it, but the block
    /// stands for a contiguous run of instructions whose earlier members may throw, so a `return`
    /// inside a protected range owns exactly the handler edge those instructions take
    /// (`TestBreakInLoop5.test`'s `lreturn` at BCI 123 in the range `[0, 123)`).
    TerminalLeavesUnexpectedly { block: CanonicalBlockId },
    /// A variant-stated return block the terminals do not record as a return.
    StatedReturnUnrecorded { block: CanonicalBlockId },
    /// The canonical table does not state the clause's rows as the boundary records them.
    ///
    /// The clause covers the rows reaching its handler whose protected ranges touch the
    /// candidate's own blocks — one handler legitimately serves several rows (a range split at a
    /// loop's back-edge, a fragmented catch, a range the walk quoted) — and their catch-type set
    /// must be exactly the clause's own.
    ExceptionRowsMismatch { handler: CanonicalBlockId },
    /// The clauses are not in exception-table order.
    ///
    /// The JVM dispatches in table order, so that is the order the text must write and the order a
    /// combination decision must keep when it matches a clause against the row owning it. Each
    /// clause's rows still match one-for-one in a reordered view, which is why the row agreement
    /// above cannot catch it: the order has to be proved on its own.
    ExceptionClauseOrderMismatch { handler: CanonicalBlockId },
    /// A throw site's exception-table protection or dispatch handler disagrees with an admitted
    /// closed ordinary named `try`'s lexical protected body and ordered clauses (A4.2).
    ///
    /// The admitted dispatch ([`super::Region::Try`]'s `named_dispatch`) makes the statement the
    /// one owner of its lexical body's protection: every throw of a body block must sit inside the
    /// physical range, dispatch through exactly the statement's ordered rows — as a contiguous
    /// once-each subsequence where a nested exception region protects it first — and hold the
    /// canonical exception edge to every clause its rows name. A throw outside the body that the
    /// range or the rows still reach is the same disagreement from the other side.
    ThrowSiteProtectionMismatch { block: CanonicalBlockId, bci: u32 },
    /// The target's arrival state does not name the boundary's recorded merge.
    MergeArrivalMismatch { block: CanonicalBlockId, slot: Slot },
    /// Along one normal edge, the successor's entry state disagrees with the predecessor's exit
    /// state for a slot neither merges.
    BoundaryEdgeDisagreement {
        from: CanonicalBlockId,
        to: CanonicalBlockId,
        slot: Slot,
    },
    /// One edge's outgoing value is not among the merge operands of the target it enters.
    MergeOperandMissing {
        to: CanonicalBlockId,
        slot: Slot,
        value: ValueId,
    },
    /// An effect the presentation performs implicitly is not an instruction of an owned block.
    EffectBciUnowned { bci: u32 },
}

impl RegionSummary {
    /// Derive one candidate's summary from its tree, the SSA and the decode of the same run.
    pub(crate) fn derive(
        region: &Region,
        ssa: &SsaTable,
        operations: &Operations,
        budget: &mut Budget,
    ) -> Result<Self, StopReason> {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        let owned: Vec<CanonicalBlockId> = region.blocks().into_iter().cloned().collect();
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(owned.len()).unwrap_or(u64::MAX),
            owned.first().map(|block| block.bci()),
        )?;

        let mut transfers = Vec::new();
        collect_transfers(region, &mut transfers);
        let mut exceptions = Vec::new();
        collect_exceptions(region, &mut exceptions);
        let mut gateway_origin_bcis = Vec::new();
        collect_gateway_origins(region, &mut gateway_origin_bcis);
        let mut elided_cleanup_bcis = Vec::new();
        region.elided_cleanup_bcis(&mut elided_cleanup_bcis);

        let mut terminals = Vec::new();
        for block in &owned {
            poll(budget, Some(block.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(block.bci()),
            )?;
            let names = ssa
                .block(block)
                .expect("an owned block is live and has SSA names");
            let Some(last) = names.instructions().last() else {
                continue;
            };
            let kind = match operations.get(last.bci()) {
                Some(Operation::Return) => RegionTerminalKind::Return,
                Some(Operation::Throw) => RegionTerminalKind::Throw,
                _ => continue,
            };
            terminals.push(RegionTerminal {
                block: block.clone(),
                kind,
            });
        }

        let exits = stated_exits(region);
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(exits.len()).unwrap_or(u64::MAX),
            exits.first().map(|exit| exit.bci()),
        )?;
        // Where control enters: the variant's own entry fact — a loop's header — or the first
        // block the run reaches. The listing order is not the answer for a do-while: when the
        // body owns its header, the latch test is listed before the body's blocks.
        let entry = match region {
            Region::Loop { header, .. } => Some(header.clone()),
            Region::EntrySplitLoop { entry, .. } => Some(entry.clone()),
            _ => owned.first().cloned(),
        };
        let boundary = RegionBoundaryValues {
            entry: entry
                .as_ref()
                .map(|block| {
                    ssa.block(block)
                        .expect("the entry is live and has SSA names")
                        .entry()
                        .to_vec()
                })
                .unwrap_or_default(),
            exits: exits
                .iter()
                .map(|target| exit_values(target, ssa))
                .collect(),
        };
        Ok(Self {
            owned,
            entry,
            exits,
            transfers,
            terminals,
            exceptions,
            boundary,
            effects: RegionEffects {
                elided_cleanup_bcis,
                gateway_origin_bcis,
            },
        })
    }
}

/// Derive the view of every top-level candidate of one completed walk, in method order.
///
/// This is the production entry the composition contracts read ([`super::Recovered::summaries`]).
/// It derives from the tree the walk published and from the SSA/decode of the same run; it
/// decides nothing and refuses nothing, so a candidate the walk kept stays exactly as walked.
pub(crate) fn summaries_of(
    regions: &[Region],
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<Vec<RegionSummary>, StopReason> {
    let mut summaries = Vec::with_capacity(regions.len());
    for region in regions {
        poll(budget, None)?;
        summaries.push(RegionSummary::derive(region, ssa, operations, budget)?);
    }
    Ok(summaries)
}

/// The block account a trial walk published, as the composition contracts read it (S4-5.2): the
/// union of the per-candidate owned sets. `None` names a candidate tree that claims one block
/// twice — siblings of one body never overlap, so a doubled block is a tree that cannot jointly
/// describe its own body and the composition refuses it instead of publishing the claim.
pub(crate) fn composed_account(summaries: &[RegionSummary]) -> Option<BTreeSet<&CanonicalBlockId>> {
    let mut account = BTreeSet::new();
    for summary in summaries {
        for block in &summary.owned {
            if !account.insert(block) {
                return None;
            }
        }
    }
    Some(account)
}

/// The normal continuation targets the candidate's own variant states.
fn stated_exits(region: &Region) -> Vec<CanonicalBlockId> {
    match region {
        Region::If { join, .. } | Region::CompoundIf { join, .. } => join.iter().cloned().collect(),
        Region::SharedTailEarlyReturn { join, .. } => vec![join.clone()],
        Region::Switch { join, .. } | Region::StringSwitch { join, .. } => {
            join.iter().cloned().collect()
        }
        Region::Loop { exit, .. } => exit.iter().cloned().collect(),
        Region::Guard { plan, .. } => plan.join().cloned().into_iter().collect(),
        // A sequence's and a try's normal continuation is their lexical successor, a straight
        // run's is the structure that ends it, a value graph's boundary is its own consumer
        // block, and a fallback quotes — none of these names a target block of its own. An
        // entry-split loop's `exit` is the fifth physical block the variant itself owns, not a
        // continuation a parent has to reach: naming it here would make the exit proof refuse
        // the variant's own claim.
        Region::Sequence { .. }
        | Region::Straight { .. }
        | Region::ShortCircuitValue { .. }
        | Region::TwoExitReturn { .. }
        | Region::LoopBreak { .. }
        | Region::LoopContinue { .. }
        | Region::SwitchBreak { .. }
        | Region::GuardedTypeSwitch { .. }
        | Region::EntrySplitLoop { .. }
        | Region::Fallback { .. }
        | Region::Try { .. } => Vec::new(),
    }
}

fn exit_values(target: &CanonicalBlockId, ssa: &SsaTable) -> RegionExitValues {
    let names = ssa
        .block(target)
        .expect("a stated exit is a live block and has SSA names");
    RegionExitValues {
        target: target.clone(),
        arrival: names.entry().to_vec(),
        merges: ssa
            .phis()
            .iter()
            .filter(|phi| phi.block() == target)
            .map(|phi| RegionPhiMerge {
                slot: phi.slot(),
                value: phi.value(),
                inputs: phi.inputs().to_vec(),
            })
            .collect(),
    }
}

/// Every region the tree holds under this one, in method order.
fn for_each_child<'a>(region: &'a Region, visit: &mut impl FnMut(&'a Region)) {
    for child in region.composed_children() {
        visit(child);
    }
}

fn collect_transfers(region: &Region, out: &mut Vec<RegionTransfer>) {
    if let Some(transfer) = region.transfer_leaf() {
        out.push(transfer);
    }
    for_each_child(region, &mut |child| collect_transfers(child, out));
}

fn collect_exceptions(region: &Region, out: &mut Vec<RegionExceptionBoundary>) {
    // The clauses, in exception-table order; the walk presents them in the table's own order and a
    // guard's whole-statement clause is the plan's one record. Both are read once, here, from the
    // owner of that reading ([`Region::exception_clauses`]).
    for clause in region.exception_clauses() {
        out.push(RegionExceptionBoundary {
            handler: clause.handler,
            types: clause.types,
            parameter: clause.parameter,
        });
    }
    for_each_child(region, &mut |child| collect_exceptions(child, out));
}

fn collect_gateway_origins(region: &Region, out: &mut Vec<u32>) {
    if let Region::Loop {
        gateway_origins, ..
    } = region
    {
        out.extend(gateway_origins.iter().copied());
    }
    for_each_child(region, &mut |child| collect_gateway_origins(child, out));
}

/// Every loop the tree holds, outermost first.
fn collect_loops<'a>(region: &'a Region, out: &mut Vec<&'a Region>) {
    if matches!(region, Region::Loop { .. }) {
        out.push(region);
    }
    for_each_child(region, &mut |child| collect_loops(child, out));
}

/// Every return block a variant states itself (`TwoExitReturn`'s two exits).
fn collect_stated_returns(region: &Region, out: &mut Vec<CanonicalBlockId>) {
    if let Region::TwoExitReturn {
        true_return,
        false_return,
        ..
    } = region
    {
        out.push(true_return.clone());
        out.push(false_return.clone());
    }
    for_each_child(region, &mut |child| collect_stated_returns(child, out));
}

/// The value a state names, followed to the end of its replacement chain: a phi the pass removed
/// as trivial names the merge it stood for through its own `replaced_by`.
fn resolved(ssa: &SsaTable, value: ValueId) -> ValueId {
    let mut current = value;
    while let Some(next) = ssa.value(current).replaced_by() {
        current = next;
    }
    current
}

/// Whether one canonical block's physical span holds an instruction: a block stands for the
/// contiguous original runs from its own start to its end, so a terminal transfer or an elided
/// close at a mid-block BCI belongs to exactly the block whose span covers it.
fn block_holds(canonical: &CanonicalCfg, id: &CanonicalBlockId, bci: u32) -> bool {
    canonical
        .blocks()
        .iter()
        .find(|entry| entry.id() == id)
        .is_some_and(|entry| entry.id().bci() <= bci && bci < entry.end_bci())
}

/// Prove the whole method's derived view against the canonical CFG/SSA and the walk's own
/// accounts. An empty mismatch list is the A4.1 proof: no missing or overlapping ownership, every
/// stated exit reached from inside its candidate, every transfer's destination resolved and
/// edged, every boundary's rows and SSA handoffs consistent.
///
/// The summaries are the ones [`summaries_of`] already derived for the same regions — the proof
/// re-derives nothing. [`reconcile_method_summaries`] is the sweeps' wrapper that derives first.
pub(crate) fn reconcile_account(
    regions: &[Region],
    summaries: &[RegionSummary],
    claimed: &BTreeSet<usize>,
    canonical: &CanonicalCfg,
    edge_index: &super::CanonicalEdgeIndex<'_>,
    ssa: &SsaTable,
    budget: &mut Budget,
) -> Result<Vec<RegionSummaryMismatch>, StopReason> {
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(canonical.edges().len()).unwrap_or(u64::MAX),
        None,
    )?;
    let mut mismatches = Vec::new();

    reconcile_ownership(
        regions,
        claimed,
        canonical,
        summaries,
        budget,
        &mut mismatches,
    )?;
    reconcile_exits(regions, canonical, edge_index, summaries, &mut mismatches);
    reconcile_transfers(regions, canonical, edge_index, summaries, &mut mismatches);
    reconcile_terminals(edge_index, summaries, &mut mismatches);
    reconcile_stated_returns(summaries, regions, &mut mismatches);
    reconcile_exceptions(canonical, summaries, &mut mismatches);
    reconcile_exception_order(canonical, regions, &mut mismatches);
    reconcile_named_try_dispatch(canonical, edge_index, regions, budget, &mut mismatches)?;
    reconcile_boundary_edges(canonical, ssa, summaries, &mut mismatches);
    reconcile_effects(canonical, summaries, &mut mismatches);
    Ok(mismatches)
}

/// Derive every top-level candidate's summary, then prove the whole method's view: the sweeps'
/// convenience over a completed [`Recovered`].
#[cfg(test)]
pub(crate) fn reconcile_method_summaries(
    recovered: &Recovered,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<Vec<RegionSummaryMismatch>, StopReason> {
    let edge_index = super::CanonicalEdgeIndex::from_canonical(canonical);
    reconcile_method_summaries_with_index(
        recovered,
        canonical,
        ssa,
        operations,
        &edge_index,
        budget,
    )
}

#[cfg(test)]
pub(crate) fn reconcile_method_summaries_with_index(
    recovered: &Recovered,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    edge_index: &super::CanonicalEdgeIndex<'_>,
    budget: &mut Budget,
) -> Result<Vec<RegionSummaryMismatch>, StopReason> {
    let summaries = summaries_of(&recovered.regions, ssa, operations, budget)?;
    reconcile_account(
        &recovered.regions,
        &summaries,
        &recovered.claimed,
        canonical,
        edge_index,
        ssa,
        budget,
    )
}

/// The BCIs the mismatches name, ascending and deduplicated: the whole-body refusal's own
/// coordinates. An [`OwnerCountsDisagree`] names none — its fact is a count, not a place.
impl RegionSummaryMismatch {
    pub(crate) fn bcis(&self) -> Vec<u32> {
        match self {
            Self::DuplicateOwned { block }
            | Self::OverlappingOwned { block }
            | Self::MissingOwnership { block }
            | Self::ExitNotLive { exit: block }
            | Self::ExitOwnedByCandidate { exit: block }
            | Self::ExitUnreached { exit: block }
            | Self::TerminalLeavesUnexpectedly { block }
            | Self::StatedReturnUnrecorded { block }
            | Self::ExceptionRowsMismatch { handler: block }
            | Self::ExceptionClauseOrderMismatch { handler: block } => vec![block.bci()],
            Self::ThrowSiteProtectionMismatch { bci, .. } => vec![*bci],
            Self::ClaimedOutsideOwned { .. } => {
                // The record states a block index, not a BCI, and the pair it usually fires
                // with (`MissingOwnership`) names the block itself.
                Vec::new()
            }
            Self::OwnerCountsDisagree => Vec::new(),
            Self::TransferSourceUnresolved { source_bci }
            | Self::TransferEdgeMissing { source_bci }
            | Self::EffectBciUnowned { bci: source_bci } => vec![*source_bci],
            Self::TransferLoopMissing { loop_header } => vec![loop_header.bci()],
            Self::TransferDestinationMissing {
                source_bci,
                destination,
            } => vec![*source_bci, destination.bci()],
            Self::MergeArrivalMismatch { block, .. }
            | Self::BoundaryEdgeDisagreement { from: block, .. }
            | Self::MergeOperandMissing { to: block, .. } => vec![block.bci()],
        }
    }
}

/// The ownership proof: each candidate's owned set is duplicate-free, the candidates partition the
/// live canonical blocks exactly, the walk's claim record names only owned blocks, and the
/// candidate owner counts agree where the candidate collector applies. This re-derives the
/// enforced check ([`super::overlapping_owner`] and the uncovered closure) as an A4.1 fact; it
/// replaces no enforced check.
fn reconcile_ownership(
    regions: &[Region],
    claimed: &BTreeSet<usize>,
    canonical: &CanonicalCfg,
    summaries: &[RegionSummary],
    budget: &mut Budget,
    mismatches: &mut Vec<RegionSummaryMismatch>,
) -> Result<(), StopReason> {
    let mut union = BTreeSet::new();
    for summary in summaries {
        let mut owned = BTreeSet::new();
        for block in &summary.owned {
            if !owned.insert(block) {
                mismatches.push(RegionSummaryMismatch::DuplicateOwned {
                    block: block.clone(),
                });
            }
            if !union.insert(block) {
                mismatches.push(RegionSummaryMismatch::OverlappingOwned {
                    block: block.clone(),
                });
            }
        }
    }
    for block in canonical
        .blocks()
        .iter()
        .map(|block| block.id())
        .filter(|id| !canonical.unreachable().contains(id))
    {
        if !union.contains(block) {
            mismatches.push(RegionSummaryMismatch::MissingOwnership {
                block: block.clone(),
            });
        }
    }
    for index in claimed {
        let Some(block) = canonical.blocks().get(*index) else {
            mismatches.push(RegionSummaryMismatch::ClaimedOutsideOwned { index: *index });
            continue;
        };
        if !union.contains(block.id()) {
            mismatches.push(RegionSummaryMismatch::ClaimedOutsideOwned { index: *index });
        }
    }
    // The candidate collector's own rule (`candidate_region_owner_counts`): where it applies, its
    // counts must agree with the derived sets. A tree holding a guard or a fallback has no
    // candidate inventory — `Region::blocks` is the single ownership rule there.
    // The inventory is billed as analysis steps, never as IR items: the gate reads the tree the
    // walk already built, and a recovery whose IR budget ran out still completes with its quoted
    // prefix -- the end-of-run checks all bill this way.
    if let Some(counts) = super::candidate_region_owner_counts(regions, budget, true, false)?
        && (counts.values().any(|count| *count != 1)
            || counts.len() != union.len()
            || !counts.keys().all(|block| union.contains(block)))
    {
        mismatches.push(RegionSummaryMismatch::OwnerCountsDisagree);
    }
    Ok(())
}

/// Whether the candidate's subtree holds a quote. A quoting candidate does not state its own
/// edges — the quoted bytecode names them — so the direct-edge demand on its stated exits is
/// the fully structured candidates' proof, not theirs.
fn contains_fallback(region: &Region) -> bool {
    if matches!(region, Region::Fallback { .. }) {
        return true;
    }
    region
        .composed_children()
        .into_iter()
        .any(contains_fallback)
}

fn reconcile_exits(
    regions: &[Region],
    canonical: &CanonicalCfg,
    edge_index: &super::CanonicalEdgeIndex<'_>,
    summaries: &[RegionSummary],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    let live: BTreeSet<&CanonicalBlockId> = canonical
        .blocks()
        .iter()
        .map(|block| block.id())
        .filter(|id| !canonical.unreachable().contains(id))
        .collect();
    for (region, summary) in regions.iter().zip(summaries) {
        let partial = contains_fallback(region);
        for exit in &summary.exits {
            if !live.contains(exit) {
                mismatches.push(RegionSummaryMismatch::ExitNotLive { exit: exit.clone() });
                continue;
            }
            if summary.owned.contains(exit) {
                mismatches.push(RegionSummaryMismatch::ExitOwnedByCandidate { exit: exit.clone() });
            }
            if partial {
                continue;
            }
            let reached = edge_index.incoming(exit).any(|edge| {
                edge.kind() == CanonicalEdgeKind::Normal && summary.owned.contains(edge.from())
            });
            if !reached {
                mismatches.push(RegionSummaryMismatch::ExitUnreached { exit: exit.clone() });
            }
        }
    }
}

fn reconcile_transfers(
    regions: &[Region],
    canonical: &CanonicalCfg,
    edge_index: &super::CanonicalEdgeIndex<'_>,
    summaries: &[RegionSummary],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    let mut loops = Vec::new();
    for region in regions {
        collect_loops(region, &mut loops);
    }
    let loop_headers: BTreeSet<&CanonicalBlockId> = loops
        .iter()
        .filter_map(|region| match region {
            Region::Loop { header, .. } => Some(header),
            _ => None,
        })
        .collect();
    // The blocks the method's account holds, across every candidate: a hidden transfer's source
    // instruction is anchored where the transfer states it, and a sibling's shared block can be
    // that anchor — the shared latch a continue jumps through, the exit block a loop's structure
    // stands for. What has to hold is that the account covers the BCI at all, and that the
    // transfer's destination is a normal successor of the instruction the transfer names. Clones
    // of one body are isomorphic, so the union of the holding blocks' successors is the one
    // edge set the BCI's instruction has.
    let owned_anywhere: Vec<&CanonicalBlockId> = summaries
        .iter()
        .flat_map(|summary| summary.owned.iter())
        .collect();
    for summary in summaries {
        for transfer in &summary.transfers {
            let holders: Vec<&CanonicalBlockId> = owned_anywhere
                .iter()
                .copied()
                .filter(|block| block_holds(canonical, block, transfer.source_bci))
                .collect();
            if holders.is_empty() {
                mismatches.push(RegionSummaryMismatch::TransferSourceUnresolved {
                    source_bci: transfer.source_bci,
                });
                continue;
            }
            let successors: BTreeSet<&CanonicalBlockId> = holders
                .iter()
                .flat_map(|source| {
                    edge_index
                        .outgoing(source)
                        .iter()
                        .filter(|edge| edge.kind() == CanonicalEdgeKind::Normal)
                })
                .map(|edge| edge.to())
                .collect();
            if successors.is_empty() {
                mismatches.push(RegionSummaryMismatch::TransferEdgeMissing {
                    source_bci: transfer.source_bci,
                });
                continue;
            }
            let named_loop = |header: &CanonicalBlockId| {
                loops.iter().copied().find(
                    |region| matches!(region, Region::Loop { header: own, .. } if own == header),
                )
            };
            match &transfer.kind {
                RegionTransferKind::SwitchBreak { join, .. } => {
                    if !successors.contains(&join) {
                        mismatches.push(RegionSummaryMismatch::TransferDestinationMissing {
                            source_bci: transfer.source_bci,
                            destination: join.clone(),
                        });
                    }
                }
                RegionTransferKind::Break { loop_header } => {
                    if !loop_headers.contains(loop_header) {
                        mismatches.push(RegionSummaryMismatch::TransferLoopMissing {
                            loop_header: loop_header.clone(),
                        });
                        continue;
                    }
                    // A break's destination is the named loop's exit when the loop states one;
                    // an endless body's breaks are its exits, which no field names. An exit the
                    // loop states may itself be a gather block — an endless body's exit field
                    // names the first break's own `goto` — so a break that lands beside what the
                    // exit block hands control to leaves the loop exactly the same way.
                    if let Some(Region::Loop {
                        exit: Some(exit), ..
                    }) = named_loop(loop_header)
                    {
                        let lands_with_the_exit = successors.contains(&exit)
                            || edge_index.outgoing(exit).iter().any(|edge| {
                                edge.kind() == CanonicalEdgeKind::Normal
                                    && successors.contains(edge.to())
                            });
                        if !lands_with_the_exit {
                            mismatches.push(RegionSummaryMismatch::TransferDestinationMissing {
                                source_bci: transfer.source_bci,
                                destination: exit.clone(),
                            });
                        }
                    }
                }
                RegionTransferKind::Continue { loop_header } => {
                    if !loop_headers.contains(loop_header) {
                        mismatches.push(RegionSummaryMismatch::TransferLoopMissing {
                            loop_header: loop_header.clone(),
                        });
                        continue;
                    }
                    if let Some(Region::Loop {
                        header,
                        tests,
                        form,
                        for_header,
                        ..
                    }) = named_loop(loop_header)
                    {
                        // The proved continue target: a `for` header's own update when it owns
                        // one, otherwise the latch test of a do-while or the header itself.
                        let destination = for_header
                            .as_ref()
                            .map(|header| &header.update_block)
                            .unwrap_or(match form {
                                LoopForm::DoWhile => &tests[0].0,
                                LoopForm::While | LoopForm::Endless => header,
                            });
                        if !successors.contains(&destination) {
                            mismatches.push(RegionSummaryMismatch::TransferDestinationMissing {
                                source_bci: transfer.source_bci,
                                destination: destination.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
}

fn reconcile_terminals(
    edge_index: &super::CanonicalEdgeIndex<'_>,
    summaries: &[RegionSummary],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    for summary in summaries {
        for terminal in &summary.terminals {
            let contradicts = match terminal.kind {
                // A `return` leaves the method, so nothing may continue *normally* after it. The
                // exception edges an earlier instruction of the same block takes are not a
                // continuation: the block's own span is what those instructions protect.
                RegionTerminalKind::Return | RegionTerminalKind::Throw => edge_index
                    .outgoing(&terminal.block)
                    .iter()
                    .any(|edge| !matches!(edge.kind(), CanonicalEdgeKind::Exception { .. })),
            };
            if contradicts {
                mismatches.push(RegionSummaryMismatch::TerminalLeavesUnexpectedly {
                    block: terminal.block.clone(),
                });
            }
        }
    }
}

fn reconcile_stated_returns(
    summaries: &[RegionSummary],
    regions: &[Region],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    let mut stated = Vec::new();
    for region in regions {
        collect_stated_returns(region, &mut stated);
    }
    for block in stated {
        let recorded = summaries.iter().any(|summary| {
            summary.terminals.iter().any(|terminal| {
                terminal.block == block && terminal.kind == RegionTerminalKind::Return
            })
        });
        if !recorded {
            mismatches.push(RegionSummaryMismatch::StatedReturnUnrecorded {
                block: block.clone(),
            });
        }
    }
}

fn reconcile_exceptions(
    canonical: &CanonicalCfg,
    summaries: &[RegionSummary],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    for summary in summaries {
        for boundary in &summary.exceptions {
            // The rows this clause covers: those reaching its handler whose protected ranges
            // touch the candidate's own blocks. One handler legitimately serves several rows —
            // javac splits a protected range at a loop's back-edge target, a fragmented catch
            // binds segments of one loop, and a range the walk quoted leaves its rows to the
            // quote — so the count is not the fact; the covered rows' type set is. An empty
            // cover is the block-granularity crossing (a range that starts inside a block the
            // walk's try claims, whose blocks the graph's edge statement never names), not a
            // type claim, so only the non-empty cover is held to the clause's own types.
            let covered: Vec<_> = canonical
                .handler_rows()
                .iter()
                .filter(|row| row.handler() == Some(&boundary.handler))
                .filter(|row| {
                    row.protected()
                        .iter()
                        .any(|block| summary.owned.contains(block))
                })
                .collect();
            let rows_match = match &boundary.types {
                crate::guard::CatchTypes::Named(types) => {
                    let row_types: std::collections::BTreeSet<u16> = covered
                        .iter()
                        .filter_map(|row| row.catch_type_index())
                        .collect();
                    let clause_types: std::collections::BTreeSet<u16> =
                        types.iter().copied().collect();
                    row_types.is_empty() || row_types == clause_types
                }
                crate::guard::CatchTypes::ProvenThrowable => {
                    covered.iter().all(|row| row.catch_type_index().is_none())
                }
            };
            if !rows_match {
                mismatches.push(RegionSummaryMismatch::ExceptionRowsMismatch {
                    handler: boundary.handler.clone(),
                });
            }
        }
    }
}

/// The clause-order proof (A4.2): every statement states its clauses in exception-table order.
///
/// The row agreement above matches each clause against the rows reaching its handler one for one,
/// and a reordered clause list still matches: the same rows, the same handlers, the same types. So
/// the order has to be proved on its own. It is the order the JVM dispatches in, which is
/// therefore the order the text must write — and the order a combination decision must preserve
/// when it reads a clause against the row that owns it.
///
/// The order is read from the tree, and the table is what it must agree with. A statement holds at
/// least two clauses for the fact to have content, and a clause whose rows the table does not
/// resolve is the row agreement's business, not this proof's. An admitted closed ordinary named
/// `try` is skipped here: [`reconcile_named_try_dispatch`] performs the strictly stronger
/// ordered-row check on its own rows, and the min-ordinal reading of a multi-catch's interleaved
/// rows would only restate what that proof already reports.
fn reconcile_exception_order(
    canonical: &CanonicalCfg,
    regions: &[Region],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    fn visit(
        region: &Region,
        canonical: &CanonicalCfg,
        mismatches: &mut Vec<RegionSummaryMismatch>,
    ) {
        let clauses = region.exception_clauses();
        let admitted_dispatch = matches!(
            region,
            Region::Try {
                named_dispatch: Some(_),
                ..
            }
        );
        if clauses.len() > 1 && !admitted_dispatch {
            let first_ordinal = |handler: &CanonicalBlockId| {
                canonical
                    .handler_rows()
                    .iter()
                    .filter(|row| row.handler() == Some(handler))
                    .map(|row| row.ordinal())
                    .min()
            };
            let mut previous: Option<u32> = None;
            for clause in &clauses {
                let ordinal = first_ordinal(&clause.handler);
                if let (Some(previous), Some(ordinal)) = (previous, ordinal)
                    && ordinal <= previous
                {
                    mismatches.push(RegionSummaryMismatch::ExceptionClauseOrderMismatch {
                        handler: clause.handler.clone(),
                    });
                }
                if ordinal.is_some() {
                    previous = ordinal;
                }
            }
        }
        for child in region.composed_children() {
            visit(child, canonical, mismatches);
        }
    }
    for region in regions {
        visit(region, canonical, mismatches);
    }
}

/// The blocks a nested exception region inside a protected body protects on its own: a
/// descendant `Try`'s protected range — and, recursively, the `Try`/`Guard` regions its own
/// clauses hold — and a descendant `Guard`'s owned blocks. The ordinary blocks of a clause body
/// are handler code the clause's statement does not protect, so they enter this set only through
/// a nested exception region inside them. A throw of one of these blocks dispatches through the
/// nested region's rows before the enclosing statement's, which is why the inventory below must
/// find the enclosing rows as a once-each subsequence of the site's handlers instead of its
/// exact whole list.
fn collect_nested_exception_blocks(region: &Region, out: &mut BTreeSet<CanonicalBlockId>) {
    match region {
        Region::Try { body, catches, .. } => {
            for block in body.blocks() {
                out.insert(block.clone());
            }
            for clause in catches {
                collect_nested_exception_blocks(clause.body(), out);
            }
        }
        Region::Guard { .. } => {
            for block in region.blocks() {
                out.insert(block.clone());
            }
        }
        _ => {
            for child in region.composed_children() {
                collect_nested_exception_blocks(child, out);
            }
        }
    }
}

/// The per-`Try` throw-site protection proof (A4.2), over the admitted closed ordinary named
/// `try`s ([`super::Region::Try`]'s `named_dispatch`).
///
/// The boundary proofs above read the exception table against each clause's *handler*: one
/// handler legitimately serves rows of several statements, so they cannot tell where one
/// statement's protection ends. The admitted dispatch closes that gap: the statement is the one
/// owner of a physical range, its clauses' rows are the table's own ordinals in order, and its
/// protected body is a region of the tree — so every throw of that lexical body must sit inside
/// the range, dispatch through exactly the statement's ordered rows, and hold the canonical
/// exception edge to every clause its rows name. A throw outside the lexical body that the range
/// or the rows still reach states protection the body does not hold, and refuses the same way.
/// Non-ordinary `Try`s — fragmented, transparent, quoted-gap, synthetic — stay with the boundary
/// proofs, which read their certificates' own facts.
fn reconcile_named_try_dispatch(
    canonical: &CanonicalCfg,
    edge_index: &super::CanonicalEdgeIndex<'_>,
    regions: &[Region],
    budget: &mut Budget,
    mismatches: &mut Vec<RegionSummaryMismatch>,
) -> Result<(), StopReason> {
    fn visit(
        region: &Region,
        has_enclosing_exception_region: bool,
        canonical: &CanonicalCfg,
        edge_index: &super::CanonicalEdgeIndex<'_>,
        budget: &mut Budget,
        mismatches: &mut Vec<RegionSummaryMismatch>,
    ) -> Result<(), StopReason> {
        let Region::Try {
            lead,
            body,
            catches,
            named_dispatch,
            ..
        } = region
        else {
            // A guard's whole statement is one protected shape, so its own children sit under
            // an exception region; every other region inherits the flag it entered with.
            let child_enclosing =
                has_enclosing_exception_region || matches!(region, Region::Guard { .. });
            for child in region.composed_children() {
                visit(
                    child,
                    child_enclosing,
                    canonical,
                    edge_index,
                    budget,
                    mismatches,
                )?;
            }
            return Ok(());
        };
        let Some((range_start, range_end)) = named_dispatch else {
            // The descent below is the same for an admitted and a non-admitted statement; only
            // the per-site proof between here and there is.
            visit(body, true, canonical, edge_index, budget, mismatches)?;
            for clause in catches {
                visit(
                    clause.body(),
                    has_enclosing_exception_region,
                    canonical,
                    edge_index,
                    budget,
                    mismatches,
                )?;
            }
            return Ok(());
        };

        // A. The statement's own ordered rows, and the multi-catch grouping they state: the rows
        // of one clause are consecutive in the table, so an ordinal at or below the rows read so
        // far is either swapped clauses or an interleaved multi-catch — either way the clause
        // order the JVM dispatches in is not the order the tree states.
        let mut ordered_rows: Vec<u32> = Vec::new();
        let mut previous_ordinal: Option<u32> = None;
        for clause in catches {
            let mut out_of_order = false;
            for ordinal in clause.rows() {
                if previous_ordinal.is_some_and(|previous| *ordinal <= previous) {
                    out_of_order = true;
                }
                previous_ordinal =
                    Some(previous_ordinal.map_or(*ordinal, |previous| previous.max(*ordinal)));
                ordered_rows.push(*ordinal);
            }
            if out_of_order {
                mismatches.push(RegionSummaryMismatch::ExceptionClauseOrderMismatch {
                    handler: clause.handler().clone(),
                });
            }
        }
        // The rows name this clause's handler through the types the clause states: one row per
        // named type, and no row the clause does not state.
        for clause in catches {
            let rows_agree = match clause.types() {
                crate::guard::CatchTypes::Named(types) => {
                    types.len() == clause.rows().len()
                        && clause.rows().iter().zip(types.iter()).all(|(ordinal, ty)| {
                            canonical.handler_rows().iter().any(|row| {
                                row.ordinal() == *ordinal
                                    && row.handler() == Some(clause.handler())
                                    && row.catch_type_index() == Some(*ty)
                            })
                        })
                }
                crate::guard::CatchTypes::ProvenThrowable => false,
            };
            if !rows_agree {
                mismatches.push(RegionSummaryMismatch::ExceptionRowsMismatch {
                    handler: clause.handler().clone(),
                });
            }
        }

        // B. The lexical body, strictly from the region tree — never from the physical range:
        // the range is the dispatch the body's throws must state, not the membership itself.
        let body_blocks: BTreeSet<CanonicalBlockId> = body.blocks().into_iter().cloned().collect();
        let mut nested_exception_blocks = BTreeSet::new();
        collect_nested_exception_blocks(body, &mut nested_exception_blocks);
        // The statement's own call path. An admitted statement always states at least one
        // clause, so the clause reading resolves; the body fallback keeps a clause-less tree a
        // clean per-site refusal instead of a panic.
        let try_path = catches
            .first()
            .map(|clause| clause.handler().path())
            .or_else(|| body_blocks.iter().next().map(|block| block.path()))
            .unwrap_or(&[]);

        // C. The throw-site inventory: every throw the body lexically holds, and every throw
        // outside it the range or the rows still reach. Each clause row is the published
        // exception edge from this block, not a second copy of the table.
        for site in canonical.throw_sites() {
            poll(budget, Some(site.bci()))?;
            let in_lexical_body = body_blocks.contains(site.block())
                && !(lead.0 <= site.bci() && site.bci() < lead.1);
            let same_path = site.block().path() == try_path;
            let in_physical_range =
                same_path && *range_start <= site.bci() && site.bci() < *range_end;
            let protected = if in_lexical_body {
                let under_other = has_enclosing_exception_region
                    || nested_exception_blocks.contains(site.block());
                // Check 1: the physical range covers the site. Check 2: the site dispatches
                // through exactly this statement's ordered rows — verbatim where this statement
                // is the innermost protection, as a contiguous once-each subsequence where a
                // nested region's rows run first.
                let mut protected = in_physical_range;
                if protected && !under_other {
                    protected = site.handlers() == ordered_rows.as_slice();
                } else if protected {
                    protected = !ordered_rows.is_empty()
                        && site
                            .handlers()
                            .windows(ordered_rows.len())
                            .any(|window| window == ordered_rows.as_slice())
                        && ordered_rows.iter().all(|ordinal| {
                            site.handlers().iter().filter(|h| h == &ordinal).count() == 1
                        });
                }
                // Check 3: the canonical exception edge each clause's rows state, from this
                // block to this clause's handler.
                for clause in catches {
                    for ordinal in clause.rows() {
                        if !edge_index.has_exception_edge(site.block(), clause.handler(), *ordinal)
                        {
                            protected = false;
                        }
                    }
                }
                protected
            } else {
                // Outside the lexical body, the range or the rows reaching this site states
                // protection the body does not hold.
                !(same_path
                    && (in_physical_range
                        || site
                            .handlers()
                            .iter()
                            .any(|ordinal| ordered_rows.contains(ordinal))))
            };
            if !protected {
                mismatches.push(RegionSummaryMismatch::ThrowSiteProtectionMismatch {
                    block: site.block().clone(),
                    bci: site.bci(),
                });
            }
        }

        // The protected range is the statement's own protection, so its sites sit under the
        // rows the statement binds, whichever reading the proof gave them. A clause body is
        // handler code outside that protection: it inherits the flag this statement entered
        // with, so a nested `try` there keeps the strict exact-dispatch reading unless an
        // outer exception region encloses the whole statement.
        visit(body, true, canonical, edge_index, budget, mismatches)?;
        for clause in catches {
            visit(
                clause.body(),
                has_enclosing_exception_region,
                canonical,
                edge_index,
                budget,
                mismatches,
            )?;
        }
        Ok(())
    }
    for region in regions {
        visit(region, false, canonical, edge_index, budget, mismatches)?;
    }
    Ok(())
}

/// One slot's disagreement along a normal edge, as the boundary proof classifies it.
pub(crate) enum BoundaryDisagreement {
    /// The target's own merge for this slot does not carry the edge's copy among its operands.
    MergeOperandMissing { slot: Slot, value: ValueId },
    /// Along this edge, the successor's entry state disagrees with the predecessor's exit state
    /// for a slot neither merges.
    BoundaryEdgeDisagreement { slot: Slot },
}

/// The first slot where one normal edge's SSA handoff disagrees -- the method-level boundary
/// proof and the composition contracts read the same predicate, so one handoff vocabulary
/// answers both. `None` says every slot the predecessor hands over agrees (an endpoint the
/// entry cannot reach has no SSA names; the live boundary agreement is what these proofs are
/// about).
pub(crate) fn boundary_edge_disagreement(
    ssa: &SsaTable,
    edge: &CanonicalEdge,
) -> Option<BoundaryDisagreement> {
    let (Some(from), Some(to)) = (ssa.block(edge.from()), ssa.block(edge.to())) else {
        return None;
    };
    for (slot, out_value) in from.exit() {
        let Some((_, in_value)) = to.entry().iter().find(|(entry_slot, _)| entry_slot == slot)
        else {
            continue;
        };
        if resolved(ssa, *out_value) == resolved(ssa, *in_value) {
            continue;
        }
        // The target's own merge for this slot: the edge's copy must be one of its operands.
        let merge = to
            .entry()
            .iter()
            .find(|(entry_slot, value)| {
                entry_slot == slot
                    && matches!(
                        ssa.value(*value).def(),
                        Definition::Phi { block, .. } if block == edge.to()
                    )
            })
            .and_then(|(_, value)| {
                ssa.phis()
                    .iter()
                    .find(|phi| phi.block() == edge.to() && phi.value() == *value)
            });
        match merge {
            Some(phi)
                if phi.inputs().iter().any(|input| match input {
                    PhiInput::Value(operand) => {
                        resolved(ssa, *operand) == resolved(ssa, *out_value)
                    }
                    // The edge hands the merge's own value back, which this disagreement
                    // branch cannot be: the arrival would already name it.
                    PhiInput::Itself => false,
                }) => {}
            Some(_) => {
                return Some(BoundaryDisagreement::MergeOperandMissing {
                    slot: *slot,
                    value: *out_value,
                });
            }
            None => return Some(BoundaryDisagreement::BoundaryEdgeDisagreement { slot: *slot }),
        }
    }
    None
}

/// The SSA boundary proof: every merge a stated exit records is what the target's arrival state
/// names, and along every normal edge the successor's entry state is what the predecessor's exit
/// state hands over — the target's own phi naming the merge whose operands carry the edge's copy.
fn reconcile_boundary_edges(
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    summaries: &[RegionSummary],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    for summary in summaries {
        for exit in &summary.boundary.exits {
            for merge in &exit.merges {
                let arrival_names_merge = exit.arrival.iter().any(|(slot, value)| {
                    slot == &merge.slot && resolved(ssa, *value) == resolved(ssa, merge.value)
                });
                if !arrival_names_merge {
                    mismatches.push(RegionSummaryMismatch::MergeArrivalMismatch {
                        block: exit.target.clone(),
                        slot: merge.slot,
                    });
                }
            }
        }
    }
    for edge in canonical.edges() {
        if edge.kind() != CanonicalEdgeKind::Normal {
            continue;
        }
        match boundary_edge_disagreement(ssa, edge) {
            Some(BoundaryDisagreement::MergeOperandMissing { slot, value }) => {
                mismatches.push(RegionSummaryMismatch::MergeOperandMissing {
                    to: edge.to().clone(),
                    slot,
                    value,
                });
            }
            Some(BoundaryDisagreement::BoundaryEdgeDisagreement { slot }) => {
                mismatches.push(RegionSummaryMismatch::BoundaryEdgeDisagreement {
                    from: edge.from().clone(),
                    to: edge.to().clone(),
                    slot,
                });
            }
            None => {}
        }
    }
}

fn reconcile_effects(
    canonical: &CanonicalCfg,
    summaries: &[RegionSummary],
    mismatches: &mut Vec<RegionSummaryMismatch>,
) {
    // Every BCI any candidate names as an implicitly performed effect must be held by the
    // method's account — a phantom instruction names an effect nothing performs. A candidate's
    // own elided cleanup has to sit inside its own blocks: the guard absorbed those instructions
    // from its own span. A gateway origin may sit one block over: the hidden transfer a loop's
    // structure stands for is the `goto` at its exit, and the exit block is the one block the
    // loop states without owning — control leaves the candidate exactly there.
    let owned_anywhere: Vec<&CanonicalBlockId> = summaries
        .iter()
        .flat_map(|summary| summary.owned.iter())
        .collect();
    for summary in summaries {
        for bci in &summary.effects.elided_cleanup_bcis {
            if !summary
                .owned
                .iter()
                .any(|block| block_holds(canonical, block, *bci))
            {
                mismatches.push(RegionSummaryMismatch::EffectBciUnowned { bci: *bci });
            }
        }
        for bci in &summary.effects.gateway_origin_bcis {
            if !owned_anywhere
                .iter()
                .any(|block| block_holds(canonical, block, *bci))
            {
                mismatches.push(RegionSummaryMismatch::EffectBciUnowned { bci: *bci });
            }
        }
    }
}
