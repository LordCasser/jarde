//! Conditional value, intermediate join, short-circuit, and local assignment expression proofs.

use super::*;

/// The result of the bounded precondition check for one conditional value.
///
/// Task 2.1 establishes only that the existing `Region::If` and SSA artifacts state one safe
/// two-arm stack value. The result is deliberately private and is not published or consumed by the
/// builder until the expression work in task 2.2.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ConditionalValueProof {
    pub(crate) branch: CanonicalBlockId,
    pub(crate) branch_bci: u32,
    pub(crate) join: CanonicalBlockId,
    pub(crate) phi: ValueId,
    pub(crate) stack_depth: u32,
    pub(crate) when_true: ValueId,
    pub(crate) when_false: ValueId,
    pub(crate) consumer_bci: u32,
}

/// One physical instruction of the straight value bridge, in execution order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct IntermediateBridgeStep {
    pub(crate) bci: u32,
    pub(crate) reads: Vec<(Slot, ValueId)>,
    pub(crate) writes: Vec<(Slot, ValueId)>,
    pub(crate) operation: Operation,
}

/// Two distinct stack joins connected by one proved, pure integer addition.
/// The child proof owns its two call leaves; the bridge and outer Phi are checked independently.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct IntermediateJoinProof {
    pub(crate) branch_bci: u32,
    pub(crate) child: ConditionalValueProof,
    pub(crate) child_on_true: bool,
    pub(crate) join: CanonicalBlockId,
    pub(crate) phi: ValueId,
    pub(crate) when_true: ValueId,
    pub(crate) when_false: ValueId,
    pub(crate) bridge_terminal: CanonicalBlockId,
    pub(crate) bridge_steps: Vec<IntermediateBridgeStep>,
    pub(crate) consumer_bci: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum IntermediateJoinAttempt {
    NotCandidate,
    Proved(IntermediateJoinProof),
    Refused(&'static str),
}

/// A complete conditional tree whose leaves all feed the same stack Phi.
///
/// The map is keyed by the terminal canonical block of each straight leaf, so Phi input order
/// never becomes branch order. This proof remains private to the recovery layer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ConditionalTreeProof {
    pub(crate) branch_bci: u32,
    pub(crate) join: CanonicalBlockId,
    pub(crate) phi: ValueId,
    pub(crate) leaves: BTreeMap<CanonicalBlockId, ValueId>,
    pub(crate) consumer_bci: u32,
}

/// Why one `Region::If` did not prove a two-arm stack value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConditionalValueRefusal {
    NotIf,
    NoJoin,
    NonStraightArm,
    EmptyOrOverlappingArms,
    BranchEdges,
    IncomingEdges,
    StackPhiCount,
    PhiIdentity,
    PhiInputCount,
    PhiSelfInput,
    InputPredecessor,
    InputOutsideArm,
    ProducerUse,
    PhiUseCount,
    PhiConsumer,
}

/// A proof attempt is data, not a syntax node or a public diagnostic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ConditionalValueAttempt {
    Proved(ConditionalValueProof),
    Refused(ConditionalValueRefusal),
}

/// The one consumer owned by a short-circuit region. This is deliberately
/// separate from the ordinary, disjoint-arm conditional proof and is not an emission plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ShortCircuitConsumer {
    Field(JvmBytes, JvmBytes, JvmBytes),
    InstanceField(JvmBytes, JvmBytes, JvmBytes, ValueId),
    BooleanArray(ValueId, ValueId),
    Return,
    Invoke(CallTarget),
    Local(u16, ValueId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ShortCircuitValueProof {
    pub(crate) test_bcis: Vec<u32>,
    pub(crate) true_producer: ValueId,
    pub(crate) false_producer: ValueId,
    pub(crate) phi: ValueId,
    pub(crate) stack_depth: u32,
    pub(crate) consumer_bci: u32,
    pub(crate) consumer: ShortCircuitConsumer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShortCircuitValueRefusal {
    NotShortCircuit,
    MissingSsa,
    Edges,
    Test,
    TestEffect,
    Producer,
    Phi,
    Consumer,
    Field,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ShortCircuitValueAttempt {
    Proved(ShortCircuitValueProof),
    Refused(ShortCircuitValueRefusal),
}

pub(crate) enum ConditionalValueBuildError {
    Refused(String),
    Stop(StopReason),
}

/// A value renderer can refuse a Java shape, or stop the whole build on its shared budget.
#[derive(Clone)]
pub(crate) enum ValueRenderFailure {
    Refusal(String),
    Stop(StopReason),
}

impl From<String> for ValueRenderFailure {
    fn from(reason: String) -> Self {
        Self::Refusal(reason)
    }
}

impl From<&String> for ValueRenderFailure {
    fn from(reason: &String) -> Self {
        Self::Refusal(reason.clone())
    }
}

impl From<&str> for ValueRenderFailure {
    fn from(reason: &str) -> Self {
        Self::Refusal(reason.to_owned())
    }
}

impl From<&ValueRenderFailure> for ValueRenderFailure {
    fn from(failure: &ValueRenderFailure) -> Self {
        failure.clone()
    }
}

impl From<StopReason> for ValueRenderFailure {
    fn from(stop: StopReason) -> Self {
        Self::Stop(stop)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ConditionalBranchPlan {
    Folded(ValueId),
    SplitReturn(Box<ConditionalReturnSplit>),
    Refused(String, Option<Vec<u32>>),
}

#[derive(Clone, Debug)]
pub(crate) struct ConditionalReturnSplit {
    pub(crate) consumer_bci: u32,
    pub(crate) arms: [Stmt; 2],
    pub(crate) arm_blocks: BTreeSet<CanonicalBlockId>,
}

pub(crate) struct ConditionalValueDraft {
    pub(crate) expression: Expr,
    pub(crate) test: Expr,
    pub(crate) arm_sources: [BTreeSet<u32>; 2],
}

impl From<String> for ConditionalValueBuildError {
    fn from(reason: String) -> Self {
        Self::Refused(reason)
    }
}

impl From<ValueRenderFailure> for ConditionalValueBuildError {
    fn from(failure: ValueRenderFailure) -> Self {
        match failure {
            ValueRenderFailure::Refusal(reason) => Self::Refused(reason),
            ValueRenderFailure::Stop(stop) => Self::Stop(stop),
        }
    }
}

/// Proves one narrow conditional-value shape from the region, canonical edges and published SSA.
///
/// This intentionally accepts only a straight run in each arm. The join must have exactly two
/// normal predecessors, each inside a different arm, and one stack Phi whose two inputs are the
/// values those predecessor blocks hand over. Direct consumers read the Phi once in the join. A
/// carried invocation value also needs a separately proved following conditional and exact
/// same-value stack transfer. Local Phis, loop back edges and exception edges remain outside it.
pub(crate) fn prove_conditional_value(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<ConditionalValueAttempt, StopReason> {
    prove_conditional_value_with_forward(region, canonical, ssa, operations, None, None, budget)
}

pub(crate) fn prove_conditional_value_with_forward(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    forward: Option<(&ConditionalValueProof, &Region)>,
    allowed_exception_row: Option<u32>,
    budget: &mut Budget,
) -> Result<ConditionalValueAttempt, StopReason> {
    let Region::If {
        branch,
        branch_bci,
        then_arm,
        else_arm,
        join: Some(join),
        ..
    } = region
    else {
        return Ok(ConditionalValueAttempt::Refused(
            if matches!(region, Region::If { .. }) {
                ConditionalValueRefusal::NoJoin
            } else {
                ConditionalValueRefusal::NotIf
            },
        ));
    };
    let (
        Region::Straight {
            blocks: then_blocks,
        },
        Region::Straight {
            blocks: else_blocks,
        },
    ) = (then_arm.as_ref(), else_arm.as_ref())
    else {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::NonStraightArm,
        ));
    };
    if then_blocks.is_empty() || else_blocks.is_empty() {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::EmptyOrOverlappingArms,
        ));
    }
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(then_blocks.len().saturating_add(else_blocks.len())).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let then_blocks: BTreeSet<_> = then_blocks.iter().cloned().collect();
    let else_blocks: BTreeSet<_> = else_blocks.iter().cloned().collect();
    if !then_blocks.is_disjoint(&else_blocks) {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::EmptyOrOverlappingArms,
        ));
    }

    // Charge a conservative upper bound before scanning the graph and SSA vectors. The region
    // pass already bounds block count; this proof repeats only bounded table walks and two
    // predecessor lookups.
    let instruction_count = ssa
        .blocks()
        .iter()
        .map(|block| block.instructions().len())
        .sum::<usize>();
    let scan_items = canonical
        .edges()
        .len()
        .saturating_mul(2)
        .saturating_add(ssa.phis().len())
        .saturating_add(ssa.blocks().len().saturating_mul(5))
        .saturating_add(instruction_count)
        .saturating_add(then_blocks.len())
        .saturating_add(else_blocks.len());
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(scan_items).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let mut branch_targets = Vec::new();
    let mut incoming = Vec::new();
    let Some((_, taken_target)) = operations.get(*branch_bci).and_then(Operation::comparison)
    else {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::BranchEdges,
        ));
    };
    for edge in canonical.edges() {
        if edge.from() == branch {
            match edge.kind() {
                CanonicalEdgeKind::Normal => {}
                CanonicalEdgeKind::Exception { handler_ordinal }
                    if allowed_exception_row == Some(handler_ordinal) =>
                {
                    continue;
                }
                _ => {
                    return Ok(ConditionalValueAttempt::Refused(
                        ConditionalValueRefusal::BranchEdges,
                    ));
                }
            }
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                1,
                Some(*branch_bci),
            )?;
            branch_targets.push(edge.to().clone());
        }
        if edge.to() == join {
            if edge.kind() != CanonicalEdgeKind::Normal {
                return Ok(ConditionalValueAttempt::Refused(
                    ConditionalValueRefusal::IncomingEdges,
                ));
            }
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                1,
                Some(*branch_bci),
            )?;
            incoming.push(edge.from().clone());
        }
    }
    if branch_targets.len() != 2 || branch_targets[0] == branch_targets[1] {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::BranchEdges,
        ));
    }
    // Region recovery orders an if's arms by the condition it emits: true continues along
    // fall-through (`then_arm`), false follows the branch target (`else_arm`). Check those exact
    // identities here; mere membership of one successor in each arm would allow a swapped Phi.
    let then_entry = match then_arm.as_ref() {
        Region::Straight { blocks } => &blocks[0],
        _ => unreachable!("straight-arm shape was checked above"),
    };
    let else_entry = match else_arm.as_ref() {
        Region::Straight { blocks } => &blocks[0],
        _ => unreachable!("straight-arm shape was checked above"),
    };
    let taken_edges: Vec<_> = branch_targets
        .iter()
        .filter(|target| target.bci() == taken_target && target.path() == branch.path())
        .collect();
    if taken_edges.len() != 1
        || taken_edges[0] != else_entry
        || !branch_targets
            .iter()
            .any(|target| target == then_entry && target.path() == branch.path())
    {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::BranchEdges,
        ));
    }
    if incoming.len() != 2 || incoming[0] == incoming[1] {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::IncomingEdges,
        ));
    }
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(incoming.len()).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let side_facts = incoming
        .iter()
        .map(|predecessor| {
            match (
                then_blocks.contains(predecessor),
                else_blocks.contains(predecessor),
            ) {
                (true, false) => Some(true),
                (false, true) => Some(false),
                _ => None,
            }
        })
        .collect::<Option<Vec<_>>>();
    let Some(incoming_sides) = side_facts else {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::IncomingEdges,
        ));
    };
    if incoming_sides[0] == incoming_sides[1] {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::IncomingEdges,
        ));
    }

    // A straight arm has one normal successor per block: the next listed block, or the join at
    // its end. It also has no outside entry beyond the branch edge to its first block. This closes
    // the gap between Region's claimed arm and the complete canonical graph, including edges from
    // otherwise unclaimed blocks and exception edges.
    let mut arm_incoming: BTreeMap<CanonicalBlockId, Vec<CanonicalBlockId>> = BTreeMap::new();
    let mut arm_outgoing: BTreeMap<CanonicalBlockId, Vec<(CanonicalEdgeKind, CanonicalBlockId)>> =
        BTreeMap::new();
    for edge in canonical.edges() {
        if then_blocks.contains(edge.to()) || else_blocks.contains(edge.to()) {
            arm_incoming
                .entry(edge.to().clone())
                .or_default()
                .push(edge.from().clone());
            if edge.kind() != CanonicalEdgeKind::Normal {
                return Ok(ConditionalValueAttempt::Refused(
                    ConditionalValueRefusal::IncomingEdges,
                ));
            }
        }
        if then_blocks.contains(edge.from()) || else_blocks.contains(edge.from()) {
            if matches!(edge.kind(), CanonicalEdgeKind::Exception { handler_ordinal }
                if allowed_exception_row == Some(handler_ordinal))
            {
                continue;
            }
            arm_outgoing
                .entry(edge.from().clone())
                .or_default()
                .push((edge.kind(), edge.to().clone()));
        }
    }
    for (blocks, side_entry) in [
        (then_arm.as_ref(), then_entry),
        (else_arm.as_ref(), else_entry),
    ] {
        let Region::Straight { blocks } = blocks else {
            unreachable!("straight-arm shape was checked above")
        };
        for (index, block) in blocks.iter().enumerate() {
            let expected_predecessor = if index == 0 {
                branch
            } else {
                &blocks[index - 1]
            };
            if arm_incoming.get(block).map(Vec::as_slice)
                != Some(std::slice::from_ref(expected_predecessor))
            {
                return Ok(ConditionalValueAttempt::Refused(
                    ConditionalValueRefusal::IncomingEdges,
                ));
            }
            let expected_successor = blocks.get(index + 1).unwrap_or(join);
            if arm_outgoing.get(block).map(Vec::as_slice)
                != Some(&[(CanonicalEdgeKind::Normal, expected_successor.clone())][..])
            {
                return Ok(ConditionalValueAttempt::Refused(
                    ConditionalValueRefusal::IncomingEdges,
                ));
            }
        }
        debug_assert_eq!(blocks.first(), Some(side_entry));
    }

    charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(ssa.phis().len()).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let stack_phis: Vec<_> = ssa
        .phis()
        .iter()
        .filter(|phi| phi.block() == join && matches!(phi.slot(), Slot::Stack(_)))
        .collect();
    // An enclosing arithmetic/call expression can carry a value across both arms at another
    // stack depth. Such a Phi is an identity transfer, not a second conditional value.
    let varying_stack_phis: Vec<_> = stack_phis
        .iter()
        .copied()
        .filter(|phi| {
            let [left, right] = phi.inputs() else {
                return true;
            };
            left != right
        })
        .collect();
    let [phi] = varying_stack_phis.as_slice() else {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::StackPhiCount,
        ));
    };
    if stack_phis.iter().any(|other| {
        other.value() != phi.value()
            && !matches!(other.inputs(), [PhiInput::Value(left), PhiInput::Value(right)] if left == right)
    }) {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::StackPhiCount,
        ));
    }
    let Slot::Stack(stack_depth) = phi.slot() else {
        unreachable!("the candidate was filtered to stack slots")
    };
    let phi_value = ssa.value(phi.value());
    if phi_value.replaced_by().is_some()
        || !matches!(phi_value.def(), Definition::Phi { block, slot } if block == join && *slot == phi.slot())
    {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::PhiIdentity,
        ));
    }
    if phi.inputs().len() != 2 {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::PhiInputCount,
        ));
    }

    let mut arm_values = [None, None];
    for input in phi.inputs() {
        let PhiInput::Value(value) = input else {
            return Ok(ConditionalValueAttempt::Refused(
                ConditionalValueRefusal::PhiSelfInput,
            ));
        };
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            u64::try_from(incoming.len()).unwrap_or(u64::MAX),
            Some(*branch_bci),
        )?;
        let matching_predecessors: Vec<_> = incoming
            .iter()
            .zip(&incoming_sides)
            .filter(|(predecessor, _)| {
                ssa.block(predecessor).is_some_and(|block| {
                    block
                        .exit()
                        .iter()
                        .any(|(slot, exit_value)| *slot == phi.slot() && exit_value == value)
                })
            })
            .collect();
        let [(_, is_then)] = matching_predecessors.as_slice() else {
            return Ok(ConditionalValueAttempt::Refused(
                ConditionalValueRefusal::InputPredecessor,
            ));
        };
        let is_then = **is_then;
        let Definition::Instruction { block, .. } = ssa.value(*value).def() else {
            return Ok(ConditionalValueAttempt::Refused(
                ConditionalValueRefusal::InputOutsideArm,
            ));
        };
        if !(if is_then {
            then_blocks.contains(block)
        } else {
            else_blocks.contains(block)
        }) {
            return Ok(ConditionalValueAttempt::Refused(
                ConditionalValueRefusal::InputOutsideArm,
            ));
        }
        let uses = ssa.value(*value).uses();
        if uses.len() != 1 || uses[0].block() != join || uses[0].bci().is_some() {
            return Ok(ConditionalValueAttempt::Refused(
                ConditionalValueRefusal::ProducerUse,
            ));
        }
        let target = if is_then {
            &mut arm_values[0]
        } else {
            &mut arm_values[1]
        };
        if target.replace(*value).is_some() {
            return Ok(ConditionalValueAttempt::Refused(
                ConditionalValueRefusal::InputPredecessor,
            ));
        }
    }
    let [Some(when_true), Some(when_false)] = arm_values else {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::InputPredecessor,
        ));
    };

    let uses = phi_value.uses();
    let carried_consumer = if let Some((next, next_region)) = forward {
        if next.branch == *join {
            prove_carried_conditional_use(
                phi.value(),
                phi.slot(),
                next,
                next_region,
                canonical,
                ssa,
                budget,
            )?
        } else {
            None
        }
    } else {
        None
    };
    let use_record = match exactly_one_use(uses) {
        Ok(use_record) => use_record,
        Err(reason) => {
            if let Some(consumer_bci) = carried_consumer {
                return Ok(ConditionalValueAttempt::Proved(ConditionalValueProof {
                    branch: branch.clone(),
                    branch_bci: *branch_bci,
                    join: join.clone(),
                    phi: phi.value(),
                    stack_depth,
                    when_true,
                    when_false,
                    consumer_bci,
                }));
            }
            return Ok(ConditionalValueAttempt::Refused(reason));
        }
    };
    let Some(consumer_bci) = use_record.bci() else {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::PhiConsumer,
        ));
    };
    let Some(join_block) = ssa.block(join) else {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::PhiConsumer,
        ));
    };
    if use_record.block() != join
        || join_block
            .instructions()
            .iter()
            .filter(|instruction| instruction.bci() == consumer_bci)
            .flat_map(|instruction| instruction.reads().iter())
            .filter(|(_, value)| *value == phi.value())
            .count()
            != 1
    {
        return Ok(ConditionalValueAttempt::Refused(
            ConditionalValueRefusal::PhiConsumer,
        ));
    }

    Ok(ConditionalValueAttempt::Proved(ConditionalValueProof {
        branch: branch.clone(),
        branch_bci: *branch_bci,
        join: join.clone(),
        phi: phi.value(),
        stack_depth,
        when_true,
        when_false,
        consumer_bci,
    }))
}

/// Restrict a proved conditional's consumer to a physical terminal reference return with no
/// other value on the stack at the join.
pub(crate) fn prove_terminal_conditional_return(
    proof: &ConditionalValueProof,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let at = proof.consumer_bci;
    if proof.branch.is_clone() || proof.join.is_clone() || proof.stack_depth != 0 {
        return Ok(false);
    }
    let Some(join) = ssa.block(&proof.join) else {
        return Ok(false);
    };
    let [instruction] = join.instructions() else {
        return Ok(false);
    };
    let operand = (Slot::Stack(0), proof.phi);
    if instruction.bci() != at || instruction.opcode() != 0xb0 || instruction.reads() != [operand] {
        return Ok(false);
    }
    for &(slot, value) in join.entry() {
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        if matches!(slot, Slot::Stack(_)) && (slot, value) != operand {
            return Ok(false);
        }
    }
    for block in canonical.blocks() {
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        if block.id() == &proof.join {
            if block.blocks() != [at]
                || block.end_bci().checked_sub(1) != Some(at)
                || !block.protected().is_empty()
            {
                return Ok(false);
            }
            break;
        }
    }
    for edge in canonical.edges() {
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        if edge.from() == &proof.join {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn exactly_one_use<T>(uses: &[T]) -> Result<&T, ConditionalValueRefusal> {
    let [use_record] = uses else {
        return Err(ConditionalValueRefusal::PhiUseCount);
    };
    Ok(use_record)
}

/// Proves the narrow two-join shape before any child value is made visible to the builder.
/// Both joins, the ordered bridge instructions and their SSA uses are independent facts; a
/// syntactic `Sequence(If, Straight)` alone never licenses moving a call into an expression.
/// A proved two-layer forward statement bypass is not that value: the existing `If` lowering
/// already presents its arms, empty-arm `goto`, and shared tail.
pub(crate) fn prove_intermediate_join_value(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<IntermediateJoinAttempt, StopReason> {
    let Region::If {
        prefix,
        then_arm,
        else_arm,
        join: Some(_),
        ..
    } = region
    else {
        return Ok(IntermediateJoinAttempt::NotCandidate);
    };
    // The value certificate below requires two straight child producers. A loop child is an
    // ordinary statement arm; treating it as a failed value candidate would quote that arm.
    let has_bridge = |arm: &Region| {
        matches!(arm,
        Region::Sequence { regions } if matches!(regions.as_slice(),
            [Region::If {
                prefix,
                then_arm,
                else_arm,
                ..
            }, Region::Straight { .. }]
                if prefix.is_empty()
                    && matches!(then_arm.as_ref(), Region::Straight { .. })
                    && matches!(else_arm.as_ref(), Region::Straight { .. })))
    };
    // A prefix is emitted before the branch plan is consulted. Keep this first slice to a
    // branch-only root, so a refused whole-arm quote cannot claim an already emitted prefix.
    // A one-armed guard with an empty sibling can carry a terminal return after the
    // child's join. It is not the two-join value bridge this proof owns.
    let has_sibling =
        |arm: &Region| matches!(arm, Region::Straight { blocks } if !blocks.is_empty());
    if !prefix.is_empty()
        || !(has_bridge(then_arm) && has_sibling(else_arm)
            || has_bridge(else_arm) && has_sibling(then_arm))
    {
        return Ok(IntermediateJoinAttempt::NotCandidate);
    }
    let candidate = prove_intermediate_join_candidate(region, canonical, ssa, operations, budget)?;
    // The value proof owns a closed stack join. Only a failure of that proof can be the
    // statement bypass; a proved value keeps its original expression path, including its budget.
    if candidate.is_none()
        && proved_two_layer_statement_bypass(region, canonical, ssa, operations, budget)?
    {
        return Ok(IntermediateJoinAttempt::NotCandidate);
    }
    Ok(match candidate {
        Some(proof) => IntermediateJoinAttempt::Proved(proof),
        None => IntermediateJoinAttempt::Refused(
            "the intermediate join, bridge and outer conditional do not form a closed value",
        ),
    })
}

struct TwoLayerArmShape<'a> {
    branch: &'a CanonicalBlockId,
    branch_bci: u32,
    outer_join: &'a CanonicalBlockId,
    sibling: &'a [CanonicalBlockId],
    inner_branch: &'a CanonicalBlockId,
    inner_join: &'a CanonicalBlockId,
    inner_then: &'a [CanonicalBlockId],
    inner_else: &'a [CanonicalBlockId],
    bridge: &'a [CanonicalBlockId],
}

fn two_layer_arm_shape(region: &Region) -> Option<TwoLayerArmShape<'_>> {
    let Region::If {
        prefix,
        branch,
        branch_bci,
        then_arm,
        else_arm,
        join: Some(outer_join),
    } = region
    else {
        return None;
    };
    if !prefix.is_empty() || branch.is_clone() {
        return None;
    }
    let (sequence, sibling) = match (then_arm.as_ref(), else_arm.as_ref()) {
        (Region::Sequence { regions }, Region::Straight { blocks }) => {
            (regions.as_slice(), blocks.as_slice())
        }
        (Region::Straight { blocks }, Region::Sequence { regions }) => {
            (regions.as_slice(), blocks.as_slice())
        }
        _ => return None,
    };
    let [inner, Region::Straight { blocks: bridge }] = sequence else {
        return None;
    };
    let Region::If {
        prefix: inner_prefix,
        branch: inner_branch,
        then_arm: inner_then,
        else_arm: inner_else,
        join: Some(inner_join),
        ..
    } = inner
    else {
        return None;
    };
    let (Region::Straight { blocks: inner_then }, Region::Straight { blocks: inner_else }) =
        (inner_then.as_ref(), inner_else.as_ref())
    else {
        return None;
    };
    if !inner_prefix.is_empty()
        || sibling.is_empty()
        || bridge.is_empty()
        || inner_then.is_empty()
        || inner_else.is_empty()
        || inner_join != &bridge[0]
        || inner_join == outer_join
        || inner_branch == branch
    {
        return None;
    }
    Some(TwoLayerArmShape {
        branch,
        branch_bci: *branch_bci,
        outer_join,
        sibling,
        inner_branch,
        inner_join,
        inner_then,
        inner_else,
        bridge,
    })
}

/// The two-layer tree is a statement bypass when each layer has one ordinary `goto`/`goto_w`
/// to its own forward join, the inner join is the straight bridge entry, and neither join
/// carries a stack value. Extra owners, handler ranges, and crossing stack values stay refusals.
fn proved_two_layer_statement_bypass(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(shape) = two_layer_arm_shape(region) else {
        return Ok(false);
    };
    let at = shape.branch_bci;
    poll(budget, Some(at))?;
    // The root is not a clone, so its path is empty. Matching that path is the clone check.
    let owners = [
        std::slice::from_ref(shape.branch),
        shape.sibling,
        std::slice::from_ref(shape.inner_branch),
        shape.inner_then,
        shape.inner_else,
        shape.bridge,
    ];
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(owners.iter().map(|blocks| blocks.len()).sum::<usize>()).unwrap_or(u64::MAX),
        Some(at),
    )?;
    let mut owned = BTreeSet::new();
    for block in owners.into_iter().flatten() {
        poll(budget, Some(block.bci()))?;
        if block.path() != shape.branch.path() || !owned.insert(block) {
            return Ok(false);
        }
    }
    if owned.contains(shape.outer_join) {
        return Ok(false);
    }
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(canonical.blocks().len()).unwrap_or(u64::MAX),
        Some(at),
    )?;
    for block in canonical.blocks() {
        poll(budget, Some(block.id().bci()))?;
        if owned.contains(block.id()) && !block.protected().is_empty() {
            return Ok(false);
        }
    }
    if !join_entry_has_no_stack(ssa, shape.inner_join, budget)?
        || !join_entry_has_no_stack(ssa, shape.outer_join, budget)?
    {
        return Ok(false);
    }
    let then_goto =
        single_forward_goto(shape.inner_then, shape.inner_join, ssa, operations, budget)?;
    let else_goto =
        single_forward_goto(shape.inner_else, shape.inner_join, ssa, operations, budget)?;
    let (inner_bypass, inner_rest) = match (then_goto, else_goto) {
        (true, false) => (&shape.inner_then[0], shape.inner_else),
        (false, true) => (&shape.inner_else[0], shape.inner_then),
        _ => return Ok(false),
    };
    if !single_forward_goto(shape.sibling, shape.outer_join, ssa, operations, budget)? {
        return Ok(false);
    }
    let outer_bypass = &shape.sibling[0];
    let mut expected: BTreeMap<&CanonicalBlockId, BTreeSet<&CanonicalBlockId>> = BTreeMap::new();
    expected
        .entry(shape.branch)
        .or_default()
        .insert(outer_bypass);
    expected
        .entry(shape.branch)
        .or_default()
        .insert(shape.inner_branch);
    expected
        .entry(outer_bypass)
        .or_default()
        .insert(shape.outer_join);
    expected
        .entry(shape.inner_branch)
        .or_default()
        .insert(inner_bypass);
    expected
        .entry(shape.inner_branch)
        .or_default()
        .insert(&inner_rest[0]);
    expected
        .entry(inner_bypass)
        .or_default()
        .insert(shape.inner_join);
    push_forward_chain(&mut expected, inner_rest, shape.inner_join);
    push_forward_chain(&mut expected, shape.bridge, shape.outer_join);
    charge(
        budget,
        CountedBudgetDimension::IrEdges,
        u64::try_from(canonical.edges().len()).unwrap_or(u64::MAX),
        Some(at),
    )?;
    for edge in canonical.edges() {
        poll(budget, Some(at))?;
        let from_owned = owned.contains(edge.from());
        let to_owned = owned.contains(edge.to());
        let to_join = edge.to() == shape.outer_join;
        let from_join = edge.from() == shape.outer_join;
        if (from_owned || to_owned || to_join || from_join)
            && edge.kind() != CanonicalEdgeKind::Normal
        {
            return Ok(false);
        }
        // The outer join is outside the owners: it cannot re-enter them, and only the two
        // owned exits may enter it. The root is the only owned block an outside edge may enter.
        if (from_join && to_owned)
            || (!from_owned && to_owned && edge.to() != shape.branch)
            || (!from_owned && to_join)
        {
            return Ok(false);
        }
        if from_owned {
            let Some(destinations) = expected.get_mut(edge.from()) else {
                return Ok(false);
            };
            if !destinations.remove(edge.to()) {
                return Ok(false);
            }
        }
    }
    Ok(expected
        .values()
        .all(|destinations| destinations.is_empty()))
}

fn push_forward_chain<'a>(
    expected: &mut BTreeMap<&'a CanonicalBlockId, BTreeSet<&'a CanonicalBlockId>>,
    blocks: &'a [CanonicalBlockId],
    terminal: &'a CanonicalBlockId,
) {
    for pair in blocks.windows(2) {
        expected.entry(&pair[0]).or_default().insert(&pair[1]);
    }
    if let Some(last) = blocks.last() {
        expected.entry(last).or_default().insert(terminal);
    }
}

fn join_entry_has_no_stack(
    ssa: &SsaTable,
    join: &CanonicalBlockId,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let at = join.bci();
    poll(budget, Some(at))?;
    let Some(block) = ssa.block(join) else {
        return Ok(false);
    };
    let slots = u64::try_from(block.entry().len())
        .unwrap_or(u64::MAX)
        .max(1);
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        slots,
        Some(at),
    )?;
    Ok(!block
        .entry()
        .iter()
        .any(|(slot, _)| matches!(slot, Slot::Stack(_))))
}

fn single_forward_goto(
    blocks: &[CanonicalBlockId],
    join: &CanonicalBlockId,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let [block_id] = blocks else {
        return Ok(false);
    };
    let at = block_id.bci();
    poll(budget, Some(at))?;
    let Some(block) = ssa.block(block_id) else {
        return Ok(false);
    };
    let [instruction] = block.instructions() else {
        return Ok(false);
    };
    charge(budget, CountedBudgetDimension::IrItems, 1, Some(at))?;
    let bci = instruction.bci();
    Ok(matches!(instruction.opcode(), 0xa7 | 0xc8)
        && matches!(operations.get(bci), Some(Operation::Transfer))
        && instruction.reads().is_empty()
        && instruction.writes().is_empty()
        && instruction.copies().is_empty()
        && join.bci() > bci)
}

pub(crate) fn prove_intermediate_join_candidate(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<Option<IntermediateJoinProof>, StopReason> {
    let Region::If {
        branch,
        branch_bci,
        then_arm,
        else_arm,
        join: Some(join),
        ..
    } = region
    else {
        return Ok(None);
    };
    let (child, bridge_blocks, sibling, child_on_true) =
        match (then_arm.as_ref(), else_arm.as_ref()) {
            (Region::Sequence { regions }, Region::Straight { blocks: sibling })
                if matches!(
                    regions.as_slice(),
                    [Region::If { .. }, Region::Straight { .. }]
                ) =>
            {
                let [child, Region::Straight { blocks: bridge }] = regions.as_slice() else {
                    unreachable!()
                };
                (child, bridge.as_slice(), sibling.as_slice(), true)
            }
            (Region::Straight { blocks: sibling }, Region::Sequence { regions })
                if matches!(
                    regions.as_slice(),
                    [Region::If { .. }, Region::Straight { .. }]
                ) =>
            {
                let [child, Region::Straight { blocks: bridge }] = regions.as_slice() else {
                    unreachable!()
                };
                (child, bridge.as_slice(), sibling.as_slice(), false)
            }
            _ => return Ok(None),
        };
    let Region::If {
        branch: child_branch,
        join: Some(child_join),
        then_arm: child_true,
        else_arm: child_false,
        ..
    } = child
    else {
        return Ok(None);
    };
    let (
        Region::Straight {
            blocks: child_true_blocks,
        },
        Region::Straight {
            blocks: child_false_blocks,
        },
    ) = (child_true.as_ref(), child_false.as_ref())
    else {
        return Ok(None);
    };
    let (
        Some(bridge_entry),
        Some(bridge_terminal),
        Some(sibling_entry),
        Some(sibling_terminal),
        Some(child_true_terminal),
        Some(child_false_terminal),
    ) = (
        bridge_blocks.first(),
        bridge_blocks.last(),
        sibling.first(),
        sibling.last(),
        child_true_blocks.last(),
        child_false_blocks.last(),
    )
    else {
        return Ok(None);
    };
    if child_join != bridge_entry || child_join == join || branch == child_branch {
        return Ok(None);
    }
    let ConditionalValueAttempt::Proved(child_proof) =
        prove_conditional_value(child, canonical, ssa, operations, budget)?
    else {
        return Ok(None);
    };

    // The complete candidate has one physical owner per block and stays on one canonical path.
    let owned = region.blocks();
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(owned.len()).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let distinct: BTreeSet<_> = owned.iter().map(|block| (*block).clone()).collect();
    if distinct.len() != owned.len() || owned.iter().any(|block| block.path() != branch.path()) {
        return Ok(None);
    }
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(
            canonical
                .edges()
                .len()
                .saturating_mul(2)
                .saturating_add(owned.len())
                .saturating_add(ssa.phis().len()),
        )
        .unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let mut incoming: BTreeMap<CanonicalBlockId, Vec<(CanonicalEdgeKind, CanonicalBlockId)>> =
        BTreeMap::new();
    let mut outgoing: BTreeMap<CanonicalBlockId, Vec<(CanonicalEdgeKind, CanonicalBlockId)>> =
        BTreeMap::new();
    for edge in canonical.edges() {
        if distinct.contains(edge.to()) || edge.to() == join {
            incoming
                .entry(edge.to().clone())
                .or_default()
                .push((edge.kind(), edge.from().clone()));
        }
        if distinct.contains(edge.from()) {
            outgoing
                .entry(edge.from().clone())
                .or_default()
                .push((edge.kind(), edge.to().clone()));
        }
    }
    let Some((_, taken_target)) = operations.get(*branch_bci).and_then(Operation::comparison)
    else {
        return Ok(None);
    };
    let (true_entry, false_entry) = if child_on_true {
        (child_branch, sibling_entry)
    } else {
        (sibling_entry, child_branch)
    };
    if false_entry.bci() != taken_target {
        return Ok(None);
    }
    let parent_outgoing = outgoing.get(branch).map(Vec::as_slice).unwrap_or(&[]);
    if parent_outgoing.len() != 2
        || parent_outgoing
            .iter()
            .any(|(kind, _)| *kind != CanonicalEdgeKind::Normal)
        || !parent_outgoing.iter().any(|(_, to)| to == true_entry)
        || !parent_outgoing.iter().any(|(_, to)| to == false_entry)
    {
        return Ok(None);
    }
    let child_incoming = incoming.get(child_branch).map(Vec::as_slice).unwrap_or(&[]);
    if child_incoming.len() != 1
        || child_incoming[0].0 != CanonicalEdgeKind::Normal
        || &child_incoming[0].1 != branch
    {
        return Ok(None);
    }
    let expected_join_predecessors: BTreeSet<_> =
        [bridge_terminal, sibling_terminal].into_iter().collect();
    let join_incoming = incoming.get(join).map(Vec::as_slice).unwrap_or(&[]);
    let actual_join_predecessors: BTreeSet<_> =
        join_incoming.iter().map(|(_, from)| from).collect();
    if join_incoming.len() != 2
        || join_incoming
            .iter()
            .any(|(kind, _)| *kind != CanonicalEdgeKind::Normal)
        || actual_join_predecessors != expected_join_predecessors
    {
        return Ok(None);
    }
    for (blocks, first_predecessors) in [
        (
            bridge_blocks,
            vec![child_true_terminal, child_false_terminal],
        ),
        (sibling, vec![branch]),
    ] {
        for (index, block) in blocks.iter().enumerate() {
            poll(budget, Some(block.bci()))?;
            let expected_in: Vec<&CanonicalBlockId> = if index == 0 {
                first_predecessors.clone()
            } else {
                vec![&blocks[index - 1]]
            };
            let expected_out = blocks.get(index + 1).unwrap_or(join);
            let actual_in = incoming.get(block).map(Vec::as_slice).unwrap_or(&[]);
            let actual_out = outgoing.get(block).map(Vec::as_slice).unwrap_or(&[]);
            if actual_in.len() != expected_in.len()
                || actual_in.iter().any(|(kind, from)| {
                    *kind != CanonicalEdgeKind::Normal || !expected_in.contains(&from)
                })
                || actual_out.len() != 1
                || actual_out[0].0 != CanonicalEdgeKind::Normal
                || &actual_out[0].1 != expected_out
            {
                return Ok(None);
            }
        }
    }

    // Preserve every instruction of the bridge in exact execution order. This slice accepts one
    // int constant, its one iadd, and a final structural transfer; no store, call or unknown op.
    let mut bridge_steps = Vec::new();
    for block in bridge_blocks {
        let Some(ssa_block) = ssa.block(block) else {
            return Ok(None);
        };
        for instruction in ssa_block.instructions() {
            poll(budget, Some(instruction.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                1,
                Some(instruction.bci()),
            )?;
            let Some(operation) = operations.get(instruction.bci()).cloned() else {
                return Ok(None);
            };
            bridge_steps.push(IntermediateBridgeStep {
                bci: instruction.bci(),
                reads: instruction.reads().to_vec(),
                writes: instruction.writes().to_vec(),
                operation,
            });
        }
    }
    let [constant, addition, transfer] = bridge_steps.as_slice() else {
        return Ok(None);
    };
    if !matches!(constant.operation, Operation::Push(ConstantValue::Int(_)))
        || !matches!(
            addition.operation,
            Operation::Arithmetic {
                op: ArithmeticOp::Add
            }
        )
        || !matches!(transfer.operation, Operation::Transfer)
        || !constant.reads.is_empty()
        || constant.writes.len() != 1
        || addition.reads.len() != 2
        || addition.writes.len() != 1
        || !transfer.reads.is_empty()
        || !transfer.writes.is_empty()
        || addition.bci != child_proof.consumer_bci
    {
        return Ok(None);
    }
    let (constant_slot, constant_value) = constant.writes[0];
    let (result_slot, bridge_value) = addition.writes[0];
    if !matches!(constant_slot, Slot::Stack(_))
        || result_slot != Slot::Stack(child_proof.stack_depth)
        || stack_operands_from_steps(&addition.reads)
            != [
                (Slot::Stack(child_proof.stack_depth), child_proof.phi),
                (constant_slot, constant_value),
            ]
        || !matches!(ssa.value(constant_value).def(), Definition::Instruction { bci, .. } if *bci == constant.bci)
        || !matches!(ssa.value(bridge_value).def(), Definition::Instruction { bci, .. } if *bci == addition.bci)
        || ssa.value(constant_value).uses().len() != 1
        || ssa.value(constant_value).uses()[0].bci() != Some(addition.bci)
        || ssa.value(constant_value).uses()[0].block() != bridge_entry
        || ssa.value(bridge_value).ty() != &Value::Int
        || ssa.value(child_proof.phi).ty() != &Value::Int
    {
        return Ok(None);
    }

    let stack_phis: Vec<_> = ssa
        .phis()
        .iter()
        .filter(|phi| phi.block() == join && matches!(phi.slot(), Slot::Stack(_)))
        .collect();
    let varying: Vec<_> = stack_phis
        .iter()
        .copied()
        .filter(|phi| !matches!(phi.inputs(), [left, right] if left == right))
        .collect();
    let [phi] = varying.as_slice() else {
        return Ok(None);
    };
    if stack_phis.iter().any(|other| other.value() != phi.value()
        && !matches!(other.inputs(), [PhiInput::Value(left), PhiInput::Value(right)] if left == right))
        || phi.inputs().len() != 2
        || ssa.value(phi.value()).replaced_by().is_some()
        || !matches!(ssa.value(phi.value()).def(), Definition::Phi { block, slot }
            if block == join && *slot == phi.slot())
        || ssa.value(phi.value()).ty() != &Value::Int
    { return Ok(None) }
    let side_values = [bridge_value, {
        let Some(exit) = ssa.block(sibling_terminal).and_then(|block| {
            block
                .exit()
                .iter()
                .find(|(slot, _)| *slot == phi.slot())
                .map(|(_, value)| *value)
        }) else {
            return Ok(None);
        };
        exit
    }];
    // Phi inputs carry no edge labels. Match their exact set only after both real predecessor
    // exits and the two normal incoming edges have been established above.
    let phi_inputs: Option<BTreeSet<ValueId>> = phi
        .inputs()
        .iter()
        .map(|input| match input {
            PhiInput::Value(value) => Some(*value),
            PhiInput::Itself => None,
        })
        .collect();
    if ssa.block(bridge_terminal).is_none_or(|block| {
        !block
            .exit()
            .iter()
            .any(|(slot, value)| *slot == phi.slot() && *value == bridge_value)
    }) || side_values[0] == side_values[1]
        || phi_inputs != Some(side_values.into_iter().collect())
    {
        return Ok(None);
    }
    let sibling_value = side_values[1];
    if !matches!(ssa.value(sibling_value).def(), Definition::Instruction { block, .. } if sibling.contains(block))
        || ssa.value(sibling_value).ty() != &Value::Int
    {
        return Ok(None);
    }
    for value in [bridge_value, sibling_value] {
        let [usage] = ssa.value(value).uses() else {
            return Ok(None);
        };
        if usage.block() != join || usage.bci().is_some() {
            return Ok(None);
        }
    }
    let [usage] = ssa.value(phi.value()).uses() else {
        return Ok(None);
    };
    let Some(consumer_bci) = usage.bci() else {
        return Ok(None);
    };
    let Some(join_block) = ssa.block(join) else {
        return Ok(None);
    };
    let [consumer] = join_block.instructions() else {
        return Ok(None);
    };
    if usage.block() != join
        || consumer.bci() != consumer_bci
        || !matches!(operations.get(consumer_bci), Some(Operation::Return))
        || consumer
            .reads()
            .iter()
            .filter(|(_, value)| *value == phi.value())
            .count()
            != 1
    {
        return Ok(None);
    }
    let (when_true, when_false) = if child_on_true {
        (bridge_value, sibling_value)
    } else {
        (sibling_value, bridge_value)
    };
    Ok(Some(IntermediateJoinProof {
        branch_bci: *branch_bci,
        child: child_proof,
        child_on_true,
        join: join.clone(),
        phi: phi.value(),
        when_true,
        when_false,
        bridge_terminal: bridge_terminal.clone(),
        bridge_steps,
        consumer_bci,
    }))
}

pub(crate) fn stack_operands_from_steps(reads: &[(Slot, ValueId)]) -> Vec<(Slot, ValueId)> {
    let mut stack: Vec<_> = reads
        .iter()
        .copied()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .collect();
    stack.sort_by_key(|(slot, _)| match slot {
        Slot::Stack(depth) => *depth,
        _ => unreachable!(),
    });
    stack
}

/// Proves a bounded `If` tree whose leaves all flow directly to one shared join.
///
/// This is intentionally separate from the established two-arm proof: that path keeps its
/// existing shape and refusal behavior. Here every internal node must join at the root's join,
/// every terminal leaf must be non-empty straight-line code, and all leaves must own exactly one
/// predecessor edge and one distinct input of the same stack Phi.
pub(crate) fn prove_conditional_tree_value(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<Option<ConditionalTreeProof>, StopReason> {
    #[derive(Default)]
    struct Shape {
        branches: Vec<(
            CanonicalBlockId,
            u32,
            Vec<CanonicalBlockId>,
            Vec<CanonicalBlockId>,
        )>,
        leaves: Vec<Vec<CanonicalBlockId>>,
        leaf_exits: BTreeSet<CanonicalBlockId>,
        blocks: BTreeSet<CanonicalBlockId>,
        entry_parent: BTreeMap<CanonicalBlockId, CanonicalBlockId>,
    }

    fn collect(
        region: &Region,
        join: &CanonicalBlockId,
        parent: Option<&CanonicalBlockId>,
        root: bool,
        depth: usize,
        shape: &mut Shape,
        budget: &mut Budget,
    ) -> Result<bool, StopReason> {
        if depth > MAX_VALUE_DEPTH {
            return Ok(false);
        }
        match region {
            Region::Straight { blocks } if !blocks.is_empty() => {
                charge(
                    budget,
                    CountedBudgetDimension::IrItems,
                    u64::try_from(blocks.len()).unwrap_or(u64::MAX),
                    blocks.first().map(CanonicalBlockId::bci),
                )?;
                for (index, block) in blocks.iter().enumerate() {
                    poll(budget, Some(block.bci()))?;
                    charge(
                        budget,
                        CountedBudgetDimension::IrItems,
                        1,
                        Some(block.bci()),
                    )?;
                    if !shape.blocks.insert(block.clone()) {
                        return Ok(false);
                    }
                    let expected = if index == 0 {
                        parent
                    } else {
                        Some(&blocks[index - 1])
                    };
                    if let Some(expected) = expected
                        && shape
                            .entry_parent
                            .insert(block.clone(), expected.clone())
                            .is_some()
                    {
                        return Ok(false);
                    }
                }
                shape
                    .leaf_exits
                    .insert(blocks.last().expect("nonempty leaf").clone());
                shape.leaves.push(blocks.clone());
                Ok(true)
            }
            Region::If {
                prefix,
                branch,
                branch_bci,
                then_arm,
                else_arm,
                join: Some(node_join),
            } if node_join == join && (root || prefix.is_empty()) => {
                poll(budget, Some(*branch_bci))?;
                charge(
                    budget,
                    CountedBudgetDimension::IrItems,
                    1,
                    Some(*branch_bci),
                )?;
                if !shape.blocks.insert(branch.clone()) {
                    return Ok(false);
                }
                if let Some(parent) = parent
                    && shape
                        .entry_parent
                        .insert(branch.clone(), parent.clone())
                        .is_some()
                {
                    return Ok(false);
                }
                let Some(then_entry) = region_entry(then_arm) else {
                    return Ok(false);
                };
                let Some(else_entry) = region_entry(else_arm) else {
                    return Ok(false);
                };
                if then_entry == branch || else_entry == branch {
                    return Ok(false);
                }
                shape.branches.push((
                    branch.clone(),
                    *branch_bci,
                    vec![then_entry.clone(), else_entry.clone()],
                    prefix.clone(),
                ));
                Ok(collect(
                    then_arm,
                    join,
                    Some(branch),
                    false,
                    depth + 1,
                    shape,
                    budget,
                )? && collect(
                    else_arm,
                    join,
                    Some(branch),
                    false,
                    depth + 1,
                    shape,
                    budget,
                )?)
            }
            _ => Ok(false),
        }
    }

    fn region_entry(region: &Region) -> Option<&CanonicalBlockId> {
        match region {
            Region::Straight { blocks } => blocks.first(),
            Region::If { branch, .. } => Some(branch),
            _ => None,
        }
    }

    let Region::If {
        branch_bci,
        join: Some(join),
        then_arm,
        else_arm,
        ..
    } = region
    else {
        return Ok(None);
    };
    if !matches!(then_arm.as_ref(), Region::If { .. })
        && !matches!(else_arm.as_ref(), Region::If { .. })
    {
        return Ok(None);
    }
    let mut shape = Shape::default();
    if !collect(region, join, None, true, 0, &mut shape, budget)?
        || shape.leaves.len() < 3
        || shape.branches.len() + shape.leaves.iter().map(Vec::len).sum::<usize>()
            != shape.blocks.len()
    {
        return Ok(None);
    }

    // One charged graph walk builds both adjacency indexes and validates the complete subtree
    // closure. Later checks use these indexes rather than rescanning all E edges for every node.
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(canonical.edges().len()).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let mut outgoing: BTreeMap<CanonicalBlockId, Vec<(CanonicalEdgeKind, CanonicalBlockId)>> =
        BTreeMap::new();
    let mut incoming: BTreeMap<CanonicalBlockId, Vec<(CanonicalEdgeKind, CanonicalBlockId)>> =
        BTreeMap::new();
    let root_branch = match region {
        Region::If { branch, .. } => branch,
        _ => unreachable!("the candidate root is an if"),
    };
    let mut expected_join_predecessors = BTreeSet::new();
    for edge in canonical.edges() {
        poll(budget, Some(edge.from().bci()))?;
        let from_owned = shape.blocks.contains(edge.from());
        let to_owned = shape.blocks.contains(edge.to());
        if from_owned {
            outgoing
                .entry(edge.from().clone())
                .or_default()
                .push((edge.kind(), edge.to().clone()));
        }
        if to_owned || edge.to() == join {
            incoming
                .entry(edge.to().clone())
                .or_default()
                .push((edge.kind(), edge.from().clone()));
        }
        if (from_owned || to_owned) && edge.kind() != CanonicalEdgeKind::Normal {
            return Ok(None);
        }
        if to_owned
            && edge.to() != root_branch
            && shape.entry_parent.get(edge.to()) != Some(edge.from())
        {
            return Ok(None);
        }
        if from_owned {
            if edge.kind() != CanonicalEdgeKind::Normal {
                return Ok(None);
            }
            if shape.leaf_exits.contains(edge.from()) && edge.to() == join {
                expected_join_predecessors.insert(edge.from().clone());
            } else if edge.to() == join {
                return Ok(None);
            }
        }
        if edge.to() == join && (edge.kind() != CanonicalEdgeKind::Normal || !from_owned) {
            return Ok(None);
        }
        if edge.to() == root_branch && edge.kind() != CanonicalEdgeKind::Normal {
            return Ok(None);
        }
    }
    if expected_join_predecessors.len() != shape.leaves.len() {
        return Ok(None);
    }

    // The branch target is the false arm; its fall-through is the true arm. Check every branch
    // against its actual decoded target so tree traversal order cannot silently swap a condition.
    for (branch, bci, entries, _prefix) in &shape.branches {
        poll(budget, Some(*bci))?;
        let Some((_, taken_target)) = operations.get(*bci).and_then(Operation::comparison) else {
            return Ok(None);
        };
        let Some(branch_successors) = outgoing.get(branch) else {
            return Ok(None);
        };
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            u64::try_from(branch_successors.len()).unwrap_or(u64::MAX),
            Some(*bci),
        )?;
        if branch_successors.len() != 2
            || branch_successors
                .iter()
                .any(|(kind, _)| *kind != CanonicalEdgeKind::Normal)
            || !branch_successors.iter().any(|(_, to)| to == &entries[0])
            || !branch_successors.iter().any(|(_, to)| to == &entries[1])
            || entries[0] == entries[1]
            || entries[1].bci() != taken_target
            || entries[1].path() != branch.path()
        {
            return Ok(None);
        }
        for prefix in _prefix {
            if prefix == branch || shape.blocks.contains(prefix) {
                return Ok(None);
            }
        }
    }

    for leaf in &shape.leaves {
        for (index, block) in leaf.iter().enumerate() {
            let expected = leaf.get(index + 1).unwrap_or(join);
            let Some(outgoing) = outgoing.get(block) else {
                return Ok(None);
            };
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                u64::try_from(outgoing.len()).unwrap_or(u64::MAX),
                Some(block.bci()),
            )?;
            if outgoing.len() != 1
                || outgoing[0].0 != CanonicalEdgeKind::Normal
                || &outgoing[0].1 != expected
            {
                return Ok(None);
            }
        }
    }
    let actual_join_predecessors: BTreeSet<_> = incoming
        .get(join)
        .into_iter()
        .flatten()
        .filter(|(kind, _)| *kind == CanonicalEdgeKind::Normal)
        .map(|(_, from)| from.clone())
        .collect();
    if actual_join_predecessors != expected_join_predecessors {
        return Ok(None);
    }

    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(ssa.phis().len()).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(
            ssa.phis()
                .iter()
                .map(|phi| phi.inputs().len())
                .sum::<usize>(),
        )
        .unwrap_or(u64::MAX)
        .saturating_mul(3),
        Some(*branch_bci),
    )?;
    let stack_phis: Vec<_> = ssa
        .phis()
        .iter()
        .filter(|phi| phi.block() == join && matches!(phi.slot(), Slot::Stack(_)))
        .collect();
    let varying: Vec<_> = stack_phis
        .iter()
        .copied()
        .filter(|phi| {
            phi.inputs()
                .first()
                .is_none_or(|first| phi.inputs().iter().any(|input| input != first))
        })
        .collect();
    let [phi] = varying.as_slice() else {
        return Ok(None);
    };
    if phi.inputs().len() != shape.leaves.len()
        || stack_phis.iter().any(|other| {
            other.value() != phi.value()
                && other
                    .inputs()
                    .iter()
                    .any(|input| Some(input) != other.inputs().first())
        })
    {
        return Ok(None);
    }
    let Slot::Stack(_) = phi.slot() else {
        return Ok(None);
    };
    let phi_value = ssa.value(phi.value());
    if phi_value.replaced_by().is_some()
        || !matches!(phi_value.def(), Definition::Phi { block, slot } if block == join && *slot == phi.slot())
    {
        return Ok(None);
    }
    let mut leaves = BTreeMap::new();
    let mut input_values = BTreeSet::new();
    let mut terminal_values: BTreeMap<ValueId, Vec<CanonicalBlockId>> = BTreeMap::new();
    let membership_size = shape.leaves.iter().map(Vec::len).sum::<usize>();
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(membership_size).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    let terminal_membership: BTreeMap<_, BTreeSet<_>> = shape
        .leaves
        .iter()
        .map(|leaf| {
            (
                leaf.last().expect("nonempty leaf").clone(),
                leaf.iter().cloned().collect(),
            )
        })
        .collect();
    for leaf in &shape.leaves {
        let terminal = leaf.last().expect("nonempty leaf");
        let Some(block) = ssa.block(terminal) else {
            return Ok(None);
        };
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(block.exit().len()).unwrap_or(u64::MAX),
            Some(terminal.bci()),
        )?;
        for (slot, value) in block.exit() {
            if *slot == phi.slot() {
                terminal_values
                    .entry(*value)
                    .or_default()
                    .push(terminal.clone());
            }
        }
    }
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(phi.inputs().len()).unwrap_or(u64::MAX),
        Some(*branch_bci),
    )?;
    for input in phi.inputs() {
        let PhiInput::Value(value) = input else {
            return Ok(None);
        };
        if !input_values.insert(*value) {
            return Ok(None);
        }
        let Some([terminal]) = terminal_values.get(value).map(Vec::as_slice) else {
            return Ok(None);
        };
        let Definition::Instruction { block, .. } = ssa.value(*value).def() else {
            return Ok(None);
        };
        if !terminal_membership.contains_key(terminal) {
            return Ok(None);
        }
        if !terminal_membership
            .get(terminal)
            .is_some_and(|members| members.contains(block))
            || ssa.value(*value).uses().len() != 1
            || ssa.value(*value).uses()[0].block() != join
            || ssa.value(*value).uses()[0].bci().is_some()
        {
            return Ok(None);
        }
        leaves.insert(terminal.clone(), *value);
    }
    if leaves.len() != shape.leaves.len() || input_values.len() != shape.leaves.len() {
        return Ok(None);
    }
    let [phi_use] = phi_value.uses() else {
        return Ok(None);
    };
    let Some(consumer_bci) = phi_use.bci() else {
        return Ok(None);
    };
    let Some(join_block) = ssa.block(join) else {
        return Ok(None);
    };
    let consumer_scan = join_block
        .instructions()
        .iter()
        .map(|instruction| instruction.reads().len().saturating_add(1))
        .sum::<usize>();
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(consumer_scan).unwrap_or(u64::MAX),
        Some(consumer_bci),
    )?;
    if phi_use.block() != join
        || join_block
            .instructions()
            .iter()
            .filter(|instruction| instruction.bci() == consumer_bci)
            .flat_map(|instruction| instruction.reads().iter())
            .filter(|(_, value)| *value == phi.value())
            .count()
            != 1
    {
        return Ok(None);
    }
    Ok(Some(ConditionalTreeProof {
        branch_bci: *branch_bci,
        join: join.clone(),
        phi: phi.value(),
        leaves,
        consumer_bci,
    }))
}

/// A previously joined argument may remain in its exact stack slot while the next independently
/// proved conditional computes the following argument. The final same-value Phi is trivial in SSA:
/// its instruction use has moved to the earlier value, but its operand use remains recorded.
pub(crate) fn prove_carried_conditional_use(
    value: ValueId,
    slot: Slot,
    next: &ConditionalValueProof,
    next_region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    budget: &mut Budget,
) -> Result<Option<u32>, StopReason> {
    let Region::If {
        prefix,
        then_arm,
        else_arm,
        ..
    } = next_region
    else {
        return Ok(None);
    };
    let (
        Region::Straight {
            blocks: then_blocks,
        },
        Region::Straight {
            blocks: else_blocks,
        },
    ) = (then_arm.as_ref(), else_arm.as_ref())
    else {
        return Ok(None);
    };
    if !prefix.is_empty() || next.join == next.branch {
        return Ok(None);
    }
    let Some(branch_block) = ssa.block(&next.branch) else {
        return Ok(None);
    };
    if !branch_block.exit().contains(&(slot, value)) {
        return Ok(None);
    }
    let mut arm_blocks = then_blocks.iter().chain(else_blocks.iter());
    for block in &mut arm_blocks {
        poll(budget, Some(block.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(block.bci()),
        )?;
        let Some(names) = ssa.block(block) else {
            return Ok(None);
        };
        if !names.entry().contains(&(slot, value))
            || !names.exit().contains(&(slot, value))
            || names.instructions().iter().any(|instruction| {
                instruction.reads().iter().any(|(_, read)| *read == value)
                    || instruction
                        .writes()
                        .iter()
                        .any(|(written, _)| *written == slot)
            })
        {
            return Ok(None);
        }
    }
    // The following conditional's ordinary proof closes its branch and both arms. Recheck the
    // physical predecessor set at the same-value merge: every incoming edge must hand the same
    // original SSA identity to the same stack slot.
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(canonical.edges().len().saturating_add(ssa.phis().len())).unwrap_or(u64::MAX),
        Some(next.consumer_bci),
    )?;
    let incoming = canonical
        .edges()
        .iter()
        .filter(|edge| edge.to() == &next.join)
        .collect::<Vec<_>>();
    if incoming.len() != 2
        || incoming.iter().any(|edge| {
            edge.kind() != CanonicalEdgeKind::Normal
                || !then_blocks
                    .iter()
                    .chain(else_blocks)
                    .any(|block| block == edge.from())
                || !ssa
                    .block(edge.from())
                    .is_some_and(|block| block.exit().contains(&(slot, value)))
        })
    {
        return Ok(None);
    }
    let Some(forward_phi) = ssa
        .phis()
        .iter()
        .find(|phi| phi.block() == &next.join && phi.slot() == slot)
    else {
        return Ok(None);
    };
    if forward_phi.inputs() != [PhiInput::Value(value), PhiInput::Value(value)]
        || ssa.value(forward_phi.value()).replaced_by() != Some(value)
        || !ssa.value(forward_phi.value()).uses().is_empty()
    {
        return Ok(None);
    }
    let Some(final_block) = ssa.block(&next.join) else {
        return Ok(None);
    };
    if !final_block.entry().contains(&(slot, value)) {
        return Ok(None);
    }
    let uses = ssa.value(value).uses();
    if uses.len() != 3
        || uses
            .iter()
            .filter(|usage| usage.block() == &next.join && usage.bci().is_none())
            .count()
            != 2
    {
        return Ok(None);
    }
    let Some(consumer_bci) = uses.iter().find_map(|usage| {
        (usage.block() == &next.join)
            .then_some(usage.bci())
            .flatten()
    }) else {
        return Ok(None);
    };
    if consumer_bci < next.consumer_bci {
        return Ok(None);
    }
    // Ensure `slot` stays intact in `next.join` until `consumer_bci` reads `(slot, value)` once.
    let mut consumer_reads = 0usize;
    for instruction in final_block.instructions() {
        if instruction.bci() < consumer_bci {
            if instruction
                .writes()
                .iter()
                .any(|(written_slot, _)| *written_slot == slot)
            {
                return Ok(None);
            }
        } else if instruction.bci() == consumer_bci {
            consumer_reads += instruction
                .reads()
                .iter()
                .filter(|(read_slot, read_value)| *read_slot == slot && *read_value == value)
                .count();
        }
    }
    if consumer_reads != 1 {
        return Ok(None);
    }
    Ok(Some(consumer_bci))
}

/// A saved stack producer carried through one complete, top-level forward diamond.
/// This is separate from concatenation cuts: its producer must stay before the test.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ForwardConditionalCarry {
    pub(crate) producer: u32,
    pub(crate) consumer: u32,
    pub(crate) join: CanonicalBlockId,
}

#[derive(Clone, Copy)]
pub(crate) struct ForwardCarryIr<'a> {
    pub(crate) canonical: &'a CanonicalCfg,
    pub(crate) ssa: &'a SsaTable,
    pub(crate) operations: &'a Operations,
    pub(crate) code: &'a MethodCodeFacts,
}

pub(crate) fn prove_forward_conditional_carry(
    value: ValueId,
    regions: &[Region],
    folded: Option<ValueId>,
    ir: ForwardCarryIr<'_>,
    budget: &mut Budget,
) -> Result<Option<ForwardConditionalCarry>, StopReason> {
    let ForwardCarryIr {
        canonical,
        ssa,
        operations,
        code,
    } = ir;
    let Some(
        region @ Region::If {
            branch,
            branch_bci,
            then_arm,
            else_arm,
            join: Some(join),
            ..
        },
    ) = regions.first()
    else {
        return Ok(None);
    };
    let Some(Region::Straight { blocks }) = regions.get(1) else {
        return Ok(None);
    };
    let is_string_builder_ref = matches!(
        ssa.value(value).ty(),
        Value::Ref(RefType::Named { name, .. })
            if matches!(
                name.as_slice(),
                b"Ljava/lang/StringBuilder;"
                    | b"Ljava/lang/StringBuffer;"
                    | b"java/lang/StringBuilder"
                    | b"java/lang/StringBuffer"
            )
    );
    if blocks.first() != Some(join)
        || code.exception_handler_count != 0
        || folded.is_none()
        || ssa.value(value).uses().len() != 3
        || is_string_builder_ref
        || matches!(
            ssa.value(value).ty(),
            Value::Top
                | Value::Uninitialized { .. }
                | Value::UninitializedThis
                | Value::ReturnAddress
        )
    {
        return Ok(None);
    }
    let (
        Region::Straight {
            blocks: then_blocks,
        },
        Region::Straight {
            blocks: else_blocks,
        },
    ) = (then_arm.as_ref(), else_arm.as_ref())
    else {
        return Ok(None);
    };
    if then_blocks.len() != 1 || else_blocks.len() != 1 {
        return Ok(None);
    }
    let Definition::Instruction {
        block,
        bci: producer,
    } = ssa.value(value).def()
    else {
        return Ok(None);
    };
    if block != branch || producer >= branch_bci {
        return Ok(None);
    }
    poll(budget, Some(*producer))?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(
            canonical
                .edges()
                .len()
                .saturating_add(canonical.blocks().len()),
        )
        .unwrap_or(u64::MAX),
        Some(*producer),
    )?;
    let diamond = [branch, &then_blocks[0], &else_blocks[0], join];
    if diamond.iter().any(|b| !b.path().is_empty())
        || regions[2..]
            .iter()
            .any(|later| later.blocks().iter().any(|b| diamond.contains(b)))
        || canonical.edges().iter().any(|edge| {
            diamond.contains(&edge.from())
                && (edge.kind() != CanonicalEdgeKind::Normal
                    || (diamond.contains(&edge.to()) && edge.from().bci() >= edge.to().bci()))
        })
    {
        return Ok(None);
    }
    let Some(branch_names) = ssa.block(branch) else {
        return Ok(None);
    };
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(branch_names.instructions().len()).unwrap_or(u64::MAX),
        Some(*producer),
    )?;
    let Some(instruction) = branch_names
        .instructions()
        .iter()
        .find(|instruction| instruction.bci() == *producer)
    else {
        return Ok(None);
    };
    let [(slot @ Slot::Stack(_), written)] = instruction.writes() else {
        return Ok(None);
    };
    if *written != value {
        return Ok(None);
    }
    let ConditionalValueAttempt::Proved(proof) =
        prove_conditional_value(region, canonical, ssa, operations, budget)?
    else {
        return Ok(None);
    };
    if folded != Some(proof.phi) || proof.join != *join {
        return Ok(None);
    }
    let Some(consumer_bci) =
        prove_carried_conditional_use(value, *slot, &proof, region, canonical, ssa, budget)?
    else {
        return Ok(None);
    };
    // Never hoist a saved binding in front of a `this(...)` / `super(...)` constructor delegation.
    if let Some(Operation::Invoke(call)) = operations.get(consumer_bci)
        && call.name() == "<init>"
        && ssa.block(join).is_some_and(|join_block| {
            join_block
                .instructions()
                .iter()
                .find(|i| i.bci() == consumer_bci)
                .is_some_and(|i| {
                    i.reads()
                        .iter()
                        .any(|(_, v)| matches!(ssa.value(*v).ty(), Value::UninitializedThis))
                })
        })
    {
        return Ok(None);
    }
    charge(budget, CountedBudgetDimension::IrItems, 1, Some(*producer))?;
    // A ledger observer can cancel after the permitted charge completes. Observe it before
    // returning a certificate, without changing the ledger's acquired-permit semantics.
    poll(budget, Some(*producer))?;
    Ok(Some(ForwardConditionalCarry {
        producer: *producer,
        consumer: consumer_bci,
        join: join.clone(),
    }))
}

/// Checks either shared-producer diamond without changing the complete-quote fallback.
/// The charge covers two bounded edge passes, all SSA instructions and phis, plus their local
/// value walks. A refusal never stores a partial expression or suppresses a region instruction.
#[allow(dead_code)] // task 1.3 consumes the proof; task 1.2 keeps the complete quote
pub(crate) fn prove_short_circuit_value(
    region: &Region,
    canonical: &CanonicalCfg,
    ssa: &SsaTable,
    operations: &Operations,
    return_type: Option<&Type>,
    budget: &mut Budget,
) -> Result<ShortCircuitValueAttempt, StopReason> {
    let Region::ShortCircuitValue {
        prefix,
        tests,
        gateways,
        true_producer,
        false_producer,
        consumer,
        consumer_bci,
        tail,
        ..
    } = region
    else {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::NotShortCircuit,
        ));
    };
    let Some((_, first_bci)) = tests.first() else {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Edges,
        ));
    };
    let at = Some(*first_bci);
    poll(budget, at)?;
    let instruction_count = ssa
        .blocks()
        .iter()
        .map(|block| block.instructions().len())
        .sum::<usize>();
    let operand_count = ssa
        .blocks()
        .iter()
        .flat_map(|block| block.instructions())
        .map(|instruction| {
            instruction
                .reads()
                .len()
                .saturating_add(instruction.writes().len())
        })
        .sum::<usize>();
    let scan_items = canonical
        .edges()
        .len()
        .saturating_mul(2)
        .saturating_add(instruction_count.saturating_mul(3))
        .saturating_add(operand_count.saturating_mul(2))
        .saturating_add(ssa.phis().len().saturating_mul(2))
        .saturating_add(ssa.blocks().len().saturating_mul(5))
        .saturating_add(tests.len().saturating_mul(8))
        .saturating_add(gateways.len().saturating_mul(8))
        .saturating_add(tests.len().saturating_mul(tests.len()).saturating_mul(4))
        .saturating_add(32);
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(scan_items).unwrap_or(u64::MAX),
        at,
    )?;
    if tests.len() < 2 || tests.len() > MAX_VALUE_DEPTH {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Edges,
        ));
    }
    let mut members = tests.iter().map(|(block, _)| block).collect::<Vec<_>>();
    members.extend(gateways.iter().map(|(block, _)| block));
    members.extend([true_producer, false_producer, consumer]);
    if members
        .iter()
        .enumerate()
        .any(|(index, block)| members[index + 1..].contains(block))
    {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Edges,
        ));
    }
    let mut incoming: BTreeMap<&CanonicalBlockId, Vec<&CanonicalBlockId>> = BTreeMap::new();
    let mut outgoing: BTreeMap<&CanonicalBlockId, Vec<&CanonicalBlockId>> = BTreeMap::new();
    for edge in canonical.edges() {
        if members.contains(&edge.from()) || members.contains(&edge.to()) {
            if edge.kind() != CanonicalEdgeKind::Normal {
                return Ok(ShortCircuitValueAttempt::Refused(
                    ShortCircuitValueRefusal::Edges,
                ));
            }
            if members.contains(&edge.from()) {
                outgoing.entry(edge.from()).or_default().push(edge.to());
            }
            if members.contains(&edge.to()) {
                incoming.entry(edge.to()).or_default().push(edge.from());
            }
        }
    }
    let same = |actual: Option<&Vec<&CanonicalBlockId>>, expected: &[&CanonicalBlockId]| {
        actual.is_some_and(|actual| {
            actual.len() == expected.len()
                && expected
                    .iter()
                    .all(|block| actual.iter().filter(|item| *item == block).count() == 1)
        })
    };
    let Region::ShortCircuitValue { test_edges, .. } = region else {
        unreachable!()
    };
    if test_edges.len() != tests.len() {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Edges,
        ));
    }
    for ((block, _), (fallthrough, taken)) in tests.iter().zip(test_edges) {
        if !same(outgoing.get(block), &[fallthrough, taken])
            || block.path() != fallthrough.path()
            || block.path() != taken.path()
            || fallthrough.bci() <= block.bci()
            || taken.bci() <= block.bci()
        {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Edges,
            ));
        }
    }
    for (block, _) in tests.iter().skip(1) {
        let mut expected = tests
            .iter()
            .zip(test_edges)
            .filter(|(_, (fallthrough, taken))| fallthrough == block || taken == block)
            .map(|((predecessor, _), _)| predecessor)
            .collect::<Vec<_>>();
        expected.extend(
            gateways
                .iter()
                .filter(|(_, successor)| successor == block)
                .map(|(gateway, _)| gateway),
        );
        if expected.is_empty() || !same(incoming.get(block), &expected) {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Edges,
            ));
        }
    }
    for (gateway, successor) in gateways {
        let mut expected = tests
            .iter()
            .zip(test_edges)
            .filter(|(_, (fallthrough, taken))| fallthrough == gateway || taken == gateway)
            .map(|((predecessor, _), _)| predecessor)
            .collect::<Vec<_>>();
        expected.extend(
            gateways
                .iter()
                .filter(|(_, target)| target == gateway)
                .map(|(prior, _)| prior),
        );
        let Some(gateway_ssa) = ssa.block(gateway) else {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::MissingSsa,
            ));
        };
        let [transfer] = gateway_ssa.instructions() else {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Edges,
            ));
        };
        if expected.len() != 1
            || !same(incoming.get(gateway), &expected)
            || !same(outgoing.get(gateway), &[successor])
            || successor.bci() <= gateway.bci()
            || successor.path() != gateway.path()
            || !matches!(transfer.opcode(), 0xa7 | 0xc8)
            || !matches!(operations.get(transfer.bci()), Some(Operation::Transfer))
            || !transfer.reads().is_empty()
            || !transfer.writes().is_empty()
        {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Edges,
            ));
        }
    }
    for producer in [true_producer, false_producer] {
        let mut expected = tests
            .iter()
            .zip(test_edges)
            .filter(|(_, (fallthrough, taken))| fallthrough == producer || taken == producer)
            .map(|((predecessor, _), _)| predecessor)
            .collect::<Vec<_>>();
        expected.extend(
            gateways
                .iter()
                .filter(|(_, successor)| successor == producer)
                .map(|(gateway, _)| gateway),
        );
        if expected.is_empty()
            || !same(incoming.get(producer), &expected)
            || !same(outgoing.get(producer), &[consumer])
        {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Edges,
            ));
        }
    }
    // A composed continuation owns the consumer block's own two-way branch, so the block's two
    // outgoing edges are the continuation's arms and not a second consumer of this value.
    let consumer_branch_delegated = !tail.is_empty();
    if !same(incoming.get(consumer), &[true_producer, false_producer])
        || (outgoing.get(consumer).is_some_and(|edges| edges.len() > 1)
            && !consumer_branch_delegated)
    {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Edges,
        ));
    }

    let (Some(true_ssa), Some(false_ssa), Some(consumer_ssa)) = (
        ssa.block(true_producer),
        ssa.block(false_producer),
        ssa.block(consumer),
    ) else {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::MissingSsa,
        ));
    };
    for (index, ((block, branch_bci), (fallthrough, taken))) in
        tests.iter().zip(test_edges).enumerate()
    {
        let Some(block_ssa) = ssa.block(block) else {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::MissingSsa,
            ));
        };
        let Some((comparison, target)) =
            operations.get(*branch_bci).and_then(Operation::comparison)
        else {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Test,
            ));
        };
        if target != taken.bci()
            || block.path() != taken.path()
            || block.path() != fallthrough.path()
            || block_ssa.instructions().last().map(SsaInstruction::bci) != Some(*branch_bci)
        {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Test,
            ));
        }
        let Some(branch_instruction) = block_ssa.instructions().last() else {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Test,
            ));
        };
        let instruction_index: HashMap<_, _> = block_ssa
            .instructions()
            .iter()
            .map(|instruction| (instruction.bci(), instruction))
            .collect();
        if block_ssa.instructions().iter().any(|instruction| {
            matches!(
                operations.get(instruction.bci()),
                Some(Operation::Duplicate)
            )
        }) {
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(block_ssa.instructions().len() + ssa.effects().instructions().len())
                    .unwrap_or(u64::MAX),
                Some(*branch_bci),
            )?;
        }
        if instruction_index.len() != block_ssa.instructions().len() {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Test,
            ));
        }
        let mut dependencies = HashSet::new();
        let mut active = HashSet::new();
        if branch_instruction.reads().len() != if comparison.reads_two() { 2 } else { 1 }
            || branch_instruction
                .reads()
                .iter()
                .any(|(slot, _)| !matches!(slot, Slot::Stack(_)))
        {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Test,
            ));
        }
        let view = ShortCircuitBlockView {
            block,
            instruction_index: &instruction_index,
            ssa,
            operations,
        };
        let mut trace = ShortCircuitTraceState {
            dependencies: &mut dependencies,
            active: &mut active,
        };
        for (_, value) in branch_instruction.reads() {
            if !short_circuit_test_sources(&view, &mut trace, *value, 0, *branch_bci) {
                return Ok(ShortCircuitValueAttempt::Refused(
                    ShortCircuitValueRefusal::TestEffect,
                ));
            }
        }
        let first_test_bci = dependencies.iter().copied().min().unwrap_or(*branch_bci);
        if block_ssa
            .instructions()
            .iter()
            .filter(|instruction| {
                instruction.bci() >= first_test_bci && instruction.bci() < *branch_bci
            })
            .any(|instruction| !dependencies.contains(&instruction.bci()))
            || (index > 0
                && block_ssa.instructions().iter().any(|instruction| {
                    instruction.bci() < *branch_bci && !dependencies.contains(&instruction.bci())
                }))
        {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::TestEffect,
            ));
        }
    }

    let int_return = return_type == Some(&Type::Int);
    let producer = |block: &CanonicalBlockId, names: &jarde_jvm::method_ir::SsaBlock, expected| {
        let (first, tail) = names.instructions().split_first()?;
        if !matches!(operations.get(first.bci()), Some(Operation::Push(ConstantValue::Int(value))) if int_return || *value == expected)
            || !tail.iter().all(|instruction| {
                matches!(operations.get(instruction.bci()), Some(Operation::Transfer))
                    && instruction.reads().is_empty()
                    && instruction.writes().is_empty()
            })
        {
            return None;
        }
        let [(Slot::Stack(depth), value)] = first.writes() else {
            return None;
        };
        if !matches!(ssa.value(*value).def(), Definition::Instruction { block: origin, bci } if origin == block && *bci == first.bci())
            || ssa.value(*value).replaced_by().is_some()
            || !matches!(ssa.value(*value).uses(), [usage] if usage.block() == consumer && usage.bci().is_none())
        {
            return None;
        }
        Some((*depth, *value))
    };
    let (Some((true_depth, true_value)), Some((false_depth, false_value))) = (
        producer(true_producer, true_ssa, 1),
        producer(false_producer, false_ssa, 0),
    ) else {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Producer,
        ));
    };
    if true_value == false_value || true_depth != false_depth {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Producer,
        ));
    }
    let slot = Slot::Stack(true_depth);
    if true_ssa
        .exit()
        .iter()
        .filter(|(s, _)| *s == slot)
        .map(|(_, v)| *v)
        .collect::<Vec<_>>()
        != [true_value]
        || false_ssa
            .exit()
            .iter()
            .filter(|(s, _)| *s == slot)
            .map(|(_, v)| *v)
            .collect::<Vec<_>>()
            != [false_value]
    {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Producer,
        ));
    }
    let stack_phis: Vec<_> = ssa
        .phis()
        .iter()
        .filter(|phi| {
            phi.block() == consumer
                && matches!(phi.slot(), Slot::Stack(_))
                && ssa.value(phi.value()).replaced_by().is_none()
        })
        .collect();
    let [phi] = stack_phis.as_slice() else {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Phi,
        ));
    };
    let phi_value = ssa.value(phi.value());
    if phi.slot() != slot
        || phi.inputs().len() != 2
        || phi_value.replaced_by().is_some()
        || !matches!(phi_value.def(), Definition::Phi { block, slot: phi_slot } if block == consumer && *phi_slot == slot)
        || !consumer_ssa.entry().contains(&(slot, phi.value()))
    {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Phi,
        ));
    }
    // SSA does not promise that the Phi operand vector follows canonical edge order. Match each
    // operand to exactly one predecessor's exit at this same stack depth, then require both sides.
    let mut matched = [false, false];
    for input in phi.inputs() {
        let PhiInput::Value(value) = input else {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Phi,
            ));
        };
        let predecessors = [(true_ssa, true_value), (false_ssa, false_value)];
        let matches: Vec<_> = predecessors
            .iter()
            .enumerate()
            .filter_map(|(index, (predecessor, _))| {
                predecessor
                    .exit()
                    .iter()
                    .any(|(exit_slot, exit_value)| *exit_slot == slot && exit_value == value)
                    .then_some(index)
            })
            .collect();
        let [index] = matches.as_slice() else {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Phi,
            ));
        };
        if matched[*index] || *value != predecessors[*index].1 {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Phi,
            ));
        }
        matched[*index] = true;
    }
    if !matched.into_iter().all(|side| side) {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Phi,
        ));
    }
    let [reader] = phi_value.uses() else {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Consumer,
        ));
    };
    let Some(first_consumer) = consumer_ssa.instructions().first() else {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Consumer,
        ));
    };
    let instance_receiver = match first_consumer.reads() {
        [(value_slot, value), (Slot::Stack(0), receiver)]
            if first_consumer.opcode() == 0xb5
                && *value_slot == slot
                && *value == phi.value()
                && slot == Slot::Stack(1) =>
        {
            Some(*receiver)
        }
        _ => None,
    };
    let array_operands = match first_consumer.reads() {
        [
            (Slot::Stack(2), value),
            (Slot::Stack(1), index),
            (Slot::Stack(0), array),
        ] if first_consumer.opcode() == 0x54 && slot == Slot::Stack(2) && *value == phi.value() => {
            Some((*array, *index))
        }
        _ => None,
    };
    if reader.block() != consumer
        || reader.bci() != Some(*consumer_bci)
        || first_consumer.bci() != *consumer_bci
        || (first_consumer.reads() != [(slot, phi.value())]
            && instance_receiver.is_none()
            && array_operands.is_none())
    {
        return Ok(ShortCircuitValueAttempt::Refused(
            ShortCircuitValueRefusal::Consumer,
        ));
    }
    let consumer = match (first_consumer.opcode(), operations.get(*consumer_bci)) {
        (0x54, Some(Operation::ArrayStore { .. })) => {
            let Some((array, index)) = array_operands else {
                return Ok(ShortCircuitValueAttempt::Refused(
                    ShortCircuitValueRefusal::Consumer,
                ));
            };
            if !prefix.is_empty()
                || !first_consumer.writes().is_empty()
                || array_element(ssa, operations, array, None) != Some(Type::Boolean)
                || !short_circuit_array_operands(
                    array,
                    index,
                    &tests[0].0,
                    *first_bci,
                    consumer,
                    *consumer_bci,
                    ssa,
                    operations,
                    budget,
                )?
            {
                return Ok(ShortCircuitValueAttempt::Refused(
                    ShortCircuitValueRefusal::Consumer,
                ));
            }
            ShortCircuitConsumer::BooleanArray(array, index)
        }
        (
            0xb3,
            Some(Operation::Field {
                access: FieldAccess::Write,
                is_static: true,
                owner,
                name,
                descriptor,
            }),
        ) if descriptor.0.as_slice() == b"Z" && !owner.0.is_empty() && !name.0.is_empty() => {
            ShortCircuitConsumer::Field(owner.clone(), name.clone(), descriptor.clone())
        }
        (
            0xb5,
            Some(Operation::Field {
                access: FieldAccess::Write,
                is_static: false,
                owner,
                name,
                descriptor,
            }),
        ) if descriptor.0.as_slice() == b"Z" && !owner.0.is_empty() && !name.0.is_empty() => {
            let Some(receiver) = instance_receiver else {
                return Ok(ShortCircuitValueAttempt::Refused(
                    ShortCircuitValueRefusal::Consumer,
                ));
            };
            let source = ssa.value(receiver);
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(
                    source
                        .uses()
                        .len()
                        .saturating_add(ssa.phis().len())
                        .saturating_add(ssa.phis().iter().fold(0usize, |count, merge| {
                            count.saturating_add(merge.inputs().len())
                        })),
                )
                .unwrap_or(u64::MAX),
                Some(*consumer_bci),
            )?;
            let direct_uses = source
                .uses()
                .iter()
                .filter(|use_| use_.bci().is_some())
                .collect::<Vec<_>>();
            let trivial_merges = ssa
                .phis()
                .iter()
                .filter(|merge| {
                    merge.slot() == Slot::Stack(0)
                        && ssa.value(merge.value()).replaced_by() == Some(receiver)
                        && merge.inputs().iter().all(
                            |input| matches!(input, PhiInput::Value(value) if *value == receiver),
                        )
                })
                .map(|merge| merge.block())
                .collect::<BTreeSet<_>>();
            let only_trivial_stack_merges = source
                .uses()
                .iter()
                .filter(|use_| use_.bci().is_none())
                .all(|use_| trivial_merges.contains(use_.block()));
            if source.replaced_by().is_some()
                || !matches!(direct_uses.as_slice(), [use_] if use_.block() == consumer && use_.bci() == Some(*consumer_bci))
                || !only_trivial_stack_merges
                || !matches!(source.def(), Definition::Instruction { block, bci } if (prefix.contains(block) || block == &tests[0].0) && *bci < *first_bci)
                || !first_consumer.writes().is_empty()
            {
                return Ok(ShortCircuitValueAttempt::Refused(
                    ShortCircuitValueRefusal::Consumer,
                ));
            }
            ShortCircuitConsumer::InstanceField(
                owner.clone(),
                name.clone(),
                descriptor.clone(),
                receiver,
            )
        }
        (0xb5, _) => {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Field,
            ));
        }
        (0xb3, _) => {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Field,
            ));
        }
        (0xac, Some(Operation::Return))
            if matches!(return_type, Some(Type::Boolean | Type::Int))
                && consumer_ssa.instructions().len() == 1
                && first_consumer.writes().is_empty()
                && (return_type != Some(&Type::Int) || !outgoing.contains_key(consumer)) =>
        {
            ShortCircuitConsumer::Return
        }
        (0xb8, Some(Operation::Invoke(target)))
            if target.kind() == InvokeKind::Static
                && !target.is_interface_reference()
                && target.descriptor() == "(Z)V"
                && !target.owner().is_empty()
                && !target.name().is_empty()
                && first_consumer.writes().is_empty() =>
        {
            ShortCircuitConsumer::Invoke(target.clone())
        }
        (0x36 | 0x3b..=0x3e, Some(Operation::Store { slot })) if matches!(first_consumer.writes(), [(Slot::Local(written_slot), _)] if written_slot == slot) =>
        {
            let [(Slot::Local(_), written)] = first_consumer.writes() else {
                unreachable!("the store's sole local write was checked")
            };
            ShortCircuitConsumer::Local(*slot, *written)
        }
        _ => {
            return Ok(ShortCircuitValueAttempt::Refused(
                ShortCircuitValueRefusal::Consumer,
            ));
        }
    };
    Ok(ShortCircuitValueAttempt::Proved(ShortCircuitValueProof {
        test_bcis: tests.iter().map(|(_, bci)| *bci).collect(),
        true_producer: true_value,
        false_producer: false_value,
        phi: phi.value(),
        stack_depth: true_depth,
        consumer_bci: *consumer_bci,
        consumer,
    }))
}

/// A retained array target may be inlined into the final assignment only when its two
/// expression trees are disjoint, single-use prefixes of the first test block. This preserves
/// the bytecode's array -> index -> RHS evaluation order even when either tree contains a call.
#[allow(clippy::too_many_arguments)]
pub(crate) fn short_circuit_array_source(
    value: ValueId,
    reader_block: &CanonicalBlockId,
    reader_bci: u32,
    source_block: &CanonicalBlockId,
    first_test_bci: u32,
    root: bool,
    root_stack: u32,
    ssa: &SsaTable,
    operations: &Operations,
    bcis: &mut BTreeSet<u32>,
    active: &mut BTreeSet<ValueId>,
    budget: &mut Budget,
    depth: usize,
) -> Result<bool, StopReason> {
    if depth > MAX_VALUE_DEPTH || !active.insert(value) {
        return Ok(false);
    }
    poll(budget, Some(reader_bci))?;
    charge(budget, CountedBudgetDimension::IrItems, 1, Some(reader_bci))?;
    let facts = ssa.value(value);
    let direct_uses = facts
        .uses()
        .iter()
        .filter(|usage| usage.bci().is_some())
        .collect::<Vec<_>>();
    let trivial_merges = if root {
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(ssa.phis().len()).unwrap_or(u64::MAX),
            Some(reader_bci),
        )?;
        ssa.phis()
            .iter()
            .filter(|merge| {
                merge.slot() == Slot::Stack(root_stack)
                    && ssa.value(merge.value()).replaced_by() == Some(value)
                    && merge.inputs().iter().all(|input| {
                        matches!(input, PhiInput::Value(input_value) if *input_value == value)
                    })
            })
            .map(|merge| merge.block())
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let uses_match = matches!(direct_uses.as_slice(), [usage]
        if usage.block() == reader_block && usage.bci() == Some(reader_bci))
        && facts
            .uses()
            .iter()
            .filter(|usage| usage.bci().is_none())
            .all(|usage| root && trivial_merges.contains(usage.block()));
    let result = if uses_match && facts.replaced_by().is_none() {
        match facts.def() {
            Definition::Instruction { block, bci }
                if block == source_block && *bci < first_test_bci =>
            {
                let Some(instruction) = ssa
                    .block(block)
                    .and_then(|names| instruction_in_block(names, *bci))
                else {
                    active.remove(&value);
                    return Ok(false);
                };
                let expression = matches!(
                    operations.get(*bci),
                    Some(
                        Operation::Push(_)
                            | Operation::Load { .. }
                            | Operation::Arithmetic { .. }
                            | Operation::Shift { .. }
                            | Operation::Bitwise { .. }
                            | Operation::Negate
                            | Operation::PrimitiveConversion { .. }
                            | Operation::ArrayLoad
                            | Operation::ArrayElementLoad { .. }
                            | Operation::ArrayLength
                            | Operation::NewArray { .. }
                            | Operation::CheckCast { .. }
                            | Operation::InstanceOf { .. }
                    )
                ) || matches!(
                    operations.get(*bci),
                    Some(Operation::Field {
                        access: FieldAccess::Read,
                        ..
                    })
                ) || matches!(operations.get(*bci), Some(Operation::Invoke(target))
                        if is_java_identifier(target.name()));
                if !expression
                    || !instruction
                        .writes()
                        .iter()
                        .any(|(_, written)| *written == value)
                    || !bcis.insert(*bci)
                {
                    false
                } else {
                    let mut complete = true;
                    for (_, operand) in stack_operands(instruction) {
                        complete &= short_circuit_array_source(
                            operand,
                            block,
                            *bci,
                            source_block,
                            first_test_bci,
                            false,
                            root_stack,
                            ssa,
                            operations,
                            bcis,
                            active,
                            budget,
                            depth + 1,
                        )?;
                    }
                    complete
                }
            }
            _ => false,
        }
    } else {
        false
    };
    active.remove(&value);
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn short_circuit_array_operands(
    array: ValueId,
    index: ValueId,
    source_block: &CanonicalBlockId,
    first_test_bci: u32,
    consumer_block: &CanonicalBlockId,
    consumer_bci: u32,
    ssa: &SsaTable,
    operations: &Operations,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(block) = ssa.block(source_block) else {
        return Ok(false);
    };
    let mut array_bcis = BTreeSet::new();
    let mut index_bcis = BTreeSet::new();
    if !short_circuit_array_source(
        array,
        consumer_block,
        consumer_bci,
        source_block,
        first_test_bci,
        true,
        0,
        ssa,
        operations,
        &mut array_bcis,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !short_circuit_array_source(
        index,
        consumer_block,
        consumer_bci,
        source_block,
        first_test_bci,
        true,
        1,
        ssa,
        operations,
        &mut index_bcis,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !array_bcis.is_disjoint(&index_bcis)
        || array_bcis
            .last()
            .zip(index_bcis.first())
            .is_none_or(|(a, i)| a >= i)
    {
        return Ok(false);
    }
    let Some(branch) = instruction_in_block(block, first_test_bci) else {
        return Ok(false);
    };
    let instruction_index = block
        .instructions()
        .iter()
        .map(|instruction| (instruction.bci(), instruction))
        .collect::<HashMap<_, _>>();
    let mut test_bcis = HashSet::new();
    let view = ShortCircuitBlockView {
        block: source_block,
        instruction_index: &instruction_index,
        ssa,
        operations,
    };
    for (_, value) in branch.reads() {
        let mut active = HashSet::new();
        let mut trace = ShortCircuitTraceState {
            dependencies: &mut test_bcis,
            active: &mut active,
        };
        if !short_circuit_test_sources(&view, &mut trace, *value, 0, first_test_bci) {
            return Ok(false);
        }
    }
    if index_bcis
        .last()
        .zip(test_bcis.iter().min())
        .is_none_or(|(i, t)| i >= t)
    {
        return Ok(false);
    }
    for instruction in block
        .instructions()
        .iter()
        .take_while(|instruction| instruction.bci() < first_test_bci)
    {
        poll(budget, Some(instruction.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(instruction.bci()),
        )?;
        if !array_bcis.contains(&instruction.bci())
            && !index_bcis.contains(&instruction.bci())
            && !test_bcis.contains(&instruction.bci())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A test may inline only its own single-use value tree. Its remaining instructions are checked
/// by the caller, so an unrelated store, call, allocation or throw cannot disappear.
#[allow(clippy::too_many_arguments)] // keep the bounded walk's evidence explicit without storing mutable proof state
#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalAssignmentShape {
    pub(crate) duplicate: u32,
    pub(crate) store: u32,
    pub(crate) test: u32,
    pub(crate) source: ValueId,
    /// The copy the test reads: the value the consumer's text is written for.
    pub(crate) tested: ValueId,
    /// The copy the store takes: the value the assignment's right-hand side is written for.
    pub(crate) stored: ValueId,
    /// The value the store writes into the slot. Whether anything reads it is what decides how the
    /// dance is presented (`recover-dup-store-conditional`).
    pub(crate) written: ValueId,
    pub(crate) slot: u16,
    /// Whether an instruction of this slice can enter an exception handler. A presentation that
    /// *writes* the assignment refuses such a slice — the moved assignment would run on paths the
    /// bytecode did not run it on — while the eliminated presentation drops the store and writes
    /// nothing else, so it does not read this fact as a refusal. The caller decides, because only
    /// the store target's own readers decide which presentation the dance takes.
    pub(crate) enters_handler: bool,
}

/// The two physical copies have different, unique consumers. The source is immediately before
/// `dup`, the local store immediately after it, and only literal operands may follow before the
/// terminal test. A later lexical/type check decides whether this physical shape may be written as
/// Java, and the caller reads [`LocalAssignmentShape::enters_handler`] before it writes the
/// assignment anywhere.
pub(crate) fn local_assignment_at(
    ssa: &SsaTable,
    operations: &Operations,
    block: &CanonicalBlockId,
    duplicate_bci: u32,
    tested: ValueId,
    test_bci: u32,
) -> Option<LocalAssignmentShape> {
    let names = ssa.block(block)?;
    let instructions = names.instructions();
    let duplicate_pos = instructions
        .iter()
        .position(|instruction| instruction.bci() == duplicate_bci)?;
    let source_pos = duplicate_pos.checked_sub(1)?;
    let [source, duplicate, store] = instructions.get(source_pos..duplicate_pos + 2)? else {
        return None;
    };
    let test_pos = instructions
        .iter()
        .position(|instruction| instruction.bci() == test_bci)?;
    let test = &instructions[test_pos];
    if test_pos <= duplicate_pos + 1
        || test_pos + 1 != instructions.len()
        || duplicate.opcode() != 0x59
        || !matches!(operations.get(duplicate_bci), Some(Operation::Duplicate))
        || !matches!(operations.get(store.bci()), Some(Operation::Store { .. }))
        || operations
            .get(test_bci)
            .and_then(Operation::comparison)
            .is_none()
        || !instructions[duplicate_pos + 2..test_pos]
            .iter()
            .all(|instruction| {
                matches!(operations.get(instruction.bci()), Some(Operation::Push(_)))
            })
    {
        return None;
    }
    let duplicate_inputs = stack_operands(duplicate);
    let [(_, source_value)] = duplicate_inputs.as_slice() else {
        return None;
    };
    let source_value = *source_value;
    let duplicate_outputs = stack_outputs(duplicate);
    let [(_, first_copy), (_, second_copy)] = duplicate_outputs.as_slice() else {
        return None;
    };
    let store_inputs = stack_operands(store);
    let [(_, stored)] = store_inputs.as_slice() else {
        return None;
    };
    let [(Slot::Local(slot), written)] = store.writes() else {
        return None;
    };
    let store_copy = *stored;
    let tested_copy = if store_copy == *first_copy && tested == *second_copy {
        *second_copy
    } else if store_copy == *second_copy && tested == *first_copy {
        *first_copy
    } else {
        return None;
    };
    if first_copy == second_copy
        || !test
            .reads()
            .iter()
            .any(|(access, value)| matches!(access, Slot::Stack(_)) && *value == tested_copy)
        || !matches!(ssa.value(source_value).def(), Definition::Instruction { block: origin, bci } if origin == block && *bci == source.bci())
        || !matches!(ssa.value(tested_copy).def(), Definition::Instruction { block: origin, bci } if origin == block && *bci == duplicate_bci)
        || !matches!(ssa.value(store_copy).def(), Definition::Instruction { block: origin, bci } if origin == block && *bci == duplicate_bci)
        || !matches!(ssa.value(*written).def(), Definition::Instruction { block: origin, bci } if origin == block && *bci == store.bci())
        || [source_value, tested_copy, store_copy, *written]
            .iter()
            .any(|value| ssa.value(*value).replaced_by().is_some())
        || !single_use_at(ssa, source_value, block, duplicate_bci)
        || !single_use_at(ssa, store_copy, block, store.bci())
        || !single_use_at(ssa, tested_copy, block, test_bci)
    {
        return None;
    }
    let enters_handler = ssa.effects().instructions().iter().any(|effect| {
        effect.block() == block
            && source.bci() <= effect.bci()
            && effect.bci() <= test_bci
            && !effect.handlers().is_empty()
    });
    Some(LocalAssignmentShape {
        duplicate: duplicate_bci,
        store: store.bci(),
        test: test_bci,
        source: source_value,
        tested,
        stored: store_copy,
        written: *written,
        slot: *slot,
        enters_handler,
    })
}

#[derive(Clone, Debug)]
pub(crate) struct LocalAssignment {
    pub(crate) shape: LocalAssignmentShape,
    pub(crate) name: String,
    pub(crate) ty: Type,
    /// How this dance is written. The store target's own readers decide it, and the position of the
    /// test decides what may be done with the assignment once it is observable
    /// (`recover-dup-store-conditional`).
    pub(crate) presentation: LocalAssignmentPresentation,
}

/// How one proved `dup; store; test` dance is written.
///
/// The two physical copies have exactly two consumers — the local store and the test — and the
/// *store target's* own readers decide which of these three the text is:
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LocalAssignmentPresentation {
    /// The store target has **no** reader: the assignment is unobservable, so the store writes no
    /// statement and the consumer's expression is the value the copy duplicated. This is jadx's own
    /// elimination (`return i + 1 > 0;` for `return (i = i + 1) > 0;`).
    Eliminated,
    /// The store target **is** read later, and the test is the structure's own test — the one its
    /// entry evaluates unconditionally. The assignment is written as a statement of its own in front
    /// of the structure (the store instruction is walked where the test block's other effects are
    /// walked) and the test reads the local's name.
    Split,
    /// The store target **is** read later, and the test is one step of a short-circuit chain, whose
    /// later steps run only when the earlier ones answered for them. Hoisting the assignment in front
    /// of the chain would run it on paths the bytecode did not run it on, so it stays at the
    /// consumer's own position as a Java assignment expression — the presentation
    /// `recover-proved-local-assignments-in-conditions` established.
    Expression,
}

/// Which test of a region proved one dance, and what that position allows.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum LocalAssignmentTest {
    /// A `Region::If`'s own branch: evaluated once, unconditionally, when the structure is entered.
    Structure,
    /// A `Region::ShortCircuitValue` step: evaluated only where the chain's earlier steps asked.
    Conditional,
    /// A loop's own test: re-evaluated once per iteration, so an assignment in front of the loop
    /// would run once where the bytecode ran it every time.
    LoopTest,
}

/// Whether any instruction can read the value one local store wrote.
///
/// The store's value is read where an instruction names it, and it is **carried** through the merges
/// it is an operand of: a phi at a join or a loop header hands the value on, and what a read after
/// the merge sees is the merge's own value. The walk follows exactly those two edges — instruction
/// readers, and the merge an operand record belongs to — so a value no instruction ever reads is a
/// store the bytecode's own program cannot observe. That is the criterion
/// `recover-dup-store-conditional` presents by: nothing reads it, so the assignment may be dropped.
///
/// A merge the walk cannot name is treated as a reader: the value is then reported observable, which
/// keeps the store (and the refusal of a shape this slice does not present) rather than dropping an
/// assignment on evidence that is not there.
pub(crate) fn local_store_is_observed(
    ssa: &SsaTable,
    written: ValueId,
    merges: &BTreeMap<(CanonicalBlockId, ValueId), Vec<ValueId>>,
) -> bool {
    let mut pending = vec![written];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        if !seen.insert(value) {
            continue;
        }
        for use_ in ssa.value(value).uses() {
            if use_.bci().is_some() {
                return true;
            }
            let Some(carried) = merges.get(&(use_.block().clone(), value)) else {
                return true;
            };
            pending.extend(carried.iter().copied());
        }
    }
    false
}

/// The merges each value is an operand of: `(block, value)` → the values those phis define.
pub(crate) fn merge_index(ssa: &SsaTable) -> BTreeMap<(CanonicalBlockId, ValueId), Vec<ValueId>> {
    let mut merges: BTreeMap<(CanonicalBlockId, ValueId), Vec<ValueId>> = BTreeMap::new();
    for phi in ssa.phis() {
        for input in phi.inputs() {
            if let PhiInput::Value(value) = input {
                merges
                    .entry((phi.block().clone(), *value))
                    .or_default()
                    .push(phi.value());
            }
        }
    }
    merges
}

#[derive(Clone, Copy)]
pub(crate) struct LocalAssignmentMethodEnv<'a> {
    pub(crate) names: &'a NameTable,
    pub(crate) reuse: &'a reuse::Plan,
    pub(crate) parameters: u16,
    pub(crate) parameter_types: &'a BTreeMap<u16, Type>,
}

/// Only physical copies whose local is already named and typed by the lexical plan are admitted.
/// A local whose first write would ordinarily declare it is declared at the same region's start:
/// the assignment expression itself must not contain a Java declaration.
pub(crate) fn prove_local_assignments(
    regions: &[Region],
    ssa: &SsaTable,
    operations: &Operations,
    env: LocalAssignmentMethodEnv<'_>,
    declarations: &mut Declarations,
    budget: &mut Budget,
) -> Result<BTreeMap<u32, LocalAssignment>, StopReason> {
    let LocalAssignmentMethodEnv {
        names,
        reuse,
        parameters,
        parameter_types,
    } = env;
    if !operations
        .iter()
        .any(|(_, operation)| matches!(operation, Operation::Duplicate))
    {
        return Ok(BTreeMap::new());
    }
    let mut condition_tests = BTreeSet::new();
    let mut pending = regions.iter().collect::<Vec<_>>();
    while let Some(region) = pending.pop() {
        poll(budget, None)?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
        match region {
            Region::Sequence { regions } => pending.extend(regions),
            Region::If {
                branch,
                branch_bci,
                then_arm,
                else_arm,
                ..
            } => {
                condition_tests.insert((
                    branch.clone(),
                    *branch_bci,
                    LocalAssignmentTest::Structure,
                ));
                pending.extend([then_arm.as_ref(), else_arm.as_ref()]);
            }
            Region::CompoundIf {
                tests,
                then_arm,
                else_arm,
                ..
            } => {
                condition_tests.extend(tests.iter().enumerate().map(|(index, test)| {
                    (
                        test.block.clone(),
                        test.branch_bci,
                        if index == 0 {
                            LocalAssignmentTest::Structure
                        } else {
                            LocalAssignmentTest::Conditional
                        },
                    )
                }));
                pending.extend([then_arm.as_ref(), else_arm.as_ref()]);
            }
            // This proof enters no protected range or handler body. A loop's own test is visited:
            // its dance may still be *eliminated* when the store target is unobservable, which is
            // the reference form's whole shape (`while ((line = read()) != null)`). A live target
            // there is not proved at all — the split form cannot be written in front of a
            // re-evaluated condition.
            // A proved guard's protected **body** is a region tree this layer walks and presents —
            // the finally certificates' bodies hold ordinary code, loops included — so its loops'
            // tests are visited exactly as a top-level loop's are: an IO read loop's
            // `while ((line = r.readLine()) != null)` dance is the reference form this proof's own
            // comment names. The rest of a guard — its cleanup copies, its handler, and the
            // statement the guard presents — stays unvisited, and a protected range the walk reads
            // as a `try` is still entered by no proof of this one.
            Region::Guard {
                body,
                enclosing_catch,
                ..
            } => {
                if let Some(body) = body {
                    pending.push(body);
                }
                if let Some(clause) = enclosing_catch {
                    pending.push(clause.body());
                }
            }
            Region::Try { .. } => {}
            Region::Loop { tests, .. } => {
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    u64::try_from(tests.len()).unwrap_or(u64::MAX),
                    tests.first().map(|(_, bci, _)| *bci),
                )?;
                condition_tests.extend(
                    tests.iter().map(|(block, bci, _)| {
                        (block.clone(), *bci, LocalAssignmentTest::LoopTest)
                    }),
                );
            }
            Region::ShortCircuitValue { tests, tail, .. } => {
                charge(
                    budget,
                    CountedBudgetDimension::AnalysisSteps,
                    u64::try_from(tests.len()).unwrap_or(u64::MAX),
                    tests.first().map(|(_, bci)| *bci),
                )?;
                condition_tests.extend(
                    tests.iter().map(|(block, bci)| {
                        (block.clone(), *bci, LocalAssignmentTest::Conditional)
                    }),
                );
                pending.extend(tail);
            }
            Region::Switch { groups, .. } | Region::StringSwitch { groups, .. } => {
                pending.extend(groups.iter().map(|group| group.arm.as_ref()));
            }
            _ => {}
        }
    }
    let paths = region_paths(regions);
    let mut proved = BTreeMap::new();
    let mut merges: Option<BTreeMap<(CanonicalBlockId, ValueId), Vec<ValueId>>> = None;
    for (owned_block, test_bci, test_kind) in condition_tests {
        let Some(block) = ssa.block(&owned_block) else {
            continue;
        };
        poll(budget, Some(test_bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(block.instructions().len() + 1).unwrap_or(u64::MAX),
            Some(test_bci),
        )?;
        let Some(test) = block.instructions().last() else {
            continue;
        };
        if test.bci() != test_bci
            || operations
                .get(test_bci)
                .and_then(Operation::comparison)
                .is_none()
        {
            continue;
        }
        for duplicate in block.instructions().iter().filter(|instruction| {
            matches!(
                operations.get(instruction.bci()),
                Some(Operation::Duplicate)
            )
        }) {
            poll(budget, Some(duplicate.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(block.instructions().len() + ssa.effects().instructions().len())
                    .unwrap_or(u64::MAX),
                Some(duplicate.bci()),
            )?;
            let shape = test
                .reads()
                .iter()
                .filter_map(|(slot, value)| matches!(slot, Slot::Stack(_)).then_some(*value))
                .find_map(|value| {
                    local_assignment_at(
                        ssa,
                        operations,
                        block.block(),
                        duplicate.bci(),
                        value,
                        test.bci(),
                    )
                });
            let Some(shape) = shape else {
                continue;
            };
            let Some(variable) = reuse.variable_at(shape.slot, shape.store) else {
                continue;
            };
            let Some(name) = names.text(variable) else {
                continue;
            };
            // A parameter's type is the member's own descriptor — the plan keys its decisions by
            // the write a variable's type is decided from, and a parameter is written by the caller.
            let ty = if shape.slot < parameters {
                match parameter_types.get(&shape.slot) {
                    Some(ty) => ty.clone(),
                    None => continue,
                }
            } else {
                match declarations.decided.get(&variable) {
                    Some(Decided::Type(ty)) => ty.clone(),
                    _ => continue,
                }
            };
            if !matches!(ty, Type::Int | Type::Reference(_)) {
                continue;
            }
            // The store target's own readers decide how the dance is written: a value no
            // instruction reads — directly or through the merges it is carried into — is an
            // assignment the bytecode's own program cannot observe, so the store may be dropped
            // (`recover-dup-store-conditional` decision 1).
            if merges.is_none() {
                charge(
                    budget,
                    CountedBudgetDimension::IrItems,
                    u64::try_from(ssa.phis().iter().fold(0usize, |count, phi| {
                        count.saturating_add(phi.inputs().len())
                    }))
                    .unwrap_or(u64::MAX),
                    None,
                )?;
                poll(budget, None)?;
                merges = Some(merge_index(ssa));
            }
            let observed = local_store_is_observed(
                ssa,
                shape.written,
                merges.as_ref().expect("the merge index was built above"),
            );
            let presentation = if !observed {
                LocalAssignmentPresentation::Eliminated
            } else if shape.slot >= parameters {
                // A target the lexical plan declares is not this change's shape at all: the copy
                // family's assignment rule (`recover-proved-local-assignments-in-conditions`) has
                // presented it as the in-place assignment expression since it landed, with its own
                // frozen acceptance record, and this change leaves that text byte-identical. The
                // presentation here is the one that rule writes, at the position that rule writes
                // it — and a loop's own test is that same position, evaluated once per iteration,
                // where the assignment's store already stands
                // (`recover-loop-test-copy-store`).
                LocalAssignmentPresentation::Expression
            } else {
                // A **parameter** target is the shape this change admits and the other rule never
                // did (its proof skips every slot below the parameters). Its assignment is a
                // statement the member's own descriptor already declares, so the design's split is
                // written where the structure's own test is evaluated once. A short-circuit step is
                // not that position: hoisting the assignment past the steps that decide whether it
                // runs at all would run it on paths the bytecode did not, and the assignment
                // expression is the other rule's presentation, not this one's — so the shape is not
                // proved there and keeps the refusal it has today. A loop's own test is not that
                // position either: a statement hoisted in front of a re-evaluated condition would
                // run once where the bytecode ran it every time.
                match test_kind {
                    LocalAssignmentTest::Structure => LocalAssignmentPresentation::Split,
                    LocalAssignmentTest::Conditional | LocalAssignmentTest::LoopTest => continue,
                }
            };
            // A slice an instruction of which can enter a handler is admitted only where the
            // assignment is not *moved*: the eliminated presentation drops the store, and the
            // in-place assignment expression writes it where the bytecode ran it — at a
            // short-circuit step's own position, or at a loop's own test's, which the loop
            // re-evaluates exactly as the bytecode did (`recover-loop-test-copy-store`). The split
            // form is written in front of the structure and would run on paths the bytecode did not
            // run it on, so it keeps the rule — which is what a protected body's own read loop
            // states (`while ((line = r.readLine()) != null)` inside a `finally` guard's body: the
            // read is protected, and the store's target is read nowhere).
            if observed
                && shape.enters_handler
                && !(presentation == LocalAssignmentPresentation::Expression
                    && test_kind == LocalAssignmentTest::LoopTest)
            {
                continue;
            }
            if shape.slot >= parameters && presentation != LocalAssignmentPresentation::Eliminated {
                let Some(placement) = declarations.placements.get(&variable).cloned() else {
                    continue;
                };
                let owner = match &placement {
                    DeclarationPlacement::Local { owner }
                    | DeclarationPlacement::Elevated { owner } => owner.clone(),
                    DeclarationPlacement::Incomplete { .. } => continue,
                };
                let Some(block_path) = paths.paths.get(block.block()) else {
                    continue;
                };
                if !block_path.starts_with(&owner) {
                    continue;
                }
                if matches!(placement, DeclarationPlacement::Local { .. }) {
                    declarations.placements.insert(
                        variable,
                        DeclarationPlacement::Elevated {
                            owner: owner.clone(),
                        },
                    );
                    declarations
                        .at_region
                        .entry(owner)
                        .or_default()
                        .push(HoistedDeclaration {
                            variable,
                            ty: ty.clone(),
                            at: shape.store,
                        });
                }
            }
            proved.insert(
                shape.duplicate,
                LocalAssignment {
                    shape,
                    name: name.to_string(),
                    ty,
                    presentation,
                },
            );
        }
    }
    Ok(proved)
}

#[derive(Clone, Copy)]
pub(crate) struct ShortCircuitBlockView<'a> {
    pub(crate) block: &'a CanonicalBlockId,
    pub(crate) instruction_index: &'a HashMap<u32, &'a SsaInstruction>,
    pub(crate) ssa: &'a SsaTable,
    pub(crate) operations: &'a Operations,
}

pub(crate) struct ShortCircuitTraceState<'a> {
    pub(crate) dependencies: &'a mut HashSet<u32>,
    pub(crate) active: &'a mut HashSet<ValueId>,
}

pub(crate) fn short_circuit_test_sources(
    view: &ShortCircuitBlockView<'_>,
    state: &mut ShortCircuitTraceState<'_>,
    value: ValueId,
    depth: usize,
    reader_bci: u32,
) -> bool {
    let ShortCircuitBlockView {
        block,
        instruction_index,
        ssa,
        operations,
    } = *view;
    if depth > MAX_VALUE_DEPTH || !state.active.insert(value) {
        return false;
    }
    let result = match ssa.value(value).def() {
        Definition::Entry {
            slot: Slot::Local(_),
            ..
        }
        | Definition::Phi {
            slot: Slot::Local(_),
            ..
        } => true,
        Definition::Instruction { block: origin, bci } if origin == block => {
            if let Some(assignment) =
                local_assignment_at(ssa, operations, block, *bci, value, reader_bci)
            {
                let complete = state.dependencies.insert(assignment.duplicate)
                    && state.dependencies.insert(assignment.store)
                    && short_circuit_test_sources(
                        view,
                        state,
                        assignment.source,
                        depth + 1,
                        assignment.duplicate,
                    );
                state.active.remove(&value);
                return complete;
            }
            let instruction = instruction_index.get(bci).copied();
            instruction.is_some_and(|instruction| {
                ssa.value(value).replaced_by().is_none()
                    && matches!(ssa.value(value).uses(), [usage] if usage.block() == block && usage.bci() == Some(reader_bci))
                    && instruction
                        .writes()
                        .iter()
                        .any(|(_, written)| *written == value)
                    && matches!(
                        operations.get(*bci),
                        Some(
                            Operation::Push(_)
                                | Operation::Load { .. }
                                | Operation::Arithmetic { .. }
                                | Operation::Shift { .. }
                                | Operation::Bitwise { .. }
                                | Operation::Negate
                                | Operation::PrimitiveConversion { .. }
                                | Operation::NumericComparison { .. }
                                | Operation::InstanceOf { .. }
                                | Operation::ArrayLoad
                                | Operation::ArrayElementLoad { .. }
                                | Operation::ArrayLength
                                | Operation::Field {
                                    access: FieldAccess::Read,
                                    ..
                                }
                                | Operation::Invoke(_)
                        )
                    )
                    && state.dependencies.insert(*bci)
                    && stack_operands(instruction).iter().all(|(_, operand)| {
                        short_circuit_test_sources(
                            view,
                            state,
                            *operand,
                            depth + 1,
                            instruction.bci(),
                        )
                    })
            })
        }
        _ => false,
    };
    state.active.remove(&value);
    result
}

/// Removes only one exactly planned, actually visible ancestor iterator declaration per
/// successfully published foreach. Every refusal is local to this optional cleanup.
pub(crate) fn prune_proved_iterator_ancestor_declarations(
    statements: &mut Vec<Stmt>,
    statement_count: &mut usize,
    consumers: &[(LocalVariable, u32)],
    declarations: &Declarations,
    names: &NameTable,
    budget: &mut Budget,
) -> Result<(), StopReason> {
    for (consumer_index, &(variable, test_bci)) in consumers.iter().enumerate() {
        poll(budget, Some(test_bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(test_bci),
        )?;
        let mut occurrences = 0usize;
        for (other_index, &(other_variable, other_test)) in consumers.iter().enumerate() {
            poll(budget, Some(test_bci))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(test_bci),
            )?;
            if consumer_index != other_index
                && (variable == other_variable || test_bci == other_test)
            {
                occurrences += 1;
            }
        }
        if occurrences != 0 {
            continue;
        }
        let Some(DeclarationPlacement::Elevated { owner }) = declarations.placements.get(&variable)
        else {
            continue;
        };
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(owner.len()).unwrap_or(u64::MAX),
            Some(test_bci),
        )?;
        let Some(owner_declarations) = declarations.at_region.get(owner) else {
            continue;
        };
        let mut planned = None;
        let mut planned_count = 0usize;
        for declaration in owner_declarations {
            poll(budget, Some(declaration.at))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(declaration.at),
            )?;
            if declaration.variable == variable {
                planned_count += 1;
                planned = Some((declaration.at, &declaration.ty));
            }
        }
        if planned_count != 1 {
            continue;
        }
        let Some((anchor, ty)) = planned else {
            continue;
        };
        let Type::Reference(iterator_type) = ty else {
            continue;
        };
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(iterator_type.len()).unwrap_or(u64::MAX),
            Some(anchor),
        )?;
        if iterator_type != "java.util.Iterator" && iterator_type != "Iterator" {
            continue;
        }
        let Some(name) = names.text(variable) else {
            continue;
        };
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(name.len()).unwrap_or(u64::MAX),
            Some(anchor),
        )?;

        struct AncestorInspection<'a> {
            test_bci: u32,
            anchor: u32,
            iterator_type: &'a str,
            name: &'a str,
            loop_count: usize,
            declaration_count: usize,
            declaration_anchor_nodes: usize,
            loop_anchor_nodes: usize,
            visible_loop: bool,
            loop_origin_has_accesses: bool,
        }
        impl AncestorInspection<'_> {
            fn inspect(
                &mut self,
                body: &[Stmt],
                inherited_visible: bool,
                allow_declaration: bool,
                budget: &mut Budget,
            ) -> Result<(), StopReason> {
                let mut visible = inherited_visible;
                for statement in body {
                    let bci = statement.origin.primary().bci();
                    poll(budget, Some(bci))?;
                    charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                    if bci == self.anchor {
                        self.declaration_anchor_nodes += 1;
                    }
                    let primary_is_own_direct = statement.origin.primary().provenance()
                        == Provenance::Direct
                        && statement.origin.primary().method().is_none();
                    let matching_declaration = if bci == self.anchor && primary_is_own_direct {
                        if let StmtKind::Declare {
                            ty: Type::Reference(declared_type),
                            name: declared_name,
                            value: None,
                            ..
                        } = &statement.kind
                        {
                            charge(
                                budget,
                                CountedBudgetDimension::AnalysisSteps,
                                u64::try_from(
                                    declared_type.len().saturating_add(declared_name.len()),
                                )
                                .unwrap_or(u64::MAX),
                                Some(self.anchor),
                            )?;
                            declared_type == self.iterator_type && declared_name == self.name
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if matching_declaration {
                        self.declaration_count += 1;
                        if allow_declaration {
                            visible = true;
                        }
                    }
                    if bci == self.test_bci {
                        self.loop_anchor_nodes += 1;
                    }
                    if matches!(&statement.kind, StmtKind::ForEach { .. }) && bci == self.test_bci {
                        self.loop_count += 1;
                        if visible
                            && statement.origin.primary().provenance() == Provenance::Direct
                            && statement.origin.primary().method().is_none()
                        {
                            charge(
                                budget,
                                CountedBudgetDimension::AnalysisSteps,
                                u64::try_from(statement.origin.derived().len().saturating_add(1))
                                    .unwrap_or(u64::MAX),
                                Some(self.test_bci),
                            )?;
                            self.visible_loop = true;
                            self.loop_origin_has_accesses =
                                statement.origin.derived().iter().any(|origin| {
                                    origin.bci() == self.anchor
                                        && origin.provenance() == Provenance::Derived
                                        && origin.method().is_none()
                                });
                        }
                    }
                    macro_rules! visit {
                        ($children:expr, $allow:expr) => {
                            self.inspect($children, visible, $allow, budget)?
                        };
                    }
                    match &statement.kind {
                        StmtKind::If {
                            then_body,
                            else_body,
                            ..
                        } => {
                            visit!(then_body, true);
                            visit!(else_body, true);
                        }
                        StmtKind::While { body, .. }
                        | StmtKind::DoWhile { body, .. }
                        | StmtKind::ForEach { body, .. }
                        | StmtKind::Synchronized { body, .. } => visit!(body, true),
                        StmtKind::For {
                            init, update, body, ..
                        } => {
                            visit!(std::slice::from_ref(init.as_ref()), false);
                            visit!(std::slice::from_ref(update.as_ref()), false);
                            visit!(body, true);
                        }
                        StmtKind::Switch { arms, .. } => {
                            for arm in arms {
                                poll(budget, Some(bci))?;
                                charge(
                                    budget,
                                    CountedBudgetDimension::AnalysisSteps,
                                    1,
                                    Some(bci),
                                )?;
                                visit!(&arm.body, true);
                            }
                        }
                        StmtKind::Try {
                            body,
                            catches,
                            finally_body,
                            ..
                        } => {
                            visit!(body, true);
                            for catch in catches {
                                poll(budget, Some(bci))?;
                                charge(
                                    budget,
                                    CountedBudgetDimension::AnalysisSteps,
                                    1,
                                    Some(bci),
                                )?;
                                visit!(&catch.body, true);
                            }
                            if let Some(finally_body) = finally_body {
                                visit!(finally_body, true);
                            }
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
        }
        let mut inspection = AncestorInspection {
            test_bci,
            anchor,
            iterator_type,
            name,
            loop_count: 0,
            declaration_count: 0,
            declaration_anchor_nodes: 0,
            loop_anchor_nodes: 0,
            visible_loop: false,
            loop_origin_has_accesses: false,
        };
        inspection.inspect(statements, false, true, budget)?;
        if inspection.loop_count != 1
            || inspection.declaration_count != 1
            || inspection.declaration_anchor_nodes != 1
            || inspection.loop_anchor_nodes != 1
            || !inspection.visible_loop
            || !inspection.loop_origin_has_accesses
            || *statement_count == 0
        {
            continue;
        }
        fn remove_one(
            body: &mut Vec<Stmt>,
            anchor: u32,
            iterator_type: &str,
            name: &str,
            budget: &mut Budget,
        ) -> Result<bool, StopReason> {
            let mut index = 0usize;
            while index < body.len() {
                let bci = body[index].origin.primary().bci();
                poll(budget, Some(bci))?;
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                let primary_is_own_direct = body[index].origin.primary().provenance()
                    == Provenance::Direct
                    && body[index].origin.primary().method().is_none();
                let matches_declaration = if bci == anchor && primary_is_own_direct {
                    if let StmtKind::Declare {
                        ty: Type::Reference(declared_type),
                        name: declared_name,
                        value: None,
                        ..
                    } = &body[index].kind
                    {
                        charge(
                            budget,
                            CountedBudgetDimension::AnalysisSteps,
                            u64::try_from(declared_type.len().saturating_add(declared_name.len()))
                                .unwrap_or(u64::MAX),
                            Some(anchor),
                        )?;
                        declared_type == iterator_type && declared_name == name
                    } else {
                        false
                    }
                } else {
                    false
                };
                if matches_declaration {
                    let shifted = body.len().saturating_sub(index + 1);
                    charge(
                        budget,
                        CountedBudgetDimension::IrItems,
                        u64::try_from(shifted).unwrap_or(u64::MAX),
                        Some(anchor),
                    )?;
                    poll(budget, Some(anchor))?;
                    body.remove(index);
                    return Ok(true);
                }
                let found = match &mut body[index].kind {
                    StmtKind::If {
                        then_body,
                        else_body,
                        ..
                    } => {
                        remove_one(then_body, anchor, iterator_type, name, budget)?
                            || remove_one(else_body, anchor, iterator_type, name, budget)?
                    }
                    StmtKind::While { body, .. }
                    | StmtKind::DoWhile { body, .. }
                    | StmtKind::ForEach { body, .. }
                    | StmtKind::Synchronized { body, .. } => {
                        remove_one(body, anchor, iterator_type, name, budget)?
                    }
                    StmtKind::For { body, .. } => {
                        remove_one(body, anchor, iterator_type, name, budget)?
                    }
                    StmtKind::Switch { arms, .. } => {
                        let mut removed = false;
                        for arm in arms {
                            poll(budget, Some(bci))?;
                            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(bci))?;
                            if remove_one(&mut arm.body, anchor, iterator_type, name, budget)? {
                                removed = true;
                                break;
                            }
                        }
                        removed
                    }
                    StmtKind::Try {
                        body,
                        catches,
                        finally_body,
                        ..
                    } => {
                        let mut removed = remove_one(body, anchor, iterator_type, name, budget)?;
                        if !removed {
                            for catch in catches {
                                poll(budget, Some(bci))?;
                                charge(
                                    budget,
                                    CountedBudgetDimension::AnalysisSteps,
                                    1,
                                    Some(bci),
                                )?;
                                if remove_one(&mut catch.body, anchor, iterator_type, name, budget)?
                                {
                                    removed = true;
                                    break;
                                }
                            }
                        }
                        if !removed && let Some(finally_body) = finally_body {
                            removed =
                                remove_one(finally_body, anchor, iterator_type, name, budget)?;
                        }
                        removed
                    }
                    _ => false,
                };
                if found {
                    return Ok(true);
                }
                index += 1;
            }
            Ok(false)
        }
        if remove_one(statements, anchor, iterator_type, name, budget)? {
            *statement_count -= 1;
        }
    }
    Ok(())
}
