//! Generalized whole-method proof for Java 21 `SwitchBootstraps.typeSwitch` expressions.
//!
//! Admits any static method whose entire body is javac 21's lowering of a `switch` expression over
//! an `Object` parameter:
//! - optional `case null -> <expr>` (key `-1`, no `requireNonNull`) or mandatory `requireNonNull`;
//! - 1..N ordered type arms `case T binding [when <guard>] -> <expr>`, where each guard may be a
//!   single comparison or a bounded short-circuit `&&`/`||` DAG whose failure sets
//!   `restart = k + 1` and jumps back to the `typeSwitch` dispatch header;
//! - an independent `default -> <expr>` arm;
//! - any non-void return type (`I/Z/B/C/S/J/F/D/L...;/[...`) merged at a single closing `return`;
//! - zero-dropped-instruction SSA expression DAG verification for every guard and result block,
//!   plus exact whole-method canonical CFG / edge / instruction / phi reconciliation.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::facts::CompareOp;
use jarde_jvm::method_ir::{FrameTable, SsaBlock, SsaPhi, SsaTable, parameter_positions};
use jarde_reader::classfile::{DescriptorKind, MethodCodeFacts, descriptor_facts};

// JVMS 4.6. The proof owns all method effects and requires a concrete bytecode body.
pub(super) const ACC_SYNCHRONIZED: u16 = 0x0020;
pub(super) const ACC_NATIVE: u16 = 0x0100;
pub(super) const ACC_ABSTRACT: u16 = 0x0400;

// JVMS 6.5 return opcodes for non-void return descriptors.
const LRETURN: u8 = 0xad;
const FRETURN: u8 = 0xae;
const DRETURN: u8 = 0xaf;
const ARETURN: u8 = 0xb0;

/// Maximum number of comparison blocks walked in one arm's short-circuit guard DAG.
pub(super) const MAX_GUARD_BLOCKS: usize = 8;

/// One condition node of a proved `when` guard expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum GuardExprProof {
    /// Single comparison at `compare_bci`; `taken_is_true` states whether taking the branch means
    /// the guard condition holds.
    Test {
        compare_bci: u32,
        op: CompareOp,
        taken_is_true: bool,
    },
    /// Short-circuit conjunction `left && right` (`left` false routes to `restart`).
    And(Box<GuardExprProof>, Box<GuardExprProof>),
    /// Short-circuit disjunction `left || right` (`left` true routes to `matched`).
    Or(Box<GuardExprProof>, Box<GuardExprProof>),
}

/// One proved straight-line result expression arm delivering `value_id` onto `Stack(0)` into the
/// shared closing `return` block.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ExprArm {
    pub(crate) block: CanonicalBlockId,
    pub(crate) value_id: ValueId,
    pub(crate) eval_bci: u32,
    pub(crate) consumer_bci: u32,
    pub(crate) exit_bci: Option<u32>,
}

/// One proved type arm of a generalized Java 21 pattern switch expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GeneralTypeArm {
    pub(crate) label: JvmBytes,
    pub(crate) checkcast_bci: u32,
    pub(crate) binding_store_bci: u32,
    pub(crate) binding_slot: u16,
    pub(crate) binding_value: ValueId,
    pub(crate) guard: Option<GuardExprProof>,
    pub(crate) result: ExprArm,
}

/// Generalized whole-method certificate for Java 21 `SwitchBootstraps.typeSwitch` expressions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GeneralProof {
    pub(crate) arms: Vec<GeneralTypeArm>,
    pub(crate) null_arm: Option<ExprArm>,
    pub(crate) default_arm: ExprArm,
    pub(crate) blocks: Vec<CanonicalBlockId>,
    pub(crate) has_cycle: bool,
    pub(crate) null_arm_before_index: Option<usize>,
}

pub(crate) fn prove_general_type_switch_body(
    ir: &MethodIr,
    budget: &mut Budget,
) -> Result<Option<BodyProof>, StopReason> {
    let (Some(cfg), Some(ssa), Some(code), Some(decl)) =
        (ir.canonical(), ir.ssa(), ir.code(), ir.declaration())
    else {
        return Ok(None);
    };
    if !decl.is_static()
        || decl.access_flags() & (ACC_SYNCHRONIZED | ACC_NATIVE | ACC_ABSTRACT) != 0
        || ir.bootstrap_methods().is_empty()
        || !matches!(cfg.completeness(), CfgCompleteness::Complete)
        || !cfg.unreachable().is_empty()
        || !code.exception_handlers.is_empty()
        || code.stopped_at.is_some()
        || cfg.blocks().len() != ssa.blocks().len()
        || cfg.blocks().iter().any(|block| block.id().is_clone())
        || cfg
            .edges()
            .iter()
            .any(|edge| !matches!(edge.kind(), CanonicalEdgeKind::Normal))
    {
        return Ok(None);
    }
    poll(budget, Some(0))?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        (code.instructions.len()
            + cfg.blocks().len()
            + cfg.edges().len()
            + ssa.phis().len()
            + decl.descriptor().0.len()) as u64,
        Some(0),
    )?;
    let ops = Operations::of(code, ir.constant_pool());
    let Some((proof, labels_expected)) = prove_partition(ir, code, &ops, ssa, budget)? else {
        return Ok(None);
    };
    let labels = verify_type_switch(
        &proof.site,
        ir.bootstrap_methods(),
        ir.constant_pool(),
        budget,
        proof.dispatch_bci,
    )?;
    let expected_args: Vec<TypeSwitchArg> = labels_expected
        .into_iter()
        .map(TypeSwitchArg::Class)
        .collect();
    if labels.as_deref() != Some(expected_args.as_slice()) {
        return Ok(None);
    }
    Ok(Some(proof))
}

pub(super) fn resolved(ssa: &SsaTable, value: ValueId) -> ValueId {
    ssa.value(value).replaced_by().unwrap_or(value)
}

pub(super) fn produced(
    ins: &SsaInstruction,
    reads: &[(Slot, ValueId)],
    slot: Slot,
) -> Option<ValueId> {
    let [(written, value)] = ins.writes() else {
        return None;
    };
    (ins.reads() == reads && *written == slot).then_some(*value)
}

pub(super) fn load_slot(ops: &Operations, ins: &SsaInstruction) -> Option<u16> {
    match ops.get(ins.bci())? {
        Operation::Load { slot } => Some(*slot),
        _ => None,
    }
}

pub(super) fn store_slot(ops: &Operations, ins: &SsaInstruction) -> Option<u16> {
    match ops.get(ins.bci())? {
        Operation::Store { slot } => Some(*slot),
        _ => None,
    }
}

pub(super) fn jump(code: &MethodCodeFacts, ops: &Operations, ins: &SsaInstruction) -> Option<u32> {
    if !matches!(ops.get(ins.bci()), Some(Operation::Transfer)) {
        return None;
    }
    let index = code
        .instructions
        .binary_search_by_key(&ins.bci(), |i| i.bci)
        .ok()?;
    branch_target(code, index)
}

pub(super) fn return_matches_descriptor(opcode: u8, return_desc: &[u8], stack_top: &Value) -> bool {
    match return_desc {
        b"I" | b"Z" | b"B" | b"C" | b"S" => opcode == IRETURN && *stack_top == Value::Int,
        b"J" => opcode == LRETURN && *stack_top == Value::Long,
        b"F" => opcode == FRETURN && *stack_top == Value::Float,
        b"D" => opcode == DRETURN && *stack_top == Value::Double,
        other if other.starts_with(b"L") || other.starts_with(b"[") => {
            opcode == ARETURN && matches!(stack_top, Value::Ref(_) | Value::Null)
        }
        _ => false,
    }
}

/// Proves that `insns` is a pure straight-line expression DAG whose every instruction feeds the
/// root SSA values `roots` (without side-effecting writes, control transfers, dropped values, or
/// accesses to forbidden locals).
fn verify_pure_expr_dag(
    insns: &[SsaInstruction],
    roots: &[ValueId],
    ops: &Operations,
    ssa: &SsaTable,
    forbidden_locals: &[u16],
    allowed_binding: Option<(u16, ValueId)>,
) -> Option<()> {
    let mut producers: BTreeMap<ValueId, usize> = BTreeMap::new();
    let mut written_values: BTreeSet<ValueId> = BTreeSet::new();
    for (idx, ins) in insns.iter().enumerate() {
        let op = ops.get(ins.bci())?;
        match op {
            Operation::Push(_)
            | Operation::Arithmetic { .. }
            | Operation::Shift { .. }
            | Operation::Bitwise { .. }
            | Operation::Negate
            | Operation::PrimitiveConversion { .. }
            | Operation::NumericComparison { .. }
            | Operation::Invoke(_)
            | Operation::CheckCast { .. }
            | Operation::InstanceOf { .. }
            | Operation::InvokeDynamic(_)
            | Operation::ArrayLoad
            | Operation::ArrayElementLoad { .. }
            | Operation::ArrayLength
            | Operation::NewArray { .. }
            | Operation::Field {
                access: crate::facts::FieldAccess::Read,
                ..
            } => {}
            Operation::Load { slot } => {
                if forbidden_locals.contains(slot) {
                    return None;
                }
                if let Some((b_slot, b_val)) = allowed_binding
                    && *slot == b_slot
                {
                    let [(Slot::Local(read_slot), read_val)] = ins.reads() else {
                        return None;
                    };
                    if *read_slot != b_slot || resolved(ssa, *read_val) != b_val {
                        return None;
                    }
                }
            }
            _ => return None,
        }
        if ins.writes().is_empty() {
            return None;
        }
        for (slot, val) in ins.writes() {
            if !matches!(slot, Slot::Stack(_)) {
                return None;
            }
            producers.insert(*val, idx);
            written_values.insert(*val);
        }
    }
    let mut reached_insns: BTreeSet<usize> = BTreeSet::new();
    let mut worklist: Vec<ValueId> = roots.to_vec();
    let mut visited_vals: BTreeSet<ValueId> = BTreeSet::new();
    while let Some(val) = worklist.pop() {
        if !visited_vals.insert(val) {
            continue;
        }
        if let Some(&idx) = producers.get(&val) {
            reached_insns.insert(idx);
            for (_, read_val) in insns[idx].reads() {
                worklist.push(*read_val);
            }
        }
    }
    if reached_insns.len() != insns.len() {
        return None;
    }
    let block_bcis: BTreeSet<u32> = insns.iter().map(SsaInstruction::bci).collect();
    let root_set: BTreeSet<ValueId> = roots.iter().copied().collect();
    for val in written_values {
        if root_set.contains(&val) {
            continue;
        }
        for use_ in ssa.value(val).uses() {
            let use_bci = use_.bci()?;
            if !block_bcis.contains(&use_bci) {
                return None;
            }
        }
    }
    Some(())
}

/// Proves a straight-line result expression arm starting at `start_idx` inside `block`.
fn verify_expr_arm(
    block: &SsaBlock,
    start_idx: usize,
    code: &MethodCodeFacts,
    ops: &Operations,
    ssa: &SsaTable,
    forbidden_locals: &[u16],
    allowed_binding: Option<(u16, ValueId)>,
) -> Option<(ExprArm, u32)> {
    let slice = block.instructions().get(start_idx..)?;
    let last = slice.last()?;
    let (expr_insns, exit_bci, target_bci) =
        if matches!(ops.get(last.bci()), Some(Operation::Transfer)) {
            let target = jump(code, ops, last)?;
            (&slice[..slice.len() - 1], Some(last.bci()), target)
        } else {
            let target = ops.next_bci(last.bci())?;
            (slice, None, target)
        };
    let result_ins = expr_insns.last()?;
    let [(Slot::Stack(0), value_id)] = result_ins.writes() else {
        return None;
    };
    verify_pure_expr_dag(
        expr_insns,
        &[*value_id],
        ops,
        ssa,
        forbidden_locals,
        allowed_binding,
    )?;
    // Value must not be consumed by any instruction (only by the join block's stack phi).
    if ssa
        .value(*value_id)
        .uses()
        .iter()
        .any(|u| u.bci().is_some())
    {
        return None;
    }
    let consumer_bci = exit_bci.unwrap_or(target_bci);
    Some((
        ExprArm {
            block: block.block().clone(),
            value_id: *value_id,
            eval_bci: result_ins.bci(),
            consumer_bci,
            exit_bci,
        },
        target_bci,
    ))
}

/// Recognizes `[Push(Int(expected_next)), Store(restart_slot), Transfer(goto head_bci)]`.
pub(super) fn recognize_restart_block(
    block: &SsaBlock,
    expected_next: i64,
    restart_slot: u16,
    head_bci: u32,
    code: &MethodCodeFacts,
    ops: &Operations,
) -> Option<ValueId> {
    let [push, store, back] = block.instructions() else {
        return None;
    };
    let Operation::Push(ConstantValue::Int(val)) = ops.get(push.bci())? else {
        return None;
    };
    if *val != expected_next
        || store_slot(ops, store)? != restart_slot
        || jump(code, ops, back)? != head_bci
    {
        return None;
    }
    let pushed = produced(push, &[], Slot::Stack(0))?;
    produced(
        store,
        &[(Slot::Stack(0), pushed)],
        Slot::Local(restart_slot),
    )
}

/// Checks if a class label is a known final JDK class or primitive array (so it has no strict
/// subtypes and cannot dominate any distinct label).
pub(super) fn is_final_or_primitive_array(label: &[u8]) -> bool {
    is_primitive_array(label)
        || matches!(
            label,
            b"java/lang/String"
                | b"java/lang/Boolean"
                | b"java/lang/Byte"
                | b"java/lang/Short"
                | b"java/lang/Character"
                | b"java/lang/Integer"
                | b"java/lang/Long"
                | b"java/lang/Float"
                | b"java/lang/Double"
                | b"java/lang/Void"
                | b"java/lang/Class"
        )
}

/// Verifies JLS §14.11.1.1 pattern dominance across ordered arms: no unguarded arm may dominate
/// a subsequent arm.
fn dominance_legal(arms: &[GeneralTypeArm]) -> bool {
    for (i, earlier) in arms.iter().enumerate() {
        if earlier.guard.is_some() {
            continue;
        }
        let earlier_name = earlier.label.0.as_slice();
        if earlier_name == b"java/lang/Object" && i + 1 < arms.len() {
            return false;
        }
        for later in &arms[i + 1..] {
            let later_name = later.label.0.as_slice();
            if earlier_name == later_name {
                return false;
            }
            if is_final_or_primitive_array(earlier_name) {
                continue;
            }
            let (Some(earlier_dot), Some(later_dot)) = (
                crate::names::source_class_name(&earlier.label),
                crate::names::source_class_name(&later.label),
            ) else {
                return false;
            };
            if crate::assignability::reference_intrinsically_assignable(&later_dot, &earlier_dot) {
                return false;
            }
        }
    }
    true
}

/// Verifies a phi at `block` for `slot` matches `expected` predecessors in logical frame-input
/// order (independent of block layout).
pub(super) fn merge_many<'a>(
    ssa: &'a SsaTable,
    frames: &FrameTable,
    block: &SsaBlock,
    slot: Slot,
    expected: &[(&SsaBlock, Vec<PhiInput>)],
) -> Option<&'a SsaPhi> {
    let phi = ssa
        .phis()
        .iter()
        .find(|p| p.block() == block.block() && p.slot() == slot)?;
    let incoming = frames.entry(block.block())?.inputs();
    if phi.inputs().len() != incoming.len() || incoming.len() != expected.len() {
        return None;
    }
    let mut matched = vec![false; expected.len()];
    for (edge, operand) in incoming.iter().zip(phi.inputs()) {
        if edge.exception().is_some() {
            return None;
        }
        let pos = expected
            .iter()
            .enumerate()
            .position(|(idx, (pred, allowed))| {
                !matched[idx] && pred.block() == edge.from() && allowed.contains(operand)
            })?;
        matched[pos] = true;
    }
    matched.into_iter().all(|ok| ok).then_some(phi)
}

type ProvedGuardDag<'a> = (
    GuardExprProof,
    &'a SsaBlock,
    &'a SsaBlock,
    ValueId,
    Vec<&'a SsaBlock>,
    Vec<(&'a SsaBlock, &'a SsaBlock)>,
);

#[allow(clippy::too_many_arguments)]
fn prove_guard_dag<'a>(
    start_block: &'a SsaBlock,
    expected_next: i64,
    restart_slot: u16,
    head_bci: u32,
    code: &MethodCodeFacts,
    ops: &Operations,
    ssa: &'a SsaTable,
    block_at: &impl Fn(u32) -> Option<&'a SsaBlock>,
    forbidden_locals: &[u16],
    binding: (u16, ValueId),
) -> Option<ProvedGuardDag<'a>> {
    // First discover the guard comparison chain (up to MAX_GUARD_BLOCKS) and identify the unique
    // `restart` block and unique `matched` block.
    let mut visited: Vec<&'a SsaBlock> = Vec::new();
    let mut queue: Vec<&'a SsaBlock> = vec![start_block];
    let mut restart_block: Option<(&'a SsaBlock, ValueId)> = None;
    let mut matched_block: Option<&'a SsaBlock> = None;

    while let Some(blk) = queue.pop() {
        if visited.iter().any(|b| b.block() == blk.block()) {
            continue;
        }
        let last = blk.instructions().last()?;
        let Operation::Comparison { target, .. } = ops.get(last.bci())? else {
            return None;
        };
        if visited.len() >= MAX_GUARD_BLOCKS {
            return None;
        }
        visited.push(blk);
        let fall = ops.next_bci(last.bci())?;
        for succ_bci in [*target, fall] {
            let succ = block_at(succ_bci)?;
            if let Some(adv) =
                recognize_restart_block(succ, expected_next, restart_slot, head_bci, code, ops)
            {
                match restart_block {
                    Some((existing, _)) if existing.block() == succ.block() => {}
                    None => restart_block = Some((succ, adv)),
                    Some(_) => return None,
                }
            } else if succ
                .instructions()
                .last()
                .is_some_and(|ins| matches!(ops.get(ins.bci()), Some(Operation::Comparison { .. })))
            {
                queue.push(succ);
            } else {
                match matched_block {
                    Some(existing) if existing.block() == succ.block() => {}
                    None => matched_block = Some(succ),
                    Some(_) => return None,
                }
            }
        }
    }

    let (restart_blk, advanced_val) = restart_block?;
    let matched_blk = matched_block?;
    if restart_blk.block() == matched_blk.block() {
        return None;
    }

    // Now build the guard expression tree deterministically from `start_block` with strict
    // single-visit acyclic verification and per-block pure expression DAG proof.
    let mut edges: Vec<(&'a SsaBlock, &'a SsaBlock)> = Vec::new();
    let mut active_chain: Vec<&'a SsaBlock> = Vec::new();
    #[allow(clippy::too_many_arguments)]
    fn build_guard<'a>(
        blk: &'a SsaBlock,
        start_idx: usize,
        matched_blk: &'a SsaBlock,
        restart_blk: &'a SsaBlock,
        ops: &Operations,
        ssa: &'a SsaTable,
        block_at: &impl Fn(u32) -> Option<&'a SsaBlock>,
        forbidden_locals: &[u16],
        binding: (u16, ValueId),
        seen: &mut Vec<&'a SsaBlock>,
        edges: &mut Vec<(&'a SsaBlock, &'a SsaBlock)>,
    ) -> Option<GuardExprProof> {
        if seen.iter().any(|b| b.block() == blk.block()) || seen.len() >= MAX_GUARD_BLOCKS {
            return None;
        }
        seen.push(blk);
        let insns = blk.instructions().get(start_idx..)?;
        let last = insns.last()?;
        let Operation::Comparison { op, target } = ops.get(last.bci())? else {
            return None;
        };
        let compare_reads: Vec<ValueId> = last.reads().iter().map(|(_, v)| *v).collect();
        if compare_reads.is_empty() {
            return None;
        }
        verify_pure_expr_dag(
            &insns[..insns.len() - 1],
            &compare_reads,
            ops,
            ssa,
            forbidden_locals,
            Some(binding),
        )?;
        let target_blk = block_at(*target)?;
        let fall_blk = block_at(ops.next_bci(last.bci())?)?;
        if target_blk.block() == fall_blk.block() {
            return None;
        }
        edges.push((blk, target_blk));
        edges.push((blk, fall_blk));

        if target_blk.block() == matched_blk.block() && fall_blk.block() == restart_blk.block() {
            return Some(GuardExprProof::Test {
                compare_bci: last.bci(),
                op: *op,
                taken_is_true: true,
            });
        }
        if target_blk.block() == restart_blk.block() && fall_blk.block() == matched_blk.block() {
            return Some(GuardExprProof::Test {
                compare_bci: last.bci(),
                op: *op,
                taken_is_true: false,
            });
        }
        // Short-circuit `||`: one edge jumps straight to `matched_blk`, other enters next test.
        if target_blk.block() == matched_blk.block() || fall_blk.block() == matched_blk.block() {
            let taken_is_true = target_blk.block() == matched_blk.block();
            let next_blk = if taken_is_true { fall_blk } else { target_blk };
            let right = build_guard(
                next_blk,
                0,
                matched_blk,
                restart_blk,
                ops,
                ssa,
                block_at,
                forbidden_locals,
                binding,
                seen,
                edges,
            )?;
            return Some(GuardExprProof::Or(
                Box::new(GuardExprProof::Test {
                    compare_bci: last.bci(),
                    op: *op,
                    taken_is_true,
                }),
                Box::new(right),
            ));
        }
        // Short-circuit `&&`: one edge jumps straight to `restart_blk`, other enters next test.
        if target_blk.block() == restart_blk.block() || fall_blk.block() == restart_blk.block() {
            let taken_is_restart = target_blk.block() == restart_blk.block();
            let next_blk = if taken_is_restart {
                fall_blk
            } else {
                target_blk
            };
            let right = build_guard(
                next_blk,
                0,
                matched_blk,
                restart_blk,
                ops,
                ssa,
                block_at,
                forbidden_locals,
                binding,
                seen,
                edges,
            )?;
            return Some(GuardExprProof::And(
                Box::new(GuardExprProof::Test {
                    compare_bci: last.bci(),
                    op: *op,
                    taken_is_true: !taken_is_restart,
                }),
                Box::new(right),
            ));
        }
        None
    }

    let expr = build_guard(
        start_block,
        3,
        matched_blk,
        restart_blk,
        ops,
        ssa,
        block_at,
        forbidden_locals,
        binding,
        &mut active_chain,
        &mut edges,
    )?;
    if active_chain.len() != visited.len() {
        return None;
    }
    Some((
        expr,
        matched_blk,
        restart_blk,
        advanced_val,
        active_chain,
        edges,
    ))
}

fn prove_partition(
    ir: &MethodIr,
    code: &MethodCodeFacts,
    ops: &Operations,
    ssa: &SsaTable,
    budget: &mut Budget,
) -> Result<Option<(BodyProof, Vec<JvmBytes>)>, StopReason> {
    let (Some(cfg), Some(frames), Some(decl)) = (ir.canonical(), ir.frames(), ir.declaration())
    else {
        return Ok(None);
    };
    let raw_desc = &decl.descriptor().0;
    let Ok(descriptor) = descriptor_facts(raw_desc, DescriptorKind::Method) else {
        return Ok(None);
    };
    let Some(return_desc) = descriptor.result().and_then(|r| r.bytes(raw_desc)) else {
        return Ok(None);
    };
    if return_desc == b"V" {
        return Ok(None);
    }
    let Some(positions) = parameter_positions(&descriptor, true) else {
        return Ok(None);
    };

    let block_at = |bci: u32| ssa.blocks().iter().find(|block| block.block().bci() == bci);
    let Some(entry) = block_at(0) else {
        return Ok(None);
    };
    let entry_insns = entry.instructions();
    if entry_insns.len() < 4 {
        return Ok(None);
    }
    let parameter = &entry_insns[0];
    let Some(parameter_slot) = load_slot(ops, parameter) else {
        return Ok(None);
    };
    let Some(param_idx) = positions.iter().position(|&slot| slot == parameter_slot) else {
        return Ok(None);
    };
    if descriptor.parameters()[param_idx].bytes(raw_desc) != Some(b"Ljava/lang/Object;") {
        return Ok(None);
    }
    let stack = Slot::Stack(0);
    let upper = Slot::Stack(1);
    let local = Slot::Local;
    let [(slot, selector)] = parameter.reads() else {
        return Ok(None);
    };
    if *slot != local(parameter_slot)
        || !matches!(ssa.value(*selector).def(), Definition::Entry { block, slot: s }
            if block == entry.block() && s == slot)
    {
        return Ok(None);
    }
    let Some(lifted) = produced(parameter, &[(*slot, *selector)], stack) else {
        return Ok(None);
    };

    let null_checked = matches!(ops.get(entry_insns[1].bci()), Some(Operation::Duplicate));
    let (prefix_len, save_ins, zero_ins, init_ins, null_check_bci, saved_input) = if null_checked {
        if entry_insns.len() < 7 {
            return Ok(None);
        }
        let dup = &entry_insns[1];
        let check = &entry_insns[2];
        let pop = &entry_insns[3];
        let save = &entry_insns[4];
        let zero = &entry_insns[5];
        let init = &entry_insns[6];
        let Some(Operation::Invoke(null_check)) = ops.get(check.bci()) else {
            return Ok(None);
        };
        if null_check.kind() != InvokeKind::Static
            || null_check.is_interface_reference()
            || null_check.raw_owner().0 != REQUIRE_NON_NULL.0
            || null_check.raw_name().0 != REQUIRE_NON_NULL.1
            || null_check.raw_descriptor().0 != REQUIRE_NON_NULL.2
            || pop.opcode() != POP
        {
            return Ok(None);
        }
        let [(low_slot, low), (high_slot, high)] = dup.writes() else {
            return Ok(None);
        };
        if dup.reads() != [(stack, lifted)]
            || *low_slot != stack
            || *high_slot != upper
            || !dup.copies().contains(&(*low, lifted))
            || !dup.copies().contains(&(*high, lifted))
        {
            return Ok(None);
        }
        let Some(checked) = produced(check, &[(upper, *high)], upper) else {
            return Ok(None);
        };
        if pop.reads() != [(upper, checked)] {
            return Ok(None);
        }
        (7usize, save, zero, init, Some(check.bci()), *low)
    } else {
        (
            4usize,
            &entry_insns[1],
            &entry_insns[2],
            &entry_insns[3],
            None,
            lifted,
        )
    };

    let (Some(selector_slot), Some(restart_slot)) =
        (store_slot(ops, save_ins), store_slot(ops, init_ins))
    else {
        return Ok(None);
    };
    if selector_slot < decl.parameter_slots()
        || restart_slot < decl.parameter_slots()
        || restart_slot == selector_slot
        || !matches!(
            ops.get(zero_ins.bci()),
            Some(Operation::Push(ConstantValue::Int(0)))
        )
    {
        return Ok(None);
    }
    let Some(saved) = produced(save_ins, &[(stack, saved_input)], local(selector_slot)) else {
        return Ok(None);
    };
    let Some(zero_val) = produced(zero_ins, &[], stack) else {
        return Ok(None);
    };
    let Some(initial_restart) = produced(init_ins, &[(stack, zero_val)], local(restart_slot))
    else {
        return Ok(None);
    };

    // Determine whether dispatch is fused into `entry` (acyclic) or in a separate loop header `head`.
    let (head, has_cycle, dispatch_insns) = if entry_insns.len() == prefix_len + 4 {
        (entry, false, &entry_insns[prefix_len..])
    } else if entry_insns.len() == prefix_len {
        let Some(next_bci) = ops.next_bci(init_ins.bci()) else {
            return Ok(None);
        };
        let Some(head_blk) = block_at(next_bci) else {
            return Ok(None);
        };
        if head_blk.block() == entry.block() || head_blk.instructions().len() != 4 {
            return Ok(None);
        }
        (head_blk, true, head_blk.instructions())
    } else {
        return Ok(None);
    };

    let [select_ins, index_ins, invoke_ins, dispatch_ins] = dispatch_insns else {
        return Ok(None);
    };
    if load_slot(ops, select_ins) != Some(selector_slot)
        || load_slot(ops, index_ins) != Some(restart_slot)
    {
        return Ok(None);
    }
    let Some(Operation::InvokeDynamic(site)) = ops.get(invoke_ins.bci()) else {
        return Ok(None);
    };
    let Some((cases, default_target)) = ops.get(dispatch_ins.bci()).and_then(Operation::switch)
    else {
        return Ok(None);
    };

    // Extract optional `-1` (null) target and exact `0..N` type-arm targets.
    let (null_target, type_targets): (Option<u32>, Vec<u32>) = if null_checked {
        let mut targets = Vec::with_capacity(cases.len());
        for (idx, (key, target)) in cases.iter().enumerate() {
            if i64::try_from(idx).ok() != Some(*key) {
                return Ok(None);
            }
            targets.push(*target);
        }
        (None, targets)
    } else {
        let Some(((first_key, null_t), rest)) = cases.split_first() else {
            return Ok(None);
        };
        if *first_key != NULL_KEY {
            return Ok(None);
        }
        let mut targets = Vec::with_capacity(rest.len());
        for (idx, (key, target)) in rest.iter().enumerate() {
            if i64::try_from(idx).ok() != Some(*key) {
                return Ok(None);
            }
            targets.push(*target);
        }
        (Some(*null_t), targets)
    };
    if type_targets.is_empty() {
        return Ok(None);
    }

    let forbidden_locals = [selector_slot, restart_slot];
    let mut role_blocks: Vec<&SsaBlock> = vec![entry];
    let mut expected_edges: Vec<(&SsaBlock, &SsaBlock)> = Vec::new();
    if has_cycle {
        role_blocks.push(head);
        expected_edges.push((entry, head));
    }

    let mut result_blocks: Vec<(&SsaBlock, ValueId)> = Vec::new();
    let mut join_bci: Option<u32> = None;
    let mut record_join = |target: u32| -> Option<()> {
        match join_bci {
            None => {
                join_bci = Some(target);
                Some(())
            }
            Some(existing) if existing == target => Some(()),
            Some(_) => None,
        }
    };

    // Optional `case null` arm.
    let null_arm = if let Some(null_t) = null_target {
        let Some(null_blk) = block_at(null_t) else {
            return Ok(None);
        };
        let Some((arm, target)) =
            verify_expr_arm(null_blk, 0, code, ops, ssa, &forbidden_locals, None)
        else {
            return Ok(None);
        };
        if record_join(target).is_none() {
            return Ok(None);
        }
        role_blocks.push(null_blk);
        expected_edges.push((head, null_blk));
        result_blocks.push((null_blk, arm.value_id));
        Some((arm, null_blk))
    } else {
        None
    };

    // Each type arm `0..N`.
    let mut arms: Vec<GeneralTypeArm> = Vec::with_capacity(type_targets.len());
    let mut expected_labels: Vec<JvmBytes> = Vec::with_capacity(type_targets.len());
    let mut restart_predecessors: Vec<(&SsaBlock, ValueId)> = Vec::new();

    for (k, &arm_target) in type_targets.iter().enumerate() {
        poll(budget, Some(arm_target))?;
        let Some(arm_blk) = block_at(arm_target) else {
            return Ok(None);
        };
        let arm_insns = arm_blk.instructions();
        if arm_insns.len() < 4 {
            return Ok(None);
        }
        let reload = &arm_insns[0];
        let cast = &arm_insns[1];
        let bind = &arm_insns[2];
        if load_slot(ops, reload) != Some(selector_slot) {
            return Ok(None);
        }
        let [(reload_slot, reload_read_val)] = reload.reads() else {
            return Ok(None);
        };
        if *reload_slot != local(selector_slot) || resolved(ssa, *reload_read_val) != saved {
            return Ok(None);
        }
        let Some(subject) = produced(reload, reload.reads(), stack) else {
            return Ok(None);
        };
        let Some(Operation::CheckCast { ty: label }) = ops.get(cast.bci()) else {
            return Ok(None);
        };
        let Some(cast_val) = produced(cast, &[(stack, subject)], stack) else {
            return Ok(None);
        };
        let Some(binding_slot) = store_slot(ops, bind) else {
            return Ok(None);
        };
        if binding_slot < decl.parameter_slots()
            || binding_slot == selector_slot
            || binding_slot == restart_slot
        {
            return Ok(None);
        }
        let Some(binding_val) = produced(bind, &[(stack, cast_val)], local(binding_slot)) else {
            return Ok(None);
        };
        let binding = (binding_slot, binding_val);

        expected_edges.push((head, arm_blk));
        let last_op = ops.get(arm_insns.last().expect("len >= 4").bci());
        if matches!(last_op, Some(Operation::Comparison { .. })) {
            if !has_cycle {
                return Ok(None);
            }
            let Some(expected_next) = i64::try_from(k + 1).ok() else {
                return Ok(None);
            };
            let Some((guard_expr, matched_blk, restart_blk, adv_val, guard_blocks, guard_edges)) =
                prove_guard_dag(
                    arm_blk,
                    expected_next,
                    restart_slot,
                    head.block().bci(),
                    code,
                    ops,
                    ssa,
                    &block_at,
                    &forbidden_locals,
                    binding,
                )
            else {
                return Ok(None);
            };
            let Some((result_arm, target)) = verify_expr_arm(
                matched_blk,
                0,
                code,
                ops,
                ssa,
                &forbidden_locals,
                Some(binding),
            ) else {
                return Ok(None);
            };
            if record_join(target).is_none() {
                return Ok(None);
            }
            // Verify `binding_val` never escapes outside this arm's guard + matched blocks
            // (including trivial local phis at `matched_blk` when an `||` guard converges there).
            let mut arm_block_ids: BTreeSet<&CanonicalBlockId> =
                guard_blocks.iter().map(|b| b.block()).collect();
            arm_block_ids.insert(matched_blk.block());
            for use_ in ssa.value(binding_val).uses() {
                if !arm_block_ids.contains(use_.block()) {
                    return Ok(None);
                }
            }
            role_blocks.extend(guard_blocks);
            role_blocks.push(restart_blk);
            role_blocks.push(matched_blk);
            expected_edges.extend(guard_edges);
            expected_edges.push((restart_blk, head));
            restart_predecessors.push((restart_blk, adv_val));
            result_blocks.push((matched_blk, result_arm.value_id));
            expected_labels.push(label.clone());
            arms.push(GeneralTypeArm {
                label: label.clone(),
                checkcast_bci: cast.bci(),
                binding_store_bci: bind.bci(),
                binding_slot,
                binding_value: binding_val,
                guard: Some(guard_expr),
                result: result_arm,
            });
        } else {
            let Some((result_arm, target)) =
                verify_expr_arm(arm_blk, 3, code, ops, ssa, &forbidden_locals, Some(binding))
            else {
                return Ok(None);
            };
            if record_join(target).is_none() {
                return Ok(None);
            }
            let arm_bcis: BTreeSet<u32> = arm_blk
                .instructions()
                .iter()
                .map(SsaInstruction::bci)
                .collect();
            for use_ in ssa.value(binding_val).uses() {
                if use_.bci().is_none_or(|bci| !arm_bcis.contains(&bci)) {
                    return Ok(None);
                }
            }
            role_blocks.push(arm_blk);
            result_blocks.push((arm_blk, result_arm.value_id));
            expected_labels.push(label.clone());
            arms.push(GeneralTypeArm {
                label: label.clone(),
                checkcast_bci: cast.bci(),
                binding_store_bci: bind.bci(),
                binding_slot,
                binding_value: binding_val,
                guard: None,
                result: result_arm,
            });
        }
    }

    if has_cycle && restart_predecessors.is_empty() {
        return Ok(None);
    }
    if !dominance_legal(&arms) {
        return Ok(None);
    }

    // Default arm.
    let Some(default_blk) = block_at(default_target) else {
        return Ok(None);
    };
    let Some((default_arm, default_join)) =
        verify_expr_arm(default_blk, 0, code, ops, ssa, &forbidden_locals, None)
    else {
        return Ok(None);
    };
    if record_join(default_join).is_none() {
        return Ok(None);
    }
    role_blocks.push(default_blk);
    expected_edges.push((head, default_blk));
    result_blocks.push((default_blk, default_arm.value_id));

    // Verify `head` dispatch SSA (with phis when cyclic, direct reads when fused).
    let (selector_read_expected, restart_read_expected) = if has_cycle {
        let mut sel_inputs: Vec<(&SsaBlock, Vec<PhiInput>)> =
            vec![(entry, vec![PhiInput::Value(saved)])];
        let mut idx_inputs: Vec<(&SsaBlock, Vec<PhiInput>)> =
            vec![(entry, vec![PhiInput::Value(initial_restart)])];
        for (restart_blk, adv_val) in &restart_predecessors {
            sel_inputs.push((*restart_blk, vec![PhiInput::Itself, PhiInput::Value(saved)]));
            idx_inputs.push((*restart_blk, vec![PhiInput::Value(*adv_val)]));
        }
        let Some(saved_phi) = merge_many(ssa, frames, head, local(selector_slot), &sel_inputs)
        else {
            return Ok(None);
        };
        let Some(index_phi) = merge_many(ssa, frames, head, local(restart_slot), &idx_inputs)
        else {
            return Ok(None);
        };
        if ssa.value(saved_phi.value()).replaced_by() != Some(saved) {
            return Ok(None);
        }
        (saved, index_phi.value())
    } else {
        (saved, initial_restart)
    };

    let [(sel_slot, sel_val)] = select_ins.reads() else {
        return Ok(None);
    };
    if *sel_slot != local(selector_slot) || resolved(ssa, *sel_val) != selector_read_expected {
        return Ok(None);
    }
    let Some(selector_arg) = produced(select_ins, select_ins.reads(), stack) else {
        return Ok(None);
    };
    let Some(restart_arg) = produced(
        index_ins,
        &[(local(restart_slot), restart_read_expected)],
        upper,
    ) else {
        return Ok(None);
    };
    let Some(key_val) = produced(
        invoke_ins,
        &[(upper, restart_arg), (stack, selector_arg)],
        stack,
    ) else {
        return Ok(None);
    };
    if dispatch_ins.reads() != [(stack, key_val)] {
        return Ok(None);
    }

    // Closing `join` block: exact 1 return instruction merging every result arm on `Stack(0)`.
    let Some(join_bci) = join_bci else {
        return Ok(None);
    };
    let Some(join_blk) = block_at(join_bci) else {
        return Ok(None);
    };
    let [ret_ins] = join_blk.instructions() else {
        return Ok(None);
    };
    let Some(join_entry) = frames.entry(join_blk.block()) else {
        return Ok(None);
    };
    let [stack_top] = join_entry.stack() else {
        return Ok(None);
    };
    if !return_matches_descriptor(ret_ins.opcode(), return_desc, stack_top) {
        return Ok(None);
    }
    let join_inputs: Vec<(&SsaBlock, Vec<PhiInput>)> = result_blocks
        .iter()
        .map(|(blk, val)| (*blk, vec![PhiInput::Value(*val)]))
        .collect();
    let Some(returned_phi) = merge_many(ssa, frames, join_blk, stack, &join_inputs) else {
        return Ok(None);
    };
    let [(ret_slot, ret_val)] = ret_ins.reads() else {
        return Ok(None);
    };
    if *ret_slot != stack || resolved(ssa, *ret_val) != returned_phi.value() {
        return Ok(None);
    }
    role_blocks.push(join_blk);
    for (res_blk, _) in &result_blocks {
        expected_edges.push((*res_blk, join_blk));
    }

    // Whole-method block, edge, and instruction partition reconciliation.
    let role_ids: BTreeSet<CanonicalBlockId> =
        role_blocks.iter().map(|b| b.block().clone()).collect();
    if role_ids.len() != role_blocks.len()
        || role_ids.len() != cfg.blocks().len()
        || cfg.blocks().iter().any(|b| !role_ids.contains(b.id()))
    {
        return Ok(None);
    }
    let expected_edge_set: BTreeSet<(CanonicalBlockId, CanonicalBlockId)> = expected_edges
        .iter()
        .map(|(from, to)| (from.block().clone(), to.block().clone()))
        .collect();
    let actual_edge_set: BTreeSet<(CanonicalBlockId, CanonicalBlockId)> = cfg
        .edges()
        .iter()
        .map(|edge| (edge.from().clone(), edge.to().clone()))
        .collect();
    if expected_edge_set.len() != expected_edges.len()
        || actual_edge_set != expected_edge_set
        || cfg.edges().len() != expected_edge_set.len()
    {
        return Ok(None);
    }
    let owned_bcis: BTreeSet<u32> = role_blocks
        .iter()
        .flat_map(|b| b.instructions().iter().map(SsaInstruction::bci))
        .collect();
    if owned_bcis.len() != code.instructions.len()
        || !code
            .instructions
            .iter()
            .all(|ins| owned_bcis.contains(&ins.bci))
    {
        return Ok(None);
    }

    let (null_path, null_arm_expr, null_arm_before_index) = match null_arm {
        Some((arm, _)) => {
            let pos = arms
                .iter()
                .position(|type_arm| arm.eval_bci < type_arm.checkcast_bci)
                .unwrap_or(arms.len());
            (
                NullPath::Returns(Arm {
                    value: 0,
                    value_id: arm.value_id,
                    eval_bci: arm.eval_bci,
                    exit_bci: arm.exit_bci,
                }),
                Some(arm),
                Some(pos),
            )
        }
        None => (
            NullPath::Throws {
                check_bci: null_check_bci.expect("null_checked has check_bci"),
            },
            None,
            None,
        ),
    };
    let default_placeholder = Arm {
        value: 0,
        value_id: default_arm.value_id,
        eval_bci: default_arm.eval_bci,
        exit_bci: default_arm.exit_bci,
    };
    let general = GeneralProof {
        arms,
        null_arm: null_arm_expr,
        default_arm,
        blocks: role_ids.into_iter().collect(),
        has_cycle,
        null_arm_before_index,
    };

    Ok(Some((
        BodyProof {
            site: site.clone(),
            selector: *selector,
            selector_parameter_slot: parameter_slot,
            selector_eval_bci: select_ins.bci(),
            selector_store_bci: save_ins.bci(),
            selector_slot,
            restart_store_bci: init_ins.bci(),
            dispatch_bci: dispatch_ins.bci(),
            null_path,
            type_arms: TypeArms::General(Box::new(general)),
            default: default_placeholder,
            return_bci: ret_ins.bci(),
            owned_bcis,
        },
        expected_labels,
    )))
}
