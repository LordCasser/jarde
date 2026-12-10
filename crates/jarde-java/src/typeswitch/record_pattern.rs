//! Whole-method proof for Java 21 `SwitchBootstraps.typeSwitch` record-pattern expressions,
//! factored nested `typeSwitch` decision trees, breadth-first nested record deconstruction,
//! synthetic `MatchException` accessor handler reduction, and `SealedSelectorInput`-gated
//! `MatchException(null, null)` default omission.
//!
//! Every decision is derived strictly from CFG, SSA, frames, decoded operations, bootstrap
//! constant-pool proofs, and immutable [`RecordPatternTargetInput`] / [`SealedSelectorInput`]
//! metadata supplied on [`crate::RecoveryRequest`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use jarde_jvm::method_ir::{
    CanonicalBlockId, CanonicalEdgeKind, CfgCompleteness, Definition, FrameTable, MethodIr,
    PhiInput, Slot, SsaBlock, SsaInstruction, SsaTable, ValueId, parameter_positions,
};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    CpEntryKind, DescriptorKind, MethodCodeFacts, cp_entry, descriptor_facts,
};
use jarde_reader::model::JvmBytes;

use super::guarded::{
    ACC_ABSTRACT, ACC_NATIVE, ACC_SYNCHRONIZED, ExprArm, GuardExprProof, MAX_GUARD_BLOCKS,
    is_final_or_primitive_array, jump, load_slot, merge_many, produced, recognize_restart_block,
    resolved, return_matches_descriptor, store_slot,
};
use super::{
    Arm, BodyProof, NULL_KEY, NullPath, POP, REQUIRE_NON_NULL, TypeArms, TypeSwitchArg,
    verify_type_switch,
};
use crate::ast::Type;
use crate::decode::Operations;
use crate::facts::{CompareOp, ConstantValue, DynamicSite, InvokeKind, Operation};
use crate::report::{RecordPatternTargetInput, SealedSelectorInput};
use crate::stop::{StopReason, charge, poll};

const THROWABLE_CLASS: &[u8] = b"java/lang/Throwable";
const THROWABLE_TO_STRING_NAME: &[u8] = b"toString";
const THROWABLE_TO_STRING_DESC: &[u8] = b"()Ljava/lang/String;";
const MATCH_EXCEPTION_CLASS: &[u8] = b"java/lang/MatchException";
const MATCH_EXCEPTION_INIT_NAME: &[u8] = b"<init>";
const MATCH_EXCEPTION_INIT_DESC: &[u8] = b"(Ljava/lang/String;Ljava/lang/Throwable;)V";
const OBJECT_CLASS: &[u8] = b"java/lang/Object";

/// Hard recursion/size caps preventing adversarial or pathological nesting from unbounded work.
const MAX_SWITCH_DEPTH: usize = 8;
const MAX_RECORD_DEPTH: usize = 8;
const MAX_PENDING_COMPONENTS: usize = 64;

/// JVM primitive type metadata (JVMS §4.3.2 / JLS §5.1.7) for boxing and unboxing in factored
/// primitive record-component switches.
#[derive(Clone)]
struct PrimitiveSpec {
    descriptor: &'static [u8],
    ty: Type,
    box_class: &'static [u8],
    value_of_desc: &'static [u8],
    unbox_method: &'static [u8],
    unbox_desc: &'static [u8],
}

const PRIMITIVE_SPECS: [PrimitiveSpec; 8] = [
    PrimitiveSpec {
        descriptor: b"B",
        ty: Type::Byte,
        box_class: b"java/lang/Byte",
        value_of_desc: b"(B)Ljava/lang/Byte;",
        unbox_method: b"byteValue",
        unbox_desc: b"()B",
    },
    PrimitiveSpec {
        descriptor: b"C",
        ty: Type::Char,
        box_class: b"java/lang/Character",
        value_of_desc: b"(C)Ljava/lang/Character;",
        unbox_method: b"charValue",
        unbox_desc: b"()C",
    },
    PrimitiveSpec {
        descriptor: b"D",
        ty: Type::Double,
        box_class: b"java/lang/Double",
        value_of_desc: b"(D)Ljava/lang/Double;",
        unbox_method: b"doubleValue",
        unbox_desc: b"()D",
    },
    PrimitiveSpec {
        descriptor: b"F",
        ty: Type::Float,
        box_class: b"java/lang/Float",
        value_of_desc: b"(F)Ljava/lang/Float;",
        unbox_method: b"floatValue",
        unbox_desc: b"()F",
    },
    PrimitiveSpec {
        descriptor: b"I",
        ty: Type::Int,
        box_class: b"java/lang/Integer",
        value_of_desc: b"(I)Ljava/lang/Integer;",
        unbox_method: b"intValue",
        unbox_desc: b"()I",
    },
    PrimitiveSpec {
        descriptor: b"J",
        ty: Type::Long,
        box_class: b"java/lang/Long",
        value_of_desc: b"(J)Ljava/lang/Long;",
        unbox_method: b"longValue",
        unbox_desc: b"()J",
    },
    PrimitiveSpec {
        descriptor: b"S",
        ty: Type::Short,
        box_class: b"java/lang/Short",
        value_of_desc: b"(S)Ljava/lang/Short;",
        unbox_method: b"shortValue",
        unbox_desc: b"()S",
    },
    PrimitiveSpec {
        descriptor: b"Z",
        ty: Type::Boolean,
        box_class: b"java/lang/Boolean",
        value_of_desc: b"(Z)Ljava/lang/Boolean;",
        unbox_method: b"booleanValue",
        unbox_desc: b"()Z",
    },
];

fn primitive_spec(descriptor: &[u8]) -> Option<PrimitiveSpec> {
    PRIMITIVE_SPECS
        .iter()
        .find(|spec| spec.descriptor == descriptor)
        .cloned()
}

/// Converts a JVM reference/array field descriptor (`Ljava/lang/String;` or `[I`) to its constant-pool
/// internal class name (`java/lang/String` or `[I`).
fn descriptor_to_internal_class(descriptor: &[u8]) -> Option<JvmBytes> {
    if descriptor.starts_with(b"L") && descriptor.ends_with(b";") && descriptor.len() > 2 {
        Some(JvmBytes(descriptor[1..descriptor.len() - 1].to_vec()))
    } else if descriptor.starts_with(b"[") {
        Some(JvmBytes(descriptor.to_vec()))
    } else {
        None
    }
}

/// Converts a constant-pool internal class name (`java/lang/String` or `[I`) to its JVM field
/// descriptor (`Ljava/lang/String;` or `[I`).
fn internal_class_to_descriptor(class_name: &[u8]) -> JvmBytes {
    if class_name.starts_with(b"[") {
        JvmBytes(class_name.to_vec())
    } else {
        let mut out = Vec::with_capacity(class_name.len() + 2);
        out.push(b'L');
        out.extend_from_slice(class_name);
        out.push(b';');
        JvmBytes(out)
    }
}

/// One proved leaf binding introduced by a type or record pattern.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PatternBindingProof {
    /// JVM field descriptor of the bound value (`I`, `Ljava/lang/String;`, `[I`, etc.).
    pub(crate) descriptor: JvmBytes,
    /// Local slot holding the bound value.
    pub(crate) slot: u16,
    /// BCI of the store introducing this binding (for LVT / reuse lookup).
    pub(crate) store_bci: u32,
    /// Exact SSA value stored into `slot`.
    pub(crate) value: ValueId,
}

/// One component sub-pattern of a proved record deconstruction pattern, in declared component order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RecordComponentProof {
    /// Leaf component binding (`int x`, `String s`, `Pair p`, etc.).
    Binding(PatternBindingProof),
    /// Nested record deconstruction (`Pair(int x, String s)`).
    Record {
        /// Internal binary name of the nested record class.
        class_name: JvmBytes,
        /// BCI of the `instanceof` / `checkcast` establishing this nested record match.
        match_bci: u32,
        /// Ordered component sub-patterns matching the nested record's `Record` attribute.
        components: Vec<RecordComponentProof>,
    },
}

impl RecordComponentProof {
    pub(crate) fn collect_class_labels(&self, out: &mut Vec<JvmBytes>) {
        match self {
            Self::Binding(binding) => {
                if let Some(cls) = descriptor_to_internal_class(&binding.descriptor.0) {
                    out.push(cls);
                }
            }
            Self::Record {
                class_name,
                components,
                ..
            } => {
                out.push(class_name.clone());
                for comp in components {
                    comp.collect_class_labels(out);
                }
            }
        }
    }
}

/// The proved pattern of one non-null arm in a Java 21 pattern switch expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ArmPatternProof {
    /// Plain type pattern (`case T name [when guard] -> expr`), including unconditional total
    /// patterns (`case Object other -> expr`) folded into the switch `default`.
    Type {
        label: JvmBytes,
        checkcast_bci: Option<u32>,
        binding: PatternBindingProof,
    },
    /// Record deconstruction pattern (`case R(p1, p2, ...) [when guard] -> expr`).
    Record {
        class_name: JvmBytes,
        checkcast_bci: u32,
        components: Vec<RecordComponentProof>,
    },
}

impl ArmPatternProof {
    pub(crate) fn top_level_class(&self) -> &JvmBytes {
        match self {
            Self::Type { label, .. } => label,
            Self::Record { class_name, .. } => class_name,
        }
    }

    pub(crate) fn first_match_bci(&self) -> u32 {
        match self {
            Self::Type {
                checkcast_bci,
                binding,
                ..
            } => checkcast_bci.unwrap_or(binding.store_bci),
            Self::Record { checkcast_bci, .. } => *checkcast_bci,
        }
    }

    pub(crate) fn collect_class_labels(&self, out: &mut Vec<JvmBytes>) {
        match self {
            Self::Type { label, .. } => out.push(label.clone()),
            Self::Record {
                class_name,
                components,
                ..
            } => {
                out.push(class_name.clone());
                for comp in components {
                    comp.collect_class_labels(out);
                }
            }
        }
    }
}

/// One proved non-null arm of a Java 21 pattern switch expression, in source order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PatternSwitchArm {
    pub(crate) pattern: ArmPatternProof,
    pub(crate) guard: Option<GuardExprProof>,
    pub(crate) result: ExprArm,
}

/// Whole-method certificate for Java 21 `SwitchBootstraps.typeSwitch` pattern switch expressions
/// (supporting record patterns, factored nested `typeSwitch` loops, breadth-first nested
/// deconstruction, plain type patterns, `case null`, `when` guards, non-`Object` selectors, and
/// `SealedSelectorInput`-gated `MatchException(null, null)` omission).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PatternSwitchProof {
    /// Internal binary class name of the switch selector parameter (e.g. `java/lang/Object` or
    /// `bench/Shape`).
    pub(crate) selector_class: JvmBytes,
    /// Ordered non-null pattern arms in source order.
    pub(crate) arms: Vec<PatternSwitchArm>,
    /// Optional explicit `case null -> expr` arm.
    pub(crate) null_arm: Option<ExprArm>,
    /// Insertion index of `case null` among `arms`, derived from bytecode layout.
    pub(crate) null_arm_before_index: Option<usize>,
    /// Independent `default -> expr` arm, or `None` when omitted via proved sealed exhaustiveness
    /// or an unconditional total final arm (such as `case Object other`).
    pub(crate) default_arm: Option<ExprArm>,
    /// All canonical blocks belonging to the method (including inner switches and synthetic
    /// `MatchException` handlers).
    pub(crate) blocks: Vec<CanonicalBlockId>,
    /// Whether the outer switch or any inner switch contains a restart cycle.
    pub(crate) has_cycle: bool,
    /// Whether the method carries synthetic `MatchException` accessor exception handlers.
    pub(crate) has_exception_handlers: bool,
    /// Verified synthetic `MatchException(t.toString(), t)` handler blocks.
    pub(crate) synthetic_match_exception_handlers: Vec<CanonicalBlockId>,
    /// BCI of the omitted synthetic `throw new MatchException(null, null)` default block, if any.
    pub(crate) synthetic_default_match_exception_bci: Option<u32>,
    /// All constant-pool internal class labels referenced anywhere in `arms` (including nested
    /// record classes and reference component bindings).
    pub(crate) class_labels: Vec<JvmBytes>,
}

/// Proves that the whole static method analyzed in `ir` is a Java 21 `SwitchBootstraps.typeSwitch`
/// pattern switch expression (including record patterns, factored nested switches, breadth-first
/// nested record deconstruction, synthetic `MatchException` accessor handlers, and sealed
/// exhaustive `MatchException(null, null)` omission).
///
/// Refuses (`Ok(None)`) any shape that violates structural CFG/SSA/frame invariants, carries a
/// non-accessor call in an exception range, contains a custom `catch` body or `MatchException`
/// message literal, accesses components out of declared record order, or omits `default` without
/// an exhaustive [`SealedSelectorInput`]. `Err` is strictly budget or cancellation.
pub(crate) fn prove_record_pattern_switch_body(
    ir: &MethodIr,
    record_targets: &[RecordPatternTargetInput],
    sealed_selectors: &[SealedSelectorInput],
    budget: &mut Budget,
) -> Result<Option<BodyProof>, StopReason> {
    let (Some(cfg), Some(ssa), Some(frames), Some(code), Some(decl)) = (
        ir.canonical(),
        ir.ssa(),
        ir.frames(),
        ir.code(),
        ir.declaration(),
    ) else {
        return Ok(None);
    };
    if !decl.is_static()
        || decl.access_flags() & (ACC_SYNCHRONIZED | ACC_NATIVE | ACC_ABSTRACT) != 0
        || ir.bootstrap_methods().is_empty()
        || !matches!(cfg.completeness(), CfgCompleteness::Complete)
        || !cfg.unreachable().is_empty()
        || code.stopped_at.is_some()
        || cfg.blocks().len() != ssa.blocks().len()
        || cfg.blocks().iter().any(|block| block.id().is_clone())
        || cfg.edges().iter().any(|edge| {
            !matches!(
                edge.kind(),
                CanonicalEdgeKind::Normal | CanonicalEdgeKind::Exception { .. }
            )
        })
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
            + code.exception_handlers.len()
            + decl.descriptor().0.len()) as u64,
        Some(0),
    )?;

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

    let ops = Operations::of(code, ir.constant_pool());
    let block_map: BTreeMap<u32, &SsaBlock> = ssa
        .blocks()
        .iter()
        .map(|block| (block.block().bci(), block))
        .collect();
    if block_map.len() != ssa.blocks().len() {
        return Ok(None);
    }

    // Index record targets deterministically; reject duplicate conflicting entries.
    let mut record_map: BTreeMap<&[u8], &RecordPatternTargetInput> = BTreeMap::new();
    for target in record_targets {
        if let Some(existing) = record_map.insert(target.class_name.0.as_slice(), target)
            && existing.components != target.components
        {
            return Ok(None);
        }
    }

    // Verify EVERY exception-table row up front:
    // - catch_type MUST be `java/lang/Throwable`
    // - range MUST span EXACTLY one instruction `[call_bci, next_bci(call_bci))`
    // - handler block MUST be the exact 8-instruction synthetic `MatchException(t.toString(), t)`
    // - no two rows may overlap on the same `call_bci`
    let mut protected_rows: BTreeMap<u32, (u32, &SsaBlock)> = BTreeMap::new();
    let mut verified_handlers: BTreeMap<CanonicalBlockId, &SsaBlock> = BTreeMap::new();
    for row in &code.exception_handlers {
        poll(budget, Some(row.start_bci))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(row.start_bci),
        )?;
        let Some(catch_cp) = row.catch_type_index else {
            return Ok(None);
        };
        let Ok(catch_entry) = cp_entry(ir.constant_pool(), catch_cp) else {
            return Ok(None);
        };
        let CpEntryKind::Class { name, .. } = &catch_entry.kind else {
            return Ok(None);
        };
        if name.0 != THROWABLE_CLASS {
            return Ok(None);
        }
        if ops.next_bci(row.start_bci) != Some(row.end_bci) {
            return Ok(None);
        }
        let Some(&handler_blk) = block_map.get(&row.handler_bci) else {
            return Ok(None);
        };
        if !verified_handlers.contains_key(handler_blk.block()) {
            if !verify_synthetic_accessor_match_exception_handler(handler_blk, &ops, ssa, frames) {
                return Ok(None);
            }
            verified_handlers.insert(handler_blk.block().clone(), handler_blk);
        }
        if protected_rows
            .insert(row.start_bci, (row.ordinal, handler_blk))
            .is_some()
        {
            return Ok(None);
        }
    }

    let mut ctx = ProofCtx {
        ir,
        code,
        ops: &ops,
        ssa,
        frames,
        block_map,
        record_map,
        protected_rows,
        param_slots: decl.parameter_slots(),
        role_blocks: BTreeSet::new(),
        expected_edges: BTreeSet::new(),
        verified_bcis: BTreeSet::new(),
        claimed_handler_ordinals: BTreeSet::new(),
        result_blocks: Vec::new(),
        join_bci: None,
        arms: Vec::new(),
        any_cycle: false,
    };

    // Account for all verified synthetic accessor MatchException handler blocks and their BCIs.
    let synthetic_handlers: Vec<CanonicalBlockId> = verified_handlers.keys().cloned().collect();
    for handler_blk in verified_handlers.values() {
        ctx.role_blocks.insert(handler_blk.block().clone());
        for ins in handler_blk.instructions() {
            ctx.verified_bcis.insert(ins.bci());
        }
    }

    // Prove method entry: `aload param; [dup; requireNonNull; pop;] astore sel; iconst_0; istore restart`
    let Some(&entry) = ctx.block_map.get(&0) else {
        return Ok(None);
    };
    ctx.role_blocks.insert(entry.block().clone());
    let mut cur = Cursor {
        block: entry,
        idx: 0,
    };

    let Some((_, parameter_ins)) = cur.step(&mut ctx) else {
        return Ok(None);
    };
    let Some(parameter_slot) = load_slot(&ops, parameter_ins) else {
        return Ok(None);
    };
    let Some(param_idx) = positions.iter().position(|&slot| slot == parameter_slot) else {
        return Ok(None);
    };
    let Some(param_desc) = descriptor.parameters()[param_idx].bytes(raw_desc) else {
        return Ok(None);
    };
    let Some(selector_class) = descriptor_to_internal_class(param_desc) else {
        return Ok(None);
    };
    let stack = Slot::Stack(0);
    let upper = Slot::Stack(1);
    let local = Slot::Local;
    let [(slot, selector_val)] = parameter_ins.reads() else {
        return Ok(None);
    };
    if *slot != local(parameter_slot)
        || !matches!(ssa.value(*selector_val).def(), Definition::Entry { block, slot: s }
            if block == entry.block() && s == slot)
    {
        return Ok(None);
    }
    let Some(lifted) = produced(parameter_ins, &[(*slot, *selector_val)], stack) else {
        return Ok(None);
    };

    let null_checked = cur
        .peek(&ctx)
        .is_some_and(|(_, ins)| matches!(ops.get(ins.bci()), Some(Operation::Duplicate)));
    let (null_check_bci, saved_input) = if null_checked {
        let Some((_, dup)) = cur.step(&mut ctx) else {
            return Ok(None);
        };
        let Some((_, check)) = cur.step(&mut ctx) else {
            return Ok(None);
        };
        let Some((_, pop)) = cur.step(&mut ctx) else {
            return Ok(None);
        };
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
        (Some(check.bci()), *low)
    } else {
        (None, lifted)
    };

    let Some((_, save_ins)) = cur.step(&mut ctx) else {
        return Ok(None);
    };
    let Some((_, zero_ins)) = cur.step(&mut ctx) else {
        return Ok(None);
    };
    let Some((init_blk, init_ins)) = cur.step(&mut ctx) else {
        return Ok(None);
    };
    let (Some(selector_slot), Some(restart_slot)) =
        (store_slot(&ops, save_ins), store_slot(&ops, init_ins))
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

    // Consume outer SwitchDispatch `[aload sel, iload restart, indy typeSwitch, switch]`.
    let Some(outer_dispatch) = read_switch_dispatch(
        &mut cur,
        init_blk,
        selector_slot,
        restart_slot,
        &mut ctx,
        budget,
    )?
    else {
        return Ok(None);
    };
    let bsm_args = outer_dispatch.bsm_args.clone();
    // Outer switch labels MUST all be `CONSTANT_Class`.
    let mut outer_labels: Vec<JvmBytes> = Vec::with_capacity(bsm_args.len());
    for arg in &bsm_args {
        match arg {
            TypeSwitchArg::Class(cls) => outer_labels.push(cls.clone()),
            TypeSwitchArg::PrimitiveClass(_) => return Ok(None),
        }
    }

    // Parse outer switch cases: optional `-1` (only when `!null_checked`), contiguous `0..M`
    // where either `M == outer_labels.len()` or `M == outer_labels.len() - 1` (final unconditional
    // total arm folded into `default_target`, such as `case Object other`).
    let Some((null_target, explicit_targets, default_is_final_arm)) = parse_outer_switch_cases(
        &outer_dispatch.cases,
        outer_dispatch.default_target,
        null_checked,
        &outer_labels,
        &selector_class,
    ) else {
        return Ok(None);
    };
    if explicit_targets.is_empty() && !default_is_final_arm {
        return Ok(None);
    }

    // Optional `case null` arm.
    let null_arm = if let Some(null_t) = null_target {
        let Some(&null_blk) = ctx.block_map.get(&null_t) else {
            return Ok(None);
        };
        ctx.role_blocks.insert(null_blk.block().clone());
        ctx.expected_edges.insert((
            outer_dispatch.head_blk.block().clone(),
            null_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));
        let Some((arm, target)) = verify_expr_arm_multi(null_blk, 0, &[], &mut ctx) else {
            return Ok(None);
        };
        if ctx.record_join(target).is_none() {
            return Ok(None);
        }
        ctx.result_blocks.push((null_blk, arm.value_id));
        Some(arm)
    } else {
        None
    };

    // Walk each explicit outer arm `0..explicit_targets.len()`.
    let mut outer_restart_preds: BTreeMap<CanonicalBlockId, (&SsaBlock, ValueId)> = BTreeMap::new();
    for (k, &arm_target) in explicit_targets.iter().enumerate() {
        poll(budget, Some(arm_target))?;
        let Some(&arm_blk) = ctx.block_map.get(&arm_target) else {
            return Ok(None);
        };
        ctx.role_blocks.insert(arm_blk.block().clone());
        ctx.expected_edges.insert((
            outer_dispatch.head_blk.block().clone(),
            arm_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));
        let Some(next_key) = i64::try_from(k + 1).ok() else {
            return Ok(None);
        };
        let enclosing = SwitchLoop {
            head_blk: outer_dispatch.head_blk,
            restart_slot,
            next_key,
        };
        let arm_label = &outer_labels[k];
        if !prove_outer_arm(
            arm_blk,
            selector_slot,
            saved,
            &selector_class,
            arm_label,
            enclosing,
            &mut outer_restart_preds,
            &mut ctx,
            budget,
        )? {
            return Ok(None);
        }
    }

    // Handle outer `default_target`:
    // 1. Folded final unconditional arm (`case Object other` / `case SelectorType other`)
    // 2. Synthetic `throw new MatchException(null, null)` (allowed ONLY when `SealedSelectorInput`
    //    proves exhaustive unconditional coverage of EVERY permitted subtype!)
    // 3. Regular `default -> <expr>` arm.
    let Some(&default_blk) = ctx.block_map.get(&outer_dispatch.default_target) else {
        return Ok(None);
    };
    ctx.role_blocks.insert(default_blk.block().clone());
    ctx.expected_edges.insert((
        outer_dispatch.head_blk.block().clone(),
        default_blk.block().clone(),
        CanonicalEdgeKind::Normal,
    ));

    let (default_arm, synthetic_default_match_exception_bci) = if default_is_final_arm {
        let final_label = outer_labels.last().expect("non-empty outer labels");
        if !prove_folded_unconditional_default_arm(
            default_blk,
            selector_slot,
            saved,
            &selector_class,
            final_label,
            &mut ctx,
        ) {
            return Ok(None);
        }
        (None, None)
    } else if verify_synthetic_default_match_exception_block(default_blk, &ops, ssa) {
        // STRICT GATE: MUST NOT omit `default` unless `SealedSelectorInput` proves exhaustive
        // unconditional coverage of every permitted subtype of `selector_class`!
        if !sealed_selector_exhaustively_covered(
            &selector_class,
            &ctx.arms,
            sealed_selectors,
            &ctx.record_map,
        ) {
            return Ok(None);
        }
        for ins in default_blk.instructions() {
            ctx.verified_bcis.insert(ins.bci());
        }
        (None, Some(outer_dispatch.default_target))
    } else {
        let Some((def_arm, def_join)) = verify_expr_arm_multi(default_blk, 0, &[], &mut ctx) else {
            return Ok(None);
        };
        if ctx.record_join(def_join).is_none() {
            return Ok(None);
        }
        ctx.result_blocks.push((default_blk, def_arm.value_id));
        (Some(def_arm), None)
    };

    // Verify outer switch dispatch SSA (cyclic phis or acyclic direct reads).
    if !verify_switch_dispatch_ssa(
        &outer_dispatch,
        init_blk,
        selector_slot,
        saved,
        restart_slot,
        initial_restart,
        &outer_restart_preds,
        ssa,
        frames,
    ) {
        return Ok(None);
    }
    if !outer_restart_preds.is_empty() {
        ctx.any_cycle = true;
    }

    // Verify pattern dominance across recovered arms.
    if !pattern_dominance_legal(&ctx.arms, &ctx.record_map) {
        return Ok(None);
    }

    // Verify closing `join_blk`: single return instruction merging every result arm on `Stack(0)`.
    let Some(join_bci) = ctx.join_bci else {
        return Ok(None);
    };
    if ctx.result_blocks.is_empty() {
        return Ok(None);
    }
    let Some(&join_blk) = ctx.block_map.get(&join_bci) else {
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
    let [(ret_slot, ret_val)] = ret_ins.reads() else {
        return Ok(None);
    };
    if *ret_slot != stack {
        return Ok(None);
    }
    if ctx.result_blocks.len() == 1 {
        if resolved(ssa, *ret_val) != ctx.result_blocks[0].1 {
            return Ok(None);
        }
    } else {
        let join_inputs: Vec<(&SsaBlock, Vec<PhiInput>)> = ctx
            .result_blocks
            .iter()
            .map(|(blk, val)| (*blk, vec![PhiInput::Value(*val)]))
            .collect();
        let Some(returned_phi) = merge_many(ssa, frames, join_blk, stack, &join_inputs) else {
            return Ok(None);
        };
        if resolved(ssa, *ret_val) != returned_phi.value() {
            return Ok(None);
        }
    }
    ctx.role_blocks.insert(join_blk.block().clone());
    ctx.verified_bcis.insert(ret_ins.bci());
    for (res_blk, _) in &ctx.result_blocks {
        ctx.expected_edges.insert((
            res_blk.block().clone(),
            join_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));
    }

    // STRICT WHOLE-METHOD RECONCILIATION:
    // 1. Every exception-table row was claimed by a proved 1-instruction record component accessor.
    if ctx.claimed_handler_ordinals.len() != code.exception_handlers.len() {
        return Ok(None);
    }
    // 2. Every canonical block is accounted for (zero missing, zero extra).
    let actual_blocks: BTreeSet<CanonicalBlockId> =
        cfg.blocks().iter().map(|b| b.id().clone()).collect();
    if ctx.role_blocks != actual_blocks {
        return Ok(None);
    }
    // 3. Every canonical edge (normal AND exceptional) matches exactly.
    let actual_edges: BTreeSet<(CanonicalBlockId, CanonicalBlockId, CanonicalEdgeKind)> = cfg
        .edges()
        .iter()
        .map(|edge| (edge.from().clone(), edge.to().clone(), edge.kind()))
        .collect();
    if actual_edges != ctx.expected_edges || cfg.edges().len() != ctx.expected_edges.len() {
        return Ok(None);
    }
    // 4. Every instruction in `code.instructions` was explicitly verified (zero dropped bytecode).
    let all_code_bcis: BTreeSet<u32> = code.instructions.iter().map(|ins| ins.bci).collect();
    if ctx.verified_bcis != all_code_bcis {
        return Ok(None);
    }

    let (null_path, null_arm_before_index) = match &null_arm {
        Some(arm) => {
            let pos = ctx
                .arms
                .iter()
                .position(|pattern_arm| arm.eval_bci < pattern_arm.pattern.first_match_bci())
                .unwrap_or(ctx.arms.len());
            (
                NullPath::Returns(Arm {
                    value: 0,
                    value_id: arm.value_id,
                    eval_bci: arm.eval_bci,
                    exit_bci: arm.exit_bci,
                }),
                Some(pos),
            )
        }
        None => (
            NullPath::Throws {
                check_bci: null_check_bci.expect("null_checked has check_bci"),
            },
            None,
        ),
    };
    let default_placeholder = match &default_arm {
        Some(arm) => Arm {
            value: 0,
            value_id: arm.value_id,
            eval_bci: arm.eval_bci,
            exit_bci: arm.exit_bci,
        },
        None => {
            let Some(first) = ctx.arms.first() else {
                return Ok(None);
            };
            Arm {
                value: 0,
                value_id: first.result.value_id,
                eval_bci: first.result.eval_bci,
                exit_bci: first.result.exit_bci,
            }
        }
    };

    let mut class_labels = Vec::new();
    for arm in &ctx.arms {
        arm.pattern.collect_class_labels(&mut class_labels);
    }

    let pattern_proof = PatternSwitchProof {
        selector_class,
        arms: ctx.arms,
        null_arm,
        null_arm_before_index,
        default_arm,
        blocks: actual_blocks.into_iter().collect(),
        has_cycle: ctx.any_cycle,
        has_exception_handlers: !code.exception_handlers.is_empty(),
        synthetic_match_exception_handlers: synthetic_handlers,
        synthetic_default_match_exception_bci,
        class_labels,
    };

    Ok(Some(BodyProof {
        site: outer_dispatch.site,
        selector: *selector_val,
        selector_parameter_slot: parameter_slot,
        selector_eval_bci: outer_dispatch.select_ins.bci(),
        selector_store_bci: save_ins.bci(),
        selector_slot,
        restart_store_bci: init_ins.bci(),
        dispatch_bci: outer_dispatch.dispatch_ins.bci(),
        null_path,
        type_arms: TypeArms::Pattern(Box::new(pattern_proof)),
        default: default_placeholder,
        return_bci: ret_ins.bci(),
        owned_bcis: all_code_bcis,
    }))
}

struct ProofCtx<'a> {
    ir: &'a MethodIr,
    code: &'a MethodCodeFacts,
    ops: &'a Operations,
    ssa: &'a SsaTable,
    frames: &'a FrameTable,
    block_map: BTreeMap<u32, &'a SsaBlock>,
    record_map: BTreeMap<&'a [u8], &'a RecordPatternTargetInput>,
    protected_rows: BTreeMap<u32, (u32, &'a SsaBlock)>,
    param_slots: u16,
    role_blocks: BTreeSet<CanonicalBlockId>,
    expected_edges: BTreeSet<(CanonicalBlockId, CanonicalBlockId, CanonicalEdgeKind)>,
    verified_bcis: BTreeSet<u32>,
    claimed_handler_ordinals: BTreeSet<u32>,
    result_blocks: Vec<(&'a SsaBlock, ValueId)>,
    join_bci: Option<u32>,
    arms: Vec<PatternSwitchArm>,
    any_cycle: bool,
}

impl<'a> ProofCtx<'a> {
    fn record_join(&mut self, target: u32) -> Option<()> {
        match self.join_bci {
            None => {
                self.join_bci = Some(target);
                Some(())
            }
            Some(existing) if existing == target => Some(()),
            Some(_) => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Cursor<'a> {
    block: &'a SsaBlock,
    idx: usize,
}

impl<'a> Cursor<'a> {
    fn can_fallthrough(ops: &Operations, ins: &SsaInstruction) -> bool {
        !matches!(
            ops.get(ins.bci()),
            Some(
                Operation::Transfer
                    | Operation::Comparison { .. }
                    | Operation::Switch { .. }
                    | Operation::Return
                    | Operation::Throw
            )
        )
    }

    fn peek(&self, ctx: &ProofCtx<'a>) -> Option<(&'a SsaBlock, &'a SsaInstruction)> {
        if let Some(ins) = self.block.instructions().get(self.idx) {
            return Some((self.block, ins));
        }
        let last = self.block.instructions().last()?;
        if !Self::can_fallthrough(ctx.ops, last) {
            return None;
        }
        let next_bci = ctx.ops.next_bci(last.bci())?;
        let next_blk = *ctx.block_map.get(&next_bci)?;
        Some((next_blk, next_blk.instructions().first()?))
    }

    fn advance_if_at_end(&mut self, ctx: &mut ProofCtx<'a>) -> Option<()> {
        if self.idx < self.block.instructions().len() {
            return Some(());
        }
        let last = self.block.instructions().last()?;
        if !Self::can_fallthrough(ctx.ops, last) {
            return None;
        }
        let next_bci = ctx.ops.next_bci(last.bci())?;
        let next_blk = *ctx.block_map.get(&next_bci)?;
        ctx.role_blocks.insert(next_blk.block().clone());
        ctx.expected_edges.insert((
            self.block.block().clone(),
            next_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));
        self.block = next_blk;
        self.idx = 0;
        (!self.block.instructions().is_empty()).then_some(())
    }

    fn step(&mut self, ctx: &mut ProofCtx<'a>) -> Option<(&'a SsaBlock, &'a SsaInstruction)> {
        self.advance_if_at_end(ctx)?;
        let ins = &self.block.instructions()[self.idx];
        self.idx += 1;
        ctx.verified_bcis.insert(ins.bci());
        Some((self.block, ins))
    }
}

#[derive(Clone, Copy)]
struct SwitchLoop<'a> {
    head_blk: &'a SsaBlock,
    restart_slot: u16,
    next_key: i64,
}

struct SwitchDispatch<'a> {
    head_blk: &'a SsaBlock,
    select_ins: &'a SsaInstruction,
    index_ins: &'a SsaInstruction,
    invoke_ins: &'a SsaInstruction,
    dispatch_ins: &'a SsaInstruction,
    site: DynamicSite,
    bsm_args: Vec<TypeSwitchArg>,
    cases: Vec<(i64, u32)>,
    default_target: u32,
}

fn read_switch_dispatch<'a>(
    cur: &mut Cursor<'a>,
    init_blk: &'a SsaBlock,
    sel_slot: u16,
    restart_slot: u16,
    ctx: &mut ProofCtx<'a>,
    budget: &mut Budget,
) -> Result<Option<SwitchDispatch<'a>>, StopReason> {
    if cur.advance_if_at_end(ctx).is_none() {
        return Ok(None);
    }
    let head_blk = cur.block;
    // The 4 dispatch instructions MUST sit contiguously at the tail of `head_blk`.
    if head_blk.instructions().len() != cur.idx + 4 {
        return Ok(None);
    }
    if head_blk.block() != init_blk.block() && cur.idx != 0 {
        return Ok(None);
    }
    let (
        Some((b0, select_ins)),
        Some((b1, index_ins)),
        Some((b2, invoke_ins)),
        Some((b3, dispatch_ins)),
    ) = (cur.step(ctx), cur.step(ctx), cur.step(ctx), cur.step(ctx))
    else {
        return Ok(None);
    };
    if b0.block() != head_blk.block()
        || b1.block() != head_blk.block()
        || b2.block() != head_blk.block()
        || b3.block() != head_blk.block()
    {
        return Ok(None);
    }
    if load_slot(ctx.ops, select_ins) != Some(sel_slot)
        || load_slot(ctx.ops, index_ins) != Some(restart_slot)
    {
        return Ok(None);
    }
    let Some(Operation::InvokeDynamic(site)) = ctx.ops.get(invoke_ins.bci()) else {
        return Ok(None);
    };
    let site = site.clone();
    let Some((cases, default_target)) = ctx.ops.get(dispatch_ins.bci()).and_then(Operation::switch)
    else {
        return Ok(None);
    };
    let cases = cases.to_vec();
    let Some(bsm_args) = verify_type_switch(
        &site,
        ctx.ir.bootstrap_methods(),
        ctx.ir.constant_pool(),
        budget,
        invoke_ins.bci(),
    )?
    else {
        return Ok(None);
    };
    Ok(Some(SwitchDispatch {
        head_blk,
        select_ins,
        index_ins,
        invoke_ins,
        dispatch_ins,
        site,
        bsm_args,
        cases,
        default_target,
    }))
}

#[allow(clippy::too_many_arguments)]
fn verify_switch_dispatch_ssa(
    dispatch: &SwitchDispatch<'_>,
    init_blk: &SsaBlock,
    sel_slot: u16,
    saved_sel: ValueId,
    restart_slot: u16,
    init_restart: ValueId,
    restart_preds: &BTreeMap<CanonicalBlockId, (&SsaBlock, ValueId)>,
    ssa: &SsaTable,
    frames: &FrameTable,
) -> bool {
    let stack = Slot::Stack(0);
    let upper = Slot::Stack(1);
    let local = Slot::Local;

    let (expected_sel, expected_restart) = if restart_preds.is_empty() {
        (saved_sel, init_restart)
    } else {
        if dispatch.head_blk.block() == init_blk.block()
            || dispatch.head_blk.instructions().len() != 4
        {
            return false;
        }
        let mut sel_inputs: Vec<(&SsaBlock, Vec<PhiInput>)> =
            vec![(init_blk, vec![PhiInput::Value(saved_sel)])];
        let mut idx_inputs: Vec<(&SsaBlock, Vec<PhiInput>)> =
            vec![(init_blk, vec![PhiInput::Value(init_restart)])];
        for (rblk, adv_val) in restart_preds.values() {
            sel_inputs.push((*rblk, vec![PhiInput::Itself, PhiInput::Value(saved_sel)]));
            idx_inputs.push((*rblk, vec![PhiInput::Value(*adv_val)]));
        }
        let Some(saved_phi) =
            merge_many(ssa, frames, dispatch.head_blk, local(sel_slot), &sel_inputs)
        else {
            return false;
        };
        let Some(index_phi) = merge_many(
            ssa,
            frames,
            dispatch.head_blk,
            local(restart_slot),
            &idx_inputs,
        ) else {
            return false;
        };
        if ssa.value(saved_phi.value()).replaced_by() != Some(saved_sel) {
            return false;
        }
        (saved_sel, index_phi.value())
    };

    let [(sel_read_slot, sel_read_val)] = dispatch.select_ins.reads() else {
        return false;
    };
    if *sel_read_slot != local(sel_slot) || resolved(ssa, *sel_read_val) != expected_sel {
        return false;
    }
    let Some(sel_arg) = produced(dispatch.select_ins, dispatch.select_ins.reads(), stack) else {
        return false;
    };
    let [(idx_read_slot, idx_read_val)] = dispatch.index_ins.reads() else {
        return false;
    };
    if *idx_read_slot != local(restart_slot) || resolved(ssa, *idx_read_val) != expected_restart {
        return false;
    }
    let Some(idx_arg) = produced(dispatch.index_ins, dispatch.index_ins.reads(), upper) else {
        return false;
    };
    let Some(key_val) = produced(
        dispatch.invoke_ins,
        &[(upper, idx_arg), (stack, sel_arg)],
        stack,
    ) else {
        return false;
    };
    dispatch.dispatch_ins.reads() == [(stack, key_val)]
}

fn parse_outer_switch_cases(
    cases: &[(i64, u32)],
    default_target: u32,
    null_checked: bool,
    outer_labels: &[JvmBytes],
    selector_class: &JvmBytes,
) -> Option<(Option<u32>, Vec<u32>, bool)> {
    let (null_target, rest) = if null_checked {
        (None, cases)
    } else {
        let ((first_key, null_t), rest) = cases.split_first()?;
        if *first_key != NULL_KEY || *null_t == default_target {
            return None;
        }
        (Some(*null_t), rest)
    };
    let mut explicit_targets = Vec::with_capacity(rest.len());
    for (idx, (key, target)) in rest.iter().enumerate() {
        if i64::try_from(idx).ok() != Some(*key) || *target == default_target {
            return None;
        }
        if null_target == Some(*target) {
            return None;
        }
        explicit_targets.push(*target);
    }
    if explicit_targets.len() == outer_labels.len() {
        Some((null_target, explicit_targets, false))
    } else if explicit_targets.len() + 1 == outer_labels.len() {
        let final_label = outer_labels.last()?;
        // Only an unconditional selector-compatible final pattern (e.g. `case Object other` or
        // `case Shape other`) can be folded into the outer switch `default`.
        if final_label == selector_class || final_label.0 == OBJECT_CLASS {
            Some((null_target, explicit_targets, true))
        } else {
            None
        }
    } else {
        None
    }
}

fn parse_inner_switch_cases(
    cases: &[(i64, u32)],
    default_target: u32,
    arg_count: usize,
    is_primitive: bool,
) -> Option<(Vec<u32>, bool)> {
    let (neg1_target, rest) = match cases.split_first() {
        Some(((key, target), rest)) if *key == NULL_KEY => (Some(*target), rest),
        _ => (None, cases),
    };
    let mut targets = Vec::with_capacity(arg_count);
    for (idx, (key, target)) in rest.iter().enumerate() {
        if i64::try_from(idx).ok() != Some(*key) {
            return None;
        }
        targets.push(*target);
    }
    let default_is_outer_restart = if targets.len() == arg_count {
        if targets.contains(&default_target) {
            return None;
        }
        if let Some(neg1) = neg1_target {
            if is_primitive {
                // Boxed primitives are never null; javac routes `-1` to either the last arm or
                // the inner switch default.
                if neg1 != default_target && Some(&neg1) != targets.last() {
                    return None;
                }
            } else if neg1 != default_target {
                return None;
            }
        }
        true
    } else if targets.len() + 1 == arg_count {
        if targets.contains(&default_target) {
            return None;
        }
        if let Some(neg1) = neg1_target
            && neg1 != default_target
        {
            return None;
        }
        targets.push(default_target);
        false
    } else {
        return None;
    };
    // Distinct targets for each logical arm key `0..arg_count`.
    let distinct: BTreeSet<u32> = targets.iter().copied().collect();
    if distinct.len() != targets.len() {
        return None;
    }
    Some((targets, default_is_outer_restart))
}

fn record_restart_target<'a>(
    target_bci: u32,
    enclosing: SwitchLoop<'a>,
    restart_preds: &mut BTreeMap<CanonicalBlockId, (&'a SsaBlock, ValueId)>,
    ctx: &mut ProofCtx<'a>,
) -> Option<&'a SsaBlock> {
    let restart_blk = *ctx.block_map.get(&target_bci)?;
    let adv_val = recognize_restart_block(
        restart_blk,
        enclosing.next_key,
        enclosing.restart_slot,
        enclosing.head_blk.block().bci(),
        ctx.code,
        ctx.ops,
    )?;
    if let Some((_, existing_adv)) = restart_preds.get(restart_blk.block()) {
        if *existing_adv != adv_val {
            return None;
        }
    } else {
        restart_preds.insert(restart_blk.block().clone(), (restart_blk, adv_val));
    }
    ctx.role_blocks.insert(restart_blk.block().clone());
    for ins in restart_blk.instructions() {
        ctx.verified_bcis.insert(ins.bci());
    }
    ctx.expected_edges.insert((
        restart_blk.block().clone(),
        enclosing.head_blk.block().clone(),
        CanonicalEdgeKind::Normal,
    ));
    Some(restart_blk)
}

#[allow(clippy::too_many_arguments)]
fn prove_outer_arm<'a>(
    arm_blk: &'a SsaBlock,
    selector_slot: u16,
    saved: ValueId,
    selector_class: &JvmBytes,
    arm_label: &JvmBytes,
    enclosing: SwitchLoop<'a>,
    outer_restart_preds: &mut BTreeMap<CanonicalBlockId, (&'a SsaBlock, ValueId)>,
    ctx: &mut ProofCtx<'a>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let stack = Slot::Stack(0);
    let local = Slot::Local;
    let mut cur = Cursor {
        block: arm_blk,
        idx: 0,
    };

    // `aload selector_slot; [checkcast arm_label;] astore target_slot`
    let Some((_, reload)) = cur.step(ctx) else {
        return Ok(false);
    };
    if load_slot(ctx.ops, reload) != Some(selector_slot) {
        return Ok(false);
    }
    let [(reload_slot, reload_val)] = reload.reads() else {
        return Ok(false);
    };
    if *reload_slot != local(selector_slot) || resolved(ctx.ssa, *reload_val) != saved {
        return Ok(false);
    }
    let Some(subject) = produced(reload, reload.reads(), stack) else {
        return Ok(false);
    };

    let (checkcast_bci, cast_val) = match cur.peek(ctx) {
        Some((_, ins)) if matches!(ctx.ops.get(ins.bci()), Some(Operation::CheckCast { .. })) => {
            let Some((_, cast)) = cur.step(ctx) else {
                return Ok(false);
            };
            let Some(Operation::CheckCast { ty }) = ctx.ops.get(cast.bci()) else {
                return Ok(false);
            };
            if ty != arm_label {
                return Ok(false);
            }
            let Some(val) = produced(cast, &[(stack, subject)], stack) else {
                return Ok(false);
            };
            (Some(cast.bci()), val)
        }
        _ => {
            if arm_label != selector_class && arm_label.0 != OBJECT_CLASS {
                return Ok(false);
            }
            (None, subject)
        }
    };

    let Some((_, bind_ins)) = cur.step(ctx) else {
        return Ok(false);
    };
    let Some(target_slot) = store_slot(ctx.ops, bind_ins) else {
        return Ok(false);
    };
    if target_slot < ctx.param_slots
        || target_slot == selector_slot
        || target_slot == enclosing.restart_slot
    {
        return Ok(false);
    }
    let Some(target_val) = produced(bind_ins, &[(stack, cast_val)], local(target_slot)) else {
        return Ok(false);
    };

    // Decide structurally whether `arm_label` is deconstructed as a record pattern or bound as a
    // plain type pattern: check whether `target_val` feeds a `MatchException`-protected component
    // accessor of `arm_label`.
    if let Some(&rec_target) = ctx.record_map.get(arm_label.0.as_slice())
        && !rec_target.components.is_empty()
        && is_deconstructed_record_value(ctx, target_val, target_slot, arm_label)
    {
        let Some(cast_bci) = checkcast_bci else {
            return Ok(false);
        };
        let mut pending = VecDeque::with_capacity(rec_target.components.len());
        let root_components = vec![PartialRecordComponent::Pending; rec_target.components.len()];
        for (idx, comp) in rec_target.components.iter().enumerate() {
            pending.push_back(PendingComponent {
                rec_slot: target_slot,
                rec_val: target_val,
                rec_class: arm_label.clone(),
                comp_name: comp.name.clone(),
                comp_desc: comp.descriptor.clone(),
                path: vec![idx],
                record_depth: 1,
            });
        }
        let state = DeconstructState {
            root_class: arm_label.clone(),
            root_checkcast_bci: cast_bci,
            root_components,
            pending,
            active_bindings: Vec::new(),
            arm_blocks: BTreeSet::from([arm_blk.block().clone()]),
            arm_restart_blk: None,
        };
        return drain_deconstruction(cur, state, enclosing, outer_restart_preds, 0, ctx, budget);
    }

    // Plain type pattern arm (`case T binding [when guard] -> expr`).
    let binding = PatternBindingProof {
        descriptor: internal_class_to_descriptor(&arm_label.0),
        slot: target_slot,
        store_bci: bind_ins.bci(),
        value: target_val,
    };
    let active_bindings = vec![(target_slot, target_val)];
    let pattern = ArmPatternProof::Type {
        label: arm_label.clone(),
        checkcast_bci,
        binding,
    };
    Ok(finish_arm_tail(
        cur,
        pattern,
        &active_bindings,
        BTreeSet::from([arm_blk.block().clone()]),
        None,
        enclosing,
        outer_restart_preds,
        ctx,
    ))
}

fn prove_folded_unconditional_default_arm<'a>(
    default_blk: &'a SsaBlock,
    selector_slot: u16,
    saved: ValueId,
    selector_class: &JvmBytes,
    final_label: &JvmBytes,
    ctx: &mut ProofCtx<'a>,
) -> bool {
    let stack = Slot::Stack(0);
    let local = Slot::Local;
    let mut cur = Cursor {
        block: default_blk,
        idx: 0,
    };
    let Some((_, reload)) = cur.step(ctx) else {
        return false;
    };
    if load_slot(ctx.ops, reload) != Some(selector_slot) {
        return false;
    }
    let [(reload_slot, reload_val)] = reload.reads() else {
        return false;
    };
    if *reload_slot != local(selector_slot) || resolved(ctx.ssa, *reload_val) != saved {
        return false;
    }
    let Some(subject) = produced(reload, reload.reads(), stack) else {
        return false;
    };
    let (checkcast_bci, cast_val) = match cur.peek(ctx) {
        Some((_, ins)) if matches!(ctx.ops.get(ins.bci()), Some(Operation::CheckCast { .. })) => {
            let Some((_, cast)) = cur.step(ctx) else {
                return false;
            };
            let Some(Operation::CheckCast { ty }) = ctx.ops.get(cast.bci()) else {
                return false;
            };
            if ty != final_label {
                return false;
            }
            let Some(val) = produced(cast, &[(stack, subject)], stack) else {
                return false;
            };
            (Some(cast.bci()), val)
        }
        _ => {
            if final_label != selector_class && final_label.0 != OBJECT_CLASS {
                return false;
            }
            (None, subject)
        }
    };
    let Some((_, bind_ins)) = cur.step(ctx) else {
        return false;
    };
    let Some(binding_slot) = store_slot(ctx.ops, bind_ins) else {
        return false;
    };
    if binding_slot < ctx.param_slots || binding_slot == selector_slot {
        return false;
    }
    let Some(binding_val) = produced(bind_ins, &[(stack, cast_val)], local(binding_slot)) else {
        return false;
    };
    if cur.advance_if_at_end(ctx).is_none() {
        return false;
    }
    let active_bindings = [(binding_slot, binding_val)];
    let Some((result_arm, join_target)) =
        verify_expr_arm_multi(cur.block, cur.idx, &active_bindings, ctx)
    else {
        return false;
    };
    if ctx.record_join(join_target).is_none() {
        return false;
    }
    let allowed_blocks = BTreeSet::from([default_blk.block().clone(), cur.block.block().clone()]);
    if !bindings_do_not_escape(ctx.ssa, &active_bindings, &allowed_blocks) {
        return false;
    }
    ctx.result_blocks.push((cur.block, result_arm.value_id));
    ctx.arms.push(PatternSwitchArm {
        pattern: ArmPatternProof::Type {
            label: final_label.clone(),
            checkcast_bci,
            binding: PatternBindingProof {
                descriptor: internal_class_to_descriptor(&final_label.0),
                slot: binding_slot,
                store_bci: bind_ins.bci(),
                value: binding_val,
            },
        },
        guard: None,
        result: result_arm,
    });
    true
}

#[derive(Clone)]
enum PartialRecordComponent {
    Pending,
    Binding(PatternBindingProof),
    Record {
        class_name: JvmBytes,
        match_bci: u32,
        components: Vec<PartialRecordComponent>,
    },
}

fn set_at_path(
    root: &mut [PartialRecordComponent],
    path: &[usize],
    value: PartialRecordComponent,
) -> Option<()> {
    let (&first, rest) = path.split_first()?;
    let slot = root.get_mut(first)?;
    if rest.is_empty() {
        if !matches!(slot, PartialRecordComponent::Pending) {
            return None;
        }
        *slot = value;
        Some(())
    } else {
        let PartialRecordComponent::Record { components, .. } = slot else {
            return None;
        };
        set_at_path(components, rest, value)
    }
}

fn finalize_components(
    components: Vec<PartialRecordComponent>,
) -> Option<Vec<RecordComponentProof>> {
    let mut out = Vec::with_capacity(components.len());
    for item in components {
        match item {
            PartialRecordComponent::Pending => return None,
            PartialRecordComponent::Binding(b) => out.push(RecordComponentProof::Binding(b)),
            PartialRecordComponent::Record {
                class_name,
                match_bci,
                components,
            } => out.push(RecordComponentProof::Record {
                class_name,
                match_bci,
                components: finalize_components(components)?,
            }),
        }
    }
    Some(out)
}

#[derive(Clone)]
struct PendingComponent {
    rec_slot: u16,
    rec_val: ValueId,
    rec_class: JvmBytes,
    comp_name: JvmBytes,
    comp_desc: JvmBytes,
    path: Vec<usize>,
    record_depth: usize,
}

#[derive(Clone)]
struct DeconstructState<'a> {
    root_class: JvmBytes,
    root_checkcast_bci: u32,
    root_components: Vec<PartialRecordComponent>,
    pending: VecDeque<PendingComponent>,
    active_bindings: Vec<(u16, ValueId)>,
    arm_blocks: BTreeSet<CanonicalBlockId>,
    arm_restart_blk: Option<&'a SsaBlock>,
}

/// Drains the breadth-first `pending` component queue, handling unfactored primitive tautologies,
/// direct reference bindings, `instanceof` subtype/nested-record checks, and factored nested
/// `typeSwitch` loops (both primitive and reference).
#[allow(clippy::too_many_arguments)]
fn drain_deconstruction<'a>(
    mut cur: Cursor<'a>,
    mut state: DeconstructState<'a>,
    enclosing: SwitchLoop<'a>,
    enclosing_restart_preds: &mut BTreeMap<CanonicalBlockId, (&'a SsaBlock, ValueId)>,
    switch_depth: usize,
    ctx: &mut ProofCtx<'a>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let stack = Slot::Stack(0);
    let local = Slot::Local;

    while let Some(comp) = state.pending.pop_front() {
        let Some((peek_blk, peek_ins)) = cur.peek(ctx) else {
            return Ok(false);
        };
        poll(budget, Some(peek_ins.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(peek_ins.bci()),
        )?;
        state.arm_blocks.insert(peek_blk.block().clone());

        // 1. Accessor invocation: `aload rec_slot; invokevirtual Rec.comp:()<desc>`
        //    MUST sit in an exact 1-instruction synthetic `MatchException` exception-table row!
        let Some((_, rec_load)) = cur.step(ctx) else {
            return Ok(false);
        };
        if load_slot(ctx.ops, rec_load) != Some(comp.rec_slot) {
            return Ok(false);
        }
        let [(rec_read_slot, rec_read_val)] = rec_load.reads() else {
            return Ok(false);
        };
        if *rec_read_slot != local(comp.rec_slot)
            || resolved(ctx.ssa, *rec_read_val) != comp.rec_val
        {
            return Ok(false);
        }
        let Some(rec_ref) = produced(rec_load, rec_load.reads(), stack) else {
            return Ok(false);
        };

        let Some((call_blk, call_ins)) = cur.step(ctx) else {
            return Ok(false);
        };
        state.arm_blocks.insert(call_blk.block().clone());
        let Some(Operation::Invoke(call)) = ctx.ops.get(call_ins.bci()) else {
            return Ok(false);
        };
        let mut expected_accessor_desc = Vec::with_capacity(comp.comp_desc.0.len() + 2);
        expected_accessor_desc.extend_from_slice(b"()");
        expected_accessor_desc.extend_from_slice(&comp.comp_desc.0);
        if call.kind() != InvokeKind::Virtual
            || call.is_interface_reference()
            || call.raw_owner() != &comp.rec_class
            || call.raw_name() != &comp.comp_name
            || call.raw_descriptor().0 != expected_accessor_desc
        {
            return Ok(false);
        }
        let Some(comp_val) = produced(call_ins, &[(stack, rec_ref)], stack) else {
            return Ok(false);
        };

        // Claim the exact 1-instruction `MatchException` exception-table row protecting `call_ins`.
        let Some(&(handler_ord, handler_blk)) = ctx.protected_rows.get(&call_ins.bci()) else {
            return Ok(false);
        };
        ctx.claimed_handler_ordinals.insert(handler_ord);
        ctx.expected_edges.insert((
            call_blk.block().clone(),
            handler_blk.block().clone(),
            CanonicalEdgeKind::Exception {
                handler_ordinal: handler_ord,
            },
        ));

        // 2. Dispatch on primitive vs reference component shape.
        if let Some(prim) = primitive_spec(&comp.comp_desc.0) {
            let Some((_, next_ins)) = cur.peek(ctx) else {
                return Ok(false);
            };
            if matches!(ctx.ops.get(next_ins.bci()), Some(Operation::Invoke(_))) {
                // Shape 1A: Factored inner primitive `typeSwitch`!
                // `invokestatic Box.valueOf; astore inner_sel; iconst_0; istore inner_restart; inner typeSwitch`
                if switch_depth >= MAX_SWITCH_DEPTH {
                    return Ok(false);
                }
                return prove_factored_primitive_component(
                    cur,
                    comp,
                    comp_val,
                    prim,
                    state,
                    enclosing,
                    enclosing_restart_preds,
                    switch_depth + 1,
                    ctx,
                    budget,
                );
            }

            // Shape 1B: Unfactored primitive component with javac's `iconst_1; ifeq restart` tautology:
            // JDK 21-24 emits a dead copy `<t>load tmp1; <t>store tmp2` before `iconst_1; ifeq restart`;
            // JDK 25+ omits that dead copy and goes directly from `<t>store tmp1` to `iconst_1; ifeq restart`.
            let Some((_, store_tmp1)) = cur.step(ctx) else {
                return Ok(false);
            };
            let Some(tmp1_slot) = store_slot(ctx.ops, store_tmp1) else {
                return Ok(false);
            };
            let Some(tmp1_val) = produced(store_tmp1, &[(stack, comp_val)], local(tmp1_slot))
            else {
                return Ok(false);
            };

            let Some((_, after_tmp1)) = cur.peek(ctx) else {
                return Ok(false);
            };
            if !matches!(
                ctx.ops.get(after_tmp1.bci()),
                Some(Operation::Push(ConstantValue::Int(1)))
            ) {
                let Some((_, load_tmp1_a)) = cur.step(ctx) else {
                    return Ok(false);
                };
                if load_slot(ctx.ops, load_tmp1_a) != Some(tmp1_slot) {
                    return Ok(false);
                }
                let Some(copy_val) = produced(load_tmp1_a, &[(local(tmp1_slot), tmp1_val)], stack)
                else {
                    return Ok(false);
                };

                let Some((_, store_tmp2)) = cur.step(ctx) else {
                    return Ok(false);
                };
                let Some(tmp2_slot) = store_slot(ctx.ops, store_tmp2) else {
                    return Ok(false);
                };
                let Some(tmp2_val) = produced(store_tmp2, &[(stack, copy_val)], local(tmp2_slot))
                else {
                    return Ok(false);
                };
                // Dead temp copy MUST have zero instruction uses anywhere.
                if ctx
                    .ssa
                    .value(tmp2_val)
                    .uses()
                    .iter()
                    .any(|u| u.bci().is_some())
                {
                    return Ok(false);
                }
            }

            let Some((_, push_one)) = cur.step(ctx) else {
                return Ok(false);
            };
            if !matches!(
                ctx.ops.get(push_one.bci()),
                Some(Operation::Push(ConstantValue::Int(1)))
            ) {
                return Ok(false);
            }
            let Some(one_val) = produced(push_one, &[], stack) else {
                return Ok(false);
            };

            let Some((cmp_blk, cmp_ins)) = cur.step(ctx) else {
                return Ok(false);
            };
            state.arm_blocks.insert(cmp_blk.block().clone());
            let Some(Operation::Comparison {
                op: CompareOp::JumpIfZero,
                target: restart_target,
            }) = ctx.ops.get(cmp_ins.bci())
            else {
                return Ok(false);
            };
            if cmp_ins.reads() != [(stack, one_val)] {
                return Ok(false);
            }
            let Some(restart_blk) =
                record_restart_target(*restart_target, enclosing, enclosing_restart_preds, ctx)
            else {
                return Ok(false);
            };
            if let Some(existing) = state.arm_restart_blk
                && existing.block() != restart_blk.block()
            {
                return Ok(false);
            }
            state.arm_restart_blk = Some(restart_blk);
            ctx.expected_edges.insert((
                cmp_blk.block().clone(),
                restart_blk.block().clone(),
                CanonicalEdgeKind::Normal,
            ));

            // Advance across fallthrough edge of `ifeq` into next block.
            let Some(fall_bci) = ctx.ops.next_bci(cmp_ins.bci()) else {
                return Ok(false);
            };
            let Some(&fall_blk) = ctx.block_map.get(&fall_bci) else {
                return Ok(false);
            };
            ctx.role_blocks.insert(fall_blk.block().clone());
            ctx.expected_edges.insert((
                cmp_blk.block().clone(),
                fall_blk.block().clone(),
                CanonicalEdgeKind::Normal,
            ));
            state.arm_blocks.insert(fall_blk.block().clone());
            cur = Cursor {
                block: fall_blk,
                idx: 0,
            };

            let Some((_, load_tmp1_b)) = cur.step(ctx) else {
                return Ok(false);
            };
            if load_slot(ctx.ops, load_tmp1_b) != Some(tmp1_slot) {
                return Ok(false);
            }
            let [(l_slot, l_val)] = load_tmp1_b.reads() else {
                return Ok(false);
            };
            if *l_slot != local(tmp1_slot) || resolved(ctx.ssa, *l_val) != tmp1_val {
                return Ok(false);
            }
            let Some(reloaded) = produced(load_tmp1_b, load_tmp1_b.reads(), stack) else {
                return Ok(false);
            };

            let Some((_, store_bind)) = cur.step(ctx) else {
                return Ok(false);
            };
            let Some(binding_slot) = store_slot(ctx.ops, store_bind) else {
                return Ok(false);
            };
            if binding_slot < ctx.param_slots || binding_slot == enclosing.restart_slot {
                return Ok(false);
            }
            let Some(binding_val) = produced(store_bind, &[(stack, reloaded)], local(binding_slot))
            else {
                return Ok(false);
            };
            let binding = PatternBindingProof {
                descriptor: comp.comp_desc.clone(),
                slot: binding_slot,
                store_bci: store_bind.bci(),
                value: binding_val,
            };
            if set_at_path(
                &mut state.root_components,
                &comp.path,
                PartialRecordComponent::Binding(binding),
            )
            .is_none()
            {
                return Ok(false);
            }
            state.active_bindings.push((binding_slot, binding_val));
        } else {
            // Reference component: always starts with `astore tmp_slot`.
            let Some((_, store_tmp)) = cur.step(ctx) else {
                return Ok(false);
            };
            let Some(tmp_slot) = store_slot(ctx.ops, store_tmp) else {
                return Ok(false);
            };
            let Some(tmp_val) = produced(store_tmp, &[(stack, comp_val)], local(tmp_slot)) else {
                return Ok(false);
            };

            let Some((_, next_ins)) = cur.peek(ctx) else {
                return Ok(false);
            };
            if matches!(
                ctx.ops.get(next_ins.bci()),
                Some(Operation::Push(ConstantValue::Int(0)))
            ) {
                // Shape 2A: Factored inner reference `typeSwitch`!
                if switch_depth >= MAX_SWITCH_DEPTH {
                    return Ok(false);
                }
                return prove_factored_reference_component(
                    cur,
                    comp,
                    tmp_slot,
                    tmp_val,
                    state,
                    enclosing,
                    enclosing_restart_preds,
                    switch_depth + 1,
                    ctx,
                    budget,
                );
            }

            // Either Shape 2B (unconditional direct binding `aload tmp; astore bind`)
            // OR Shape 2C (`aload tmp; instanceof Sub; ifeq restart; aload tmp; [checkcast Sub;] astore sub`).
            let Some((_, load_tmp)) = cur.step(ctx) else {
                return Ok(false);
            };
            if load_slot(ctx.ops, load_tmp) != Some(tmp_slot) {
                return Ok(false);
            }
            let [(t_slot, t_val)] = load_tmp.reads() else {
                return Ok(false);
            };
            if *t_slot != local(tmp_slot) || resolved(ctx.ssa, *t_val) != tmp_val {
                return Ok(false);
            }
            let Some(loaded_tmp) = produced(load_tmp, load_tmp.reads(), stack) else {
                return Ok(false);
            };

            let Some((_, after_load)) = cur.peek(ctx) else {
                return Ok(false);
            };
            if matches!(
                ctx.ops.get(after_load.bci()),
                Some(Operation::InstanceOf { .. })
            ) {
                // Shape 2C: `instanceof Sub; ifeq restart; aload tmp; [checkcast Sub;] astore sub`
                let Some((_, inst_ins)) = cur.step(ctx) else {
                    return Ok(false);
                };
                let Some(Operation::InstanceOf { ty: sub_cls }) = ctx.ops.get(inst_ins.bci())
                else {
                    return Ok(false);
                };
                let sub_cls = sub_cls.clone();
                let Some(is_inst) = produced(inst_ins, &[(stack, loaded_tmp)], stack) else {
                    return Ok(false);
                };

                let Some((cmp_blk, cmp_ins)) = cur.step(ctx) else {
                    return Ok(false);
                };
                state.arm_blocks.insert(cmp_blk.block().clone());
                let Some(Operation::Comparison {
                    op: CompareOp::JumpIfZero,
                    target: restart_target,
                }) = ctx.ops.get(cmp_ins.bci())
                else {
                    return Ok(false);
                };
                if cmp_ins.reads() != [(stack, is_inst)] {
                    return Ok(false);
                }
                let Some(restart_blk) =
                    record_restart_target(*restart_target, enclosing, enclosing_restart_preds, ctx)
                else {
                    return Ok(false);
                };
                if let Some(existing) = state.arm_restart_blk
                    && existing.block() != restart_blk.block()
                {
                    return Ok(false);
                }
                state.arm_restart_blk = Some(restart_blk);
                ctx.expected_edges.insert((
                    cmp_blk.block().clone(),
                    restart_blk.block().clone(),
                    CanonicalEdgeKind::Normal,
                ));

                let Some(fall_bci) = ctx.ops.next_bci(cmp_ins.bci()) else {
                    return Ok(false);
                };
                let Some(&fall_blk) = ctx.block_map.get(&fall_bci) else {
                    return Ok(false);
                };
                ctx.role_blocks.insert(fall_blk.block().clone());
                ctx.expected_edges.insert((
                    cmp_blk.block().clone(),
                    fall_blk.block().clone(),
                    CanonicalEdgeKind::Normal,
                ));
                state.arm_blocks.insert(fall_blk.block().clone());
                cur = Cursor {
                    block: fall_blk,
                    idx: 0,
                };

                let Some((_, reload_tmp)) = cur.step(ctx) else {
                    return Ok(false);
                };
                if load_slot(ctx.ops, reload_tmp) != Some(tmp_slot) {
                    return Ok(false);
                }
                let [(rt_slot, rt_val)] = reload_tmp.reads() else {
                    return Ok(false);
                };
                if *rt_slot != local(tmp_slot) || resolved(ctx.ssa, *rt_val) != tmp_val {
                    return Ok(false);
                }
                let Some(reloaded) = produced(reload_tmp, reload_tmp.reads(), stack) else {
                    return Ok(false);
                };

                let expected_sub_desc = internal_class_to_descriptor(&sub_cls.0);
                let narrowed_val = match cur.peek(ctx) {
                    Some((_, ins))
                        if matches!(ctx.ops.get(ins.bci()), Some(Operation::CheckCast { .. })) =>
                    {
                        let Some((_, cast_ins)) = cur.step(ctx) else {
                            return Ok(false);
                        };
                        let Some(Operation::CheckCast { ty }) = ctx.ops.get(cast_ins.bci()) else {
                            return Ok(false);
                        };
                        if *ty != sub_cls {
                            return Ok(false);
                        }
                        let Some(v) = produced(cast_ins, &[(stack, reloaded)], stack) else {
                            return Ok(false);
                        };
                        v
                    }
                    _ => {
                        if comp.comp_desc != expected_sub_desc {
                            return Ok(false);
                        }
                        reloaded
                    }
                };

                let Some((_, store_sub)) = cur.step(ctx) else {
                    return Ok(false);
                };
                let Some(sub_slot) = store_slot(ctx.ops, store_sub) else {
                    return Ok(false);
                };
                if sub_slot < ctx.param_slots || sub_slot == enclosing.restart_slot {
                    return Ok(false);
                }
                let Some(sub_val) = produced(store_sub, &[(stack, narrowed_val)], local(sub_slot))
                else {
                    return Ok(false);
                };

                if !bind_or_enqueue_reference_component(
                    &comp,
                    sub_cls,
                    inst_ins.bci(),
                    sub_slot,
                    store_sub.bci(),
                    sub_val,
                    &mut state,
                    ctx,
                ) {
                    return Ok(false);
                }
            } else {
                // Shape 2B: Unconditional direct reference binding `astore binding_slot`.
                let Some((_, store_bind)) = cur.step(ctx) else {
                    return Ok(false);
                };
                let Some(binding_slot) = store_slot(ctx.ops, store_bind) else {
                    return Ok(false);
                };
                if binding_slot < ctx.param_slots || binding_slot == enclosing.restart_slot {
                    return Ok(false);
                }
                let Some(binding_val) =
                    produced(store_bind, &[(stack, loaded_tmp)], local(binding_slot))
                else {
                    return Ok(false);
                };
                let binding = PatternBindingProof {
                    descriptor: comp.comp_desc.clone(),
                    slot: binding_slot,
                    store_bci: store_bind.bci(),
                    value: binding_val,
                };
                if set_at_path(
                    &mut state.root_components,
                    &comp.path,
                    PartialRecordComponent::Binding(binding),
                )
                .is_none()
                {
                    return Ok(false);
                }
                state.active_bindings.push((binding_slot, binding_val));
            }
        }
    }

    // `pending` is empty: finalize pattern tree and verify optional `goto`/guard/result expression!
    let Some(components) = finalize_components(state.root_components) else {
        return Ok(false);
    };
    let pattern = ArmPatternProof::Record {
        class_name: state.root_class,
        checkcast_bci: state.root_checkcast_bci,
        components,
    };
    Ok(finish_arm_tail(
        cur,
        pattern,
        &state.active_bindings,
        state.arm_blocks,
        state.arm_restart_blk,
        enclosing,
        enclosing_restart_preds,
        ctx,
    ))
}

#[allow(clippy::too_many_arguments)]
fn bind_or_enqueue_reference_component(
    comp: &PendingComponent,
    sub_cls: JvmBytes,
    match_bci: u32,
    sub_slot: u16,
    store_bci: u32,
    sub_val: ValueId,
    state: &mut DeconstructState<'_>,
    ctx: &ProofCtx<'_>,
) -> bool {
    if let Some(&sub_target) = ctx.record_map.get(sub_cls.0.as_slice())
        && !sub_target.components.is_empty()
        && is_deconstructed_record_value(ctx, sub_val, sub_slot, &sub_cls)
    {
        if comp.record_depth >= MAX_RECORD_DEPTH
            || state.pending.len() + sub_target.components.len() > MAX_PENDING_COMPONENTS
        {
            return false;
        }
        if set_at_path(
            &mut state.root_components,
            &comp.path,
            PartialRecordComponent::Record {
                class_name: sub_cls.clone(),
                match_bci,
                components: vec![PartialRecordComponent::Pending; sub_target.components.len()],
            },
        )
        .is_none()
        {
            return false;
        }
        for (idx, sub_comp) in sub_target.components.iter().enumerate() {
            let mut next_path = comp.path.clone();
            next_path.push(idx);
            state.pending.push_back(PendingComponent {
                rec_slot: sub_slot,
                rec_val: sub_val,
                rec_class: sub_cls.clone(),
                comp_name: sub_comp.name.clone(),
                comp_desc: sub_comp.descriptor.clone(),
                path: next_path,
                record_depth: comp.record_depth + 1,
            });
        }
        true
    } else {
        let binding = PatternBindingProof {
            descriptor: internal_class_to_descriptor(&sub_cls.0),
            slot: sub_slot,
            store_bci,
            value: sub_val,
        };
        if set_at_path(
            &mut state.root_components,
            &comp.path,
            PartialRecordComponent::Binding(binding),
        )
        .is_none()
        {
            return false;
        }
        state.active_bindings.push((sub_slot, sub_val));
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn prove_factored_primitive_component<'a>(
    mut cur: Cursor<'a>,
    comp: PendingComponent,
    comp_val: ValueId,
    prim: PrimitiveSpec,
    state: DeconstructState<'a>,
    enclosing: SwitchLoop<'a>,
    enclosing_restart_preds: &mut BTreeMap<CanonicalBlockId, (&'a SsaBlock, ValueId)>,
    switch_depth: usize,
    ctx: &mut ProofCtx<'a>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let stack = Slot::Stack(0);
    let local = Slot::Local;

    // `invokestatic Box.valueOf:(<prim>)L<Box>;`
    let Some((_, box_ins)) = cur.step(ctx) else {
        return Ok(false);
    };
    let Some(Operation::Invoke(box_call)) = ctx.ops.get(box_ins.bci()) else {
        return Ok(false);
    };
    if box_call.kind() != InvokeKind::Static
        || box_call.is_interface_reference()
        || box_call.raw_owner().0 != prim.box_class
        || box_call.raw_name().0 != b"valueOf"
        || box_call.raw_descriptor().0 != prim.value_of_desc
    {
        return Ok(false);
    }
    let Some(boxed_val) = produced(box_ins, &[(stack, comp_val)], stack) else {
        return Ok(false);
    };

    // `astore inner_sel; iconst_0; istore inner_restart`
    let Some((_, save_inner)) = cur.step(ctx) else {
        return Ok(false);
    };
    let Some(inner_sel_slot) = store_slot(ctx.ops, save_inner) else {
        return Ok(false);
    };
    let Some(inner_saved) = produced(save_inner, &[(stack, boxed_val)], local(inner_sel_slot))
    else {
        return Ok(false);
    };

    let Some((_, zero_ins)) = cur.step(ctx) else {
        return Ok(false);
    };
    if !matches!(
        ctx.ops.get(zero_ins.bci()),
        Some(Operation::Push(ConstantValue::Int(0)))
    ) {
        return Ok(false);
    }
    let Some(zero_val) = produced(zero_ins, &[], stack) else {
        return Ok(false);
    };

    let Some((init_blk, init_ins)) = cur.step(ctx) else {
        return Ok(false);
    };
    let Some(inner_restart_slot) = store_slot(ctx.ops, init_ins) else {
        return Ok(false);
    };
    if inner_sel_slot < ctx.param_slots
        || inner_restart_slot < ctx.param_slots
        || inner_sel_slot == inner_restart_slot
    {
        return Ok(false);
    }
    let Some(inner_init_restart) =
        produced(init_ins, &[(stack, zero_val)], local(inner_restart_slot))
    else {
        return Ok(false);
    };

    let Some(inner_dispatch) = read_switch_dispatch(
        &mut cur,
        init_blk,
        inner_sel_slot,
        inner_restart_slot,
        ctx,
        budget,
    )?
    else {
        return Ok(false);
    };
    if !inner_dispatch.bsm_args.iter().all(|arg| match arg {
        TypeSwitchArg::PrimitiveClass(ty) => *ty == prim.ty,
        // JDK 25+ (JDK-8340133) passes the exact boxed wrapper class (`java/lang/Integer`, etc.)
        // instead of `ConstantBootstraps.primitiveClass` to `SwitchBootstraps.typeSwitch` for a
        // factored primitive component switch. Sound because `inner_sel_slot` is proven to hold
        // the non-null return of `prim.box_class.valueOf(...)`.
        TypeSwitchArg::Class(cls) => cls.0.as_slice() == prim.box_class,
    }) {
        return Ok(false);
    }
    let Some((arm_targets, default_is_outer_restart)) = parse_inner_switch_cases(
        &inner_dispatch.cases,
        inner_dispatch.default_target,
        inner_dispatch.bsm_args.len(),
        true,
    ) else {
        return Ok(false);
    };

    if default_is_outer_restart {
        let Some(outer_restart_blk) = record_restart_target(
            inner_dispatch.default_target,
            enclosing,
            enclosing_restart_preds,
            ctx,
        ) else {
            return Ok(false);
        };
        ctx.expected_edges.insert((
            inner_dispatch.head_blk.block().clone(),
            outer_restart_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));
    }

    let mut inner_restart_preds: BTreeMap<CanonicalBlockId, (&SsaBlock, ValueId)> = BTreeMap::new();
    for (k, &arm_target) in arm_targets.iter().enumerate() {
        poll(budget, Some(arm_target))?;
        let Some(&arm_blk) = ctx.block_map.get(&arm_target) else {
            return Ok(false);
        };
        ctx.role_blocks.insert(arm_blk.block().clone());
        ctx.expected_edges.insert((
            inner_dispatch.head_blk.block().clone(),
            arm_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));

        let mut arm_cur = Cursor {
            block: arm_blk,
            idx: 0,
        };
        // `aload inner_sel; checkcast Box; invokevirtual Box.<prim>Value; <prim>store binding`
        let Some((_, load_sel)) = arm_cur.step(ctx) else {
            return Ok(false);
        };
        if load_slot(ctx.ops, load_sel) != Some(inner_sel_slot) {
            return Ok(false);
        }
        let [(ls_slot, ls_val)] = load_sel.reads() else {
            return Ok(false);
        };
        if *ls_slot != local(inner_sel_slot) || resolved(ctx.ssa, *ls_val) != inner_saved {
            return Ok(false);
        }
        let Some(sel_ref) = produced(load_sel, load_sel.reads(), stack) else {
            return Ok(false);
        };

        let Some((_, cast_ins)) = arm_cur.step(ctx) else {
            return Ok(false);
        };
        let Some(Operation::CheckCast { ty }) = ctx.ops.get(cast_ins.bci()) else {
            return Ok(false);
        };
        if ty.0 != prim.box_class {
            return Ok(false);
        }
        let Some(cast_val) = produced(cast_ins, &[(stack, sel_ref)], stack) else {
            return Ok(false);
        };

        let Some((_, unbox_ins)) = arm_cur.step(ctx) else {
            return Ok(false);
        };
        let Some(Operation::Invoke(unbox_call)) = ctx.ops.get(unbox_ins.bci()) else {
            return Ok(false);
        };
        if unbox_call.kind() != InvokeKind::Virtual
            || unbox_call.is_interface_reference()
            || unbox_call.raw_owner().0 != prim.box_class
            || unbox_call.raw_name().0 != prim.unbox_method
            || unbox_call.raw_descriptor().0 != prim.unbox_desc
        {
            return Ok(false);
        }
        let Some(unboxed_val) = produced(unbox_ins, &[(stack, cast_val)], stack) else {
            return Ok(false);
        };

        let Some((_, store_bind)) = arm_cur.step(ctx) else {
            return Ok(false);
        };
        let Some(binding_slot) = store_slot(ctx.ops, store_bind) else {
            return Ok(false);
        };
        if binding_slot < ctx.param_slots
            || binding_slot == inner_sel_slot
            || binding_slot == inner_restart_slot
        {
            return Ok(false);
        }
        let Some(binding_val) = produced(store_bind, &[(stack, unboxed_val)], local(binding_slot))
        else {
            return Ok(false);
        };

        let mut branch_state = state.clone();
        branch_state.arm_restart_blk = None;
        branch_state.arm_blocks.insert(arm_blk.block().clone());
        let binding = PatternBindingProof {
            descriptor: comp.comp_desc.clone(),
            slot: binding_slot,
            store_bci: store_bind.bci(),
            value: binding_val,
        };
        if set_at_path(
            &mut branch_state.root_components,
            &comp.path,
            PartialRecordComponent::Binding(binding),
        )
        .is_none()
        {
            return Ok(false);
        }
        branch_state
            .active_bindings
            .push((binding_slot, binding_val));

        let is_folded_default = !default_is_outer_restart && k + 1 == arm_targets.len();
        let restarts_before = inner_restart_preds.len();
        let Some(next_key) = i64::try_from(k + 1).ok() else {
            return Ok(false);
        };
        let inner_loop = SwitchLoop {
            head_blk: inner_dispatch.head_blk,
            restart_slot: inner_restart_slot,
            next_key,
        };
        if !drain_deconstruction(
            arm_cur,
            branch_state,
            inner_loop,
            &mut inner_restart_preds,
            switch_depth,
            ctx,
            budget,
        )? {
            return Ok(false);
        }
        if is_folded_default && inner_restart_preds.len() != restarts_before {
            return Ok(false);
        }
    }

    if !verify_switch_dispatch_ssa(
        &inner_dispatch,
        init_blk,
        inner_sel_slot,
        inner_saved,
        inner_restart_slot,
        inner_init_restart,
        &inner_restart_preds,
        ctx.ssa,
        ctx.frames,
    ) {
        return Ok(false);
    }
    if !inner_restart_preds.is_empty() {
        ctx.any_cycle = true;
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn prove_factored_reference_component<'a>(
    mut cur: Cursor<'a>,
    comp: PendingComponent,
    inner_sel_slot: u16,
    inner_saved: ValueId,
    state: DeconstructState<'a>,
    enclosing: SwitchLoop<'a>,
    enclosing_restart_preds: &mut BTreeMap<CanonicalBlockId, (&'a SsaBlock, ValueId)>,
    switch_depth: usize,
    ctx: &mut ProofCtx<'a>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let stack = Slot::Stack(0);
    let local = Slot::Local;

    // `iconst_0; istore inner_restart`
    let Some((_, zero_ins)) = cur.step(ctx) else {
        return Ok(false);
    };
    if !matches!(
        ctx.ops.get(zero_ins.bci()),
        Some(Operation::Push(ConstantValue::Int(0)))
    ) {
        return Ok(false);
    }
    let Some(zero_val) = produced(zero_ins, &[], stack) else {
        return Ok(false);
    };

    let Some((init_blk, init_ins)) = cur.step(ctx) else {
        return Ok(false);
    };
    let Some(inner_restart_slot) = store_slot(ctx.ops, init_ins) else {
        return Ok(false);
    };
    if inner_sel_slot < ctx.param_slots
        || inner_restart_slot < ctx.param_slots
        || inner_sel_slot == inner_restart_slot
    {
        return Ok(false);
    }
    let Some(inner_init_restart) =
        produced(init_ins, &[(stack, zero_val)], local(inner_restart_slot))
    else {
        return Ok(false);
    };

    let Some(inner_dispatch) = read_switch_dispatch(
        &mut cur,
        init_blk,
        inner_sel_slot,
        inner_restart_slot,
        ctx,
        budget,
    )?
    else {
        return Ok(false);
    };
    let mut sub_labels: Vec<JvmBytes> = Vec::with_capacity(inner_dispatch.bsm_args.len());
    for arg in &inner_dispatch.bsm_args {
        match arg {
            TypeSwitchArg::Class(cls) => sub_labels.push(cls.clone()),
            TypeSwitchArg::PrimitiveClass(_) => return Ok(false),
        }
    }
    let Some((arm_targets, default_is_outer_restart)) = parse_inner_switch_cases(
        &inner_dispatch.cases,
        inner_dispatch.default_target,
        sub_labels.len(),
        false,
    ) else {
        return Ok(false);
    };

    if default_is_outer_restart {
        let Some(outer_restart_blk) = record_restart_target(
            inner_dispatch.default_target,
            enclosing,
            enclosing_restart_preds,
            ctx,
        ) else {
            return Ok(false);
        };
        ctx.expected_edges.insert((
            inner_dispatch.head_blk.block().clone(),
            outer_restart_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));
    }

    let mut inner_restart_preds: BTreeMap<CanonicalBlockId, (&SsaBlock, ValueId)> = BTreeMap::new();
    for (k, (&arm_target, sub_cls)) in arm_targets.iter().zip(sub_labels.iter()).enumerate() {
        poll(budget, Some(arm_target))?;
        let Some(&arm_blk) = ctx.block_map.get(&arm_target) else {
            return Ok(false);
        };
        ctx.role_blocks.insert(arm_blk.block().clone());
        ctx.expected_edges.insert((
            inner_dispatch.head_blk.block().clone(),
            arm_blk.block().clone(),
            CanonicalEdgeKind::Normal,
        ));

        let mut arm_cur = Cursor {
            block: arm_blk,
            idx: 0,
        };
        // `aload inner_sel; [checkcast sub_cls;] astore sub_slot`
        let Some((_, load_sel)) = arm_cur.step(ctx) else {
            return Ok(false);
        };
        if load_slot(ctx.ops, load_sel) != Some(inner_sel_slot) {
            return Ok(false);
        }
        let [(ls_slot, ls_val)] = load_sel.reads() else {
            return Ok(false);
        };
        if *ls_slot != local(inner_sel_slot) || resolved(ctx.ssa, *ls_val) != inner_saved {
            return Ok(false);
        }
        let Some(sel_ref) = produced(load_sel, load_sel.reads(), stack) else {
            return Ok(false);
        };

        let is_folded_default = !default_is_outer_restart && k + 1 == arm_targets.len();
        let expected_sub_desc = internal_class_to_descriptor(&sub_cls.0);
        if is_folded_default && expected_sub_desc != comp.comp_desc && sub_cls.0 != OBJECT_CLASS {
            return Ok(false);
        }
        let (match_bci, cast_val) = match arm_cur.peek(ctx) {
            Some((_, ins))
                if matches!(ctx.ops.get(ins.bci()), Some(Operation::CheckCast { .. })) =>
            {
                let Some((_, cast_ins)) = arm_cur.step(ctx) else {
                    return Ok(false);
                };
                let Some(Operation::CheckCast { ty }) = ctx.ops.get(cast_ins.bci()) else {
                    return Ok(false);
                };
                if ty != sub_cls {
                    return Ok(false);
                }
                let Some(val) = produced(cast_ins, &[(stack, sel_ref)], stack) else {
                    return Ok(false);
                };
                (cast_ins.bci(), val)
            }
            _ => {
                if comp.comp_desc != expected_sub_desc && sub_cls.0 != OBJECT_CLASS {
                    return Ok(false);
                }
                (load_sel.bci(), sel_ref)
            }
        };

        let Some((_, store_sub)) = arm_cur.step(ctx) else {
            return Ok(false);
        };
        let Some(sub_slot) = store_slot(ctx.ops, store_sub) else {
            return Ok(false);
        };
        if sub_slot < ctx.param_slots
            || sub_slot == inner_sel_slot
            || sub_slot == inner_restart_slot
        {
            return Ok(false);
        }
        let Some(sub_val) = produced(store_sub, &[(stack, cast_val)], local(sub_slot)) else {
            return Ok(false);
        };

        let mut branch_state = state.clone();
        branch_state.arm_restart_blk = None;
        branch_state.arm_blocks.insert(arm_blk.block().clone());
        if is_folded_default {
            let binding = PatternBindingProof {
                descriptor: internal_class_to_descriptor(&sub_cls.0),
                slot: sub_slot,
                store_bci: store_sub.bci(),
                value: sub_val,
            };
            if set_at_path(
                &mut branch_state.root_components,
                &comp.path,
                PartialRecordComponent::Binding(binding),
            )
            .is_none()
            {
                return Ok(false);
            }
            branch_state.active_bindings.push((sub_slot, sub_val));
        } else if !bind_or_enqueue_reference_component(
            &comp,
            sub_cls.clone(),
            match_bci,
            sub_slot,
            store_sub.bci(),
            sub_val,
            &mut branch_state,
            ctx,
        ) {
            return Ok(false);
        }

        let restarts_before = inner_restart_preds.len();
        let Some(next_key) = i64::try_from(k + 1).ok() else {
            return Ok(false);
        };
        let inner_loop = SwitchLoop {
            head_blk: inner_dispatch.head_blk,
            restart_slot: inner_restart_slot,
            next_key,
        };
        if !drain_deconstruction(
            arm_cur,
            branch_state,
            inner_loop,
            &mut inner_restart_preds,
            switch_depth,
            ctx,
            budget,
        )? {
            return Ok(false);
        }
        if is_folded_default && inner_restart_preds.len() != restarts_before {
            return Ok(false);
        }
    }

    if !verify_switch_dispatch_ssa(
        &inner_dispatch,
        init_blk,
        inner_sel_slot,
        inner_saved,
        inner_restart_slot,
        inner_init_restart,
        &inner_restart_preds,
        ctx.ssa,
        ctx.frames,
    ) {
        return Ok(false);
    }
    if !inner_restart_preds.is_empty() {
        ctx.any_cycle = true;
    }
    Ok(true)
}

/// Closes an arm once all pattern bindings are in place:
/// - Case 1: explicit `goto matched_blk` jumping over a restart block -> pure result expression
/// - Case 2: `when` guard DAG ending in `enclosing` restart block and `matched_blk` -> pure result
/// - Case 3: direct pure result expression in the current block.
#[allow(clippy::too_many_arguments)]
fn finish_arm_tail<'a>(
    mut cur: Cursor<'a>,
    pattern: ArmPatternProof,
    active_bindings: &[(u16, ValueId)],
    mut arm_blocks: BTreeSet<CanonicalBlockId>,
    existing_restart_blk: Option<&'a SsaBlock>,
    enclosing: SwitchLoop<'a>,
    enclosing_restart_preds: &mut BTreeMap<CanonicalBlockId, (&'a SsaBlock, ValueId)>,
    ctx: &mut ProofCtx<'a>,
) -> bool {
    if cur.advance_if_at_end(ctx).is_none() {
        return false;
    }
    arm_blocks.insert(cur.block.block().clone());

    let Some(first_ins) = cur.block.instructions().get(cur.idx) else {
        return false;
    };
    let last_ins = cur.block.instructions().last().expect("non-empty slice");

    // Case 1: `goto matched_blk` (after unguarded component `ifeq`s jumped over restart block).
    // Canonical CFG may either split `matched_blk` as a separate block or fuse straight across
    // the unconditional `goto` when `matched_blk` has this single predecessor.
    if matches!(ctx.ops.get(first_ins.bci()), Some(Operation::Transfer)) {
        let Some((from_blk, goto_ins)) = cur.step(ctx) else {
            return false;
        };
        let Some(matched_bci) = jump(ctx.code, ctx.ops, goto_ins) else {
            return false;
        };
        let (matched_blk, expr_start_idx) =
            if let Some(next_in_block) = from_blk.instructions().get(cur.idx) {
                if next_in_block.bci() != matched_bci {
                    return false;
                }
                (from_blk, cur.idx)
            } else {
                let Some(&blk) = ctx.block_map.get(&matched_bci) else {
                    return false;
                };
                ctx.role_blocks.insert(blk.block().clone());
                ctx.expected_edges.insert((
                    from_blk.block().clone(),
                    blk.block().clone(),
                    CanonicalEdgeKind::Normal,
                ));
                (blk, 0)
            };
        let Some((result_arm, join_target)) =
            verify_expr_arm_multi(matched_blk, expr_start_idx, active_bindings, ctx)
        else {
            return false;
        };
        if ctx.record_join(join_target).is_none() {
            return false;
        }
        arm_blocks.insert(matched_blk.block().clone());
        if !bindings_do_not_escape(ctx.ssa, active_bindings, &arm_blocks) {
            return false;
        }
        ctx.result_blocks.push((matched_blk, result_arm.value_id));
        ctx.arms.push(PatternSwitchArm {
            pattern,
            guard: None,
            result: result_arm,
        });
        return true;
    }

    // Case 2: `when` guard DAG (block ends in `Operation::Comparison`).
    if matches!(
        ctx.ops.get(last_ins.bci()),
        Some(Operation::Comparison { .. })
    ) {
        let Some((guard_expr, matched_blk, restart_blk, guard_blocks, guard_edges)) =
            prove_guard_dag_multi(
                cur.block,
                cur.idx,
                enclosing,
                existing_restart_blk,
                active_bindings,
                enclosing_restart_preds,
                ctx,
            )
        else {
            return false;
        };
        ctx.role_blocks.insert(matched_blk.block().clone());
        for blk in &guard_blocks {
            ctx.role_blocks.insert(blk.block().clone());
            arm_blocks.insert(blk.block().clone());
        }
        for (from, to) in guard_edges {
            ctx.expected_edges.insert((
                from.block().clone(),
                to.block().clone(),
                CanonicalEdgeKind::Normal,
            ));
        }
        let _ = restart_blk;
        let Some((result_arm, join_target)) =
            verify_expr_arm_multi(matched_blk, 0, active_bindings, ctx)
        else {
            return false;
        };
        if ctx.record_join(join_target).is_none() {
            return false;
        }
        arm_blocks.insert(matched_blk.block().clone());
        if !bindings_do_not_escape(ctx.ssa, active_bindings, &arm_blocks) {
            return false;
        }
        ctx.result_blocks.push((matched_blk, result_arm.value_id));
        ctx.arms.push(PatternSwitchArm {
            pattern,
            guard: Some(guard_expr),
            result: result_arm,
        });
        return true;
    }

    // Case 3: Direct pure result expression in `cur.block` starting at `cur.idx`.
    let Some((result_arm, join_target)) =
        verify_expr_arm_multi(cur.block, cur.idx, active_bindings, ctx)
    else {
        return false;
    };
    if ctx.record_join(join_target).is_none() {
        return false;
    }
    if !bindings_do_not_escape(ctx.ssa, active_bindings, &arm_blocks) {
        return false;
    }
    ctx.result_blocks.push((cur.block, result_arm.value_id));
    ctx.arms.push(PatternSwitchArm {
        pattern,
        guard: None,
        result: result_arm,
    });
    true
}

/// Checks structurally whether `rec_val` (stored in `rec_slot`) is deconstructed as a record
/// pattern by inspecting whether any load of `rec_val` feeds a `MatchException`-protected virtual
/// call on `rec_class`.
fn is_deconstructed_record_value(
    ctx: &ProofCtx<'_>,
    rec_val: ValueId,
    rec_slot: u16,
    rec_class: &JvmBytes,
) -> bool {
    let mut visited = BTreeSet::new();
    let mut worklist = vec![rec_val];
    while let Some(val) = worklist.pop() {
        if !visited.insert(val) {
            continue;
        }
        for use_ in ctx.ssa.value(val).uses() {
            match use_.bci() {
                Some(load_bci) => {
                    if !matches!(ctx.ops.get(load_bci), Some(Operation::Load { slot }) if *slot == rec_slot)
                    {
                        continue;
                    }
                    let Some(load_blk) = ctx.ssa.block(use_.block()) else {
                        continue;
                    };
                    let Some(load_ins) = load_blk
                        .instructions()
                        .iter()
                        .find(|ins| ins.bci() == load_bci)
                    else {
                        continue;
                    };
                    let [(Slot::Stack(0), loaded_val)] = load_ins.writes() else {
                        continue;
                    };
                    for call_use in ctx.ssa.value(*loaded_val).uses() {
                        let Some(call_bci) = call_use.bci() else {
                            continue;
                        };
                        if ctx.protected_rows.contains_key(&call_bci)
                            && matches!(
                                ctx.ops.get(call_bci),
                                Some(Operation::Invoke(call))
                                    if call.kind() == InvokeKind::Virtual
                                        && !call.is_interface_reference()
                                        && call.raw_owner() == rec_class
                            )
                        {
                            return true;
                        }
                    }
                }
                None => {
                    // Follow phis of `Local(rec_slot)` across inner switch headers.
                    for phi in ctx.ssa.phis() {
                        if phi.block() == use_.block() && phi.slot() == Slot::Local(rec_slot) {
                            worklist.push(resolved(ctx.ssa, phi.value()));
                        }
                    }
                }
            }
        }
    }
    false
}

/// Verifies that no instruction outside `arm_blocks` reads any binding introduced by this arm.
fn bindings_do_not_escape(
    ssa: &SsaTable,
    active_bindings: &[(u16, ValueId)],
    arm_blocks: &BTreeSet<CanonicalBlockId>,
) -> bool {
    for &(_, val) in active_bindings {
        for use_ in ssa.value(val).uses() {
            if use_.bci().is_some() && !arm_blocks.contains(use_.block()) {
                return false;
            }
        }
    }
    true
}

/// Proves that `insns` is a pure straight-line expression DAG feeding `roots`, reading ONLY
/// active pattern bindings (matching their exact `(slot, value)`) or method parameters, with
/// zero dropped values and zero protected instructions.
fn verify_pure_expr_dag_multi(
    insns: &[SsaInstruction],
    roots: &[ValueId],
    active_bindings: &[(u16, ValueId)],
    ctx: &ProofCtx<'_>,
) -> Option<()> {
    let mut producers: BTreeMap<ValueId, usize> = BTreeMap::new();
    let mut written_values: BTreeSet<ValueId> = BTreeSet::new();
    for (idx, ins) in insns.iter().enumerate() {
        if ctx.protected_rows.contains_key(&ins.bci()) {
            return None;
        }
        let op = ctx.ops.get(ins.bci())?;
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
                let [(Slot::Local(read_slot), read_val)] = ins.reads() else {
                    return None;
                };
                if *read_slot != *slot {
                    return None;
                }
                let actual = resolved(ctx.ssa, *read_val);
                if let Some(&(_, expected_val)) =
                    active_bindings.iter().find(|&&(b_slot, _)| b_slot == *slot)
                {
                    if actual != expected_val {
                        return None;
                    }
                } else if *slot < ctx.param_slots {
                    if !matches!(
                        ctx.ssa.value(actual).def(),
                        Definition::Entry { slot: Slot::Local(s), .. } if *s == *slot
                    ) {
                        return None;
                    }
                } else {
                    return None;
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
        for use_ in ctx.ssa.value(val).uses() {
            let use_bci = use_.bci()?;
            if !block_bcis.contains(&use_bci) {
                return None;
            }
        }
    }
    Some(())
}

fn verify_expr_arm_multi<'a>(
    block: &'a SsaBlock,
    start_idx: usize,
    active_bindings: &[(u16, ValueId)],
    ctx: &mut ProofCtx<'a>,
) -> Option<(ExprArm, u32)> {
    let slice = block.instructions().get(start_idx..)?;
    let last = slice.last()?;
    let (expr_insns, exit_bci, target_bci) =
        if matches!(ctx.ops.get(last.bci()), Some(Operation::Transfer)) {
            let target = jump(ctx.code, ctx.ops, last)?;
            (&slice[..slice.len() - 1], Some(last.bci()), target)
        } else {
            let target = ctx.ops.next_bci(last.bci())?;
            (slice, None, target)
        };
    let result_ins = expr_insns.last()?;
    let [(Slot::Stack(0), value_id)] = result_ins.writes() else {
        return None;
    };
    verify_pure_expr_dag_multi(expr_insns, &[*value_id], active_bindings, ctx)?;
    if ctx
        .ssa
        .value(*value_id)
        .uses()
        .iter()
        .any(|u| u.bci().is_some())
    {
        return None;
    }
    for ins in slice {
        ctx.verified_bcis.insert(ins.bci());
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

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prove_guard_dag_multi<'a>(
    start_block: &'a SsaBlock,
    start_idx: usize,
    enclosing: SwitchLoop<'a>,
    existing_restart_blk: Option<&'a SsaBlock>,
    active_bindings: &[(u16, ValueId)],
    enclosing_restart_preds: &mut BTreeMap<CanonicalBlockId, (&'a SsaBlock, ValueId)>,
    ctx: &mut ProofCtx<'a>,
) -> Option<(
    GuardExprProof,
    &'a SsaBlock,
    &'a SsaBlock,
    Vec<&'a SsaBlock>,
    Vec<(&'a SsaBlock, &'a SsaBlock)>,
)> {
    let mut visited: Vec<&'a SsaBlock> = Vec::new();
    let mut queue: Vec<&'a SsaBlock> = vec![start_block];
    let mut restart_block: Option<&'a SsaBlock> = None;
    let mut matched_block: Option<&'a SsaBlock> = None;

    while let Some(blk) = queue.pop() {
        if visited.iter().any(|b| b.block() == blk.block()) {
            continue;
        }
        let last = blk.instructions().last()?;
        let Operation::Comparison { target, .. } = ctx.ops.get(last.bci())? else {
            return None;
        };
        if visited.len() >= MAX_GUARD_BLOCKS {
            return None;
        }
        visited.push(blk);
        let fall = ctx.ops.next_bci(last.bci())?;
        for succ_bci in [*target, fall] {
            let succ = *ctx.block_map.get(&succ_bci)?;
            if recognize_restart_block(
                succ,
                enclosing.next_key,
                enclosing.restart_slot,
                enclosing.head_blk.block().bci(),
                ctx.code,
                ctx.ops,
            )
            .is_some()
            {
                match restart_block {
                    Some(existing) if existing.block() == succ.block() => {}
                    None => restart_block = Some(succ),
                    Some(_) => return None,
                }
            } else if succ.instructions().last().is_some_and(|ins| {
                matches!(ctx.ops.get(ins.bci()), Some(Operation::Comparison { .. }))
            }) {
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

    let restart_blk = restart_block?;
    if let Some(existing) = existing_restart_blk
        && existing.block() != restart_blk.block()
    {
        return None;
    }
    record_restart_target(
        restart_blk.block().bci(),
        enclosing,
        enclosing_restart_preds,
        ctx,
    )?;
    let matched_blk = matched_block?;
    if restart_blk.block() == matched_blk.block() {
        return None;
    }

    let mut edges: Vec<(&'a SsaBlock, &'a SsaBlock)> = Vec::new();
    let mut active_chain: Vec<&'a SsaBlock> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn build_guard<'a>(
        blk: &'a SsaBlock,
        start_idx: usize,
        matched_blk: &'a SsaBlock,
        restart_blk: &'a SsaBlock,
        active_bindings: &[(u16, ValueId)],
        ctx: &mut ProofCtx<'a>,
        seen: &mut Vec<&'a SsaBlock>,
        edges: &mut Vec<(&'a SsaBlock, &'a SsaBlock)>,
    ) -> Option<GuardExprProof> {
        if seen.iter().any(|b| b.block() == blk.block()) || seen.len() >= MAX_GUARD_BLOCKS {
            return None;
        }
        seen.push(blk);
        let insns = blk.instructions().get(start_idx..)?;
        let last = insns.last()?;
        let Operation::Comparison { op, target } = ctx.ops.get(last.bci())? else {
            return None;
        };
        let compare_reads: Vec<ValueId> = last.reads().iter().map(|(_, v)| *v).collect();
        if compare_reads.is_empty() {
            return None;
        }
        verify_pure_expr_dag_multi(
            &insns[..insns.len() - 1],
            &compare_reads,
            active_bindings,
            ctx,
        )?;
        for ins in insns {
            ctx.verified_bcis.insert(ins.bci());
        }
        let target_blk = *ctx.block_map.get(target)?;
        let fall_blk = *ctx.block_map.get(&ctx.ops.next_bci(last.bci())?)?;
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
        if target_blk.block() == matched_blk.block() || fall_blk.block() == matched_blk.block() {
            let taken_is_true = target_blk.block() == matched_blk.block();
            let next_blk = if taken_is_true { fall_blk } else { target_blk };
            let right = build_guard(
                next_blk,
                0,
                matched_blk,
                restart_blk,
                active_bindings,
                ctx,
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
                active_bindings,
                ctx,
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
        start_idx,
        matched_blk,
        restart_blk,
        active_bindings,
        ctx,
        &mut active_chain,
        &mut edges,
    )?;
    if active_chain.len() != visited.len() {
        return None;
    }
    Some((expr, matched_blk, restart_blk, active_chain, edges))
}

/// Extracts stack operands of an instruction in ascending `Slot::Stack(index)` order.
fn sorted_stack_reads(ins: &SsaInstruction) -> Option<Vec<(u32, ValueId)>> {
    let mut stack_reads = Vec::with_capacity(ins.reads().len());
    for &(slot, val) in ins.reads() {
        let Slot::Stack(idx) = slot else {
            return None;
        };
        stack_reads.push((idx, val));
    }
    stack_reads.sort_by_key(|&(idx, _)| idx);
    Some(stack_reads)
}

/// Verifies the exact 8-instruction javac 21 synthetic `MatchException` accessor handler:
/// ```text
/// astore t
/// new java/lang/MatchException
/// dup
/// aload t
/// invokevirtual java/lang/Throwable.toString:()Ljava/lang/String;
/// aload t
/// invokespecial java/lang/MatchException.<init>:(Ljava/lang/String;Ljava/lang/Throwable;)V
/// athrow
/// ```
/// Refuses any extra instruction, side effect, custom message literal, or mismatched cause.
fn verify_synthetic_accessor_match_exception_handler(
    handler_blk: &SsaBlock,
    ops: &Operations,
    ssa: &SsaTable,
    frames: &FrameTable,
) -> bool {
    let [
        store_t,
        alloc,
        dup,
        load_t1,
        to_string,
        load_t2,
        init,
        athrow,
    ] = handler_blk.instructions()
    else {
        return false;
    };
    let Some(entry) = frames.entry(handler_blk.block()) else {
        return false;
    };
    if entry.stack().len() != 1
        || entry.inputs().is_empty()
        || entry.inputs().iter().any(|edge| edge.exception().is_none())
    {
        return false;
    }

    let stack0 = Slot::Stack(0);
    let stack1 = Slot::Stack(1);
    let stack2 = Slot::Stack(2);
    let stack3 = Slot::Stack(3);

    let Some(t_slot) = store_slot(ops, store_t) else {
        return false;
    };
    let [(read_slot, caught)] = store_t.reads() else {
        return false;
    };
    if *read_slot != stack0 {
        return false;
    }
    let caught_resolved = resolved(ssa, *caught);
    let caught_ok = match ssa.value(caught_resolved).def() {
        Definition::Caught { .. } => true,
        Definition::Phi { block, slot } => block == handler_blk.block() && *slot == stack0,
        _ => false,
    };
    if !caught_ok {
        return false;
    }
    let Some(stored_t) = produced(store_t, store_t.reads(), Slot::Local(t_slot)) else {
        return false;
    };
    if ssa
        .value(stored_t)
        .uses()
        .iter()
        .any(|u| u.block() != handler_blk.block())
    {
        return false;
    }

    let Some(Operation::Allocate { ty }) = ops.get(alloc.bci()) else {
        return false;
    };
    if ty.0 != MATCH_EXCEPTION_CLASS {
        return false;
    }
    let Some(alloc_val) = produced(alloc, &[], stack0) else {
        return false;
    };

    if ops.get(dup.bci()) != Some(&Operation::Duplicate) {
        return false;
    }
    let [(low_slot, low), (high_slot, high)] = dup.writes() else {
        return false;
    };
    if dup.reads() != [(stack0, alloc_val)]
        || *low_slot != stack0
        || *high_slot != stack1
        || !dup.copies().contains(&(*low, alloc_val))
        || !dup.copies().contains(&(*high, alloc_val))
    {
        return false;
    }

    if load_slot(ops, load_t1) != Some(t_slot) {
        return false;
    }
    let [(l1_slot, l1_val)] = load_t1.reads() else {
        return false;
    };
    if *l1_slot != Slot::Local(t_slot) || resolved(ssa, *l1_val) != stored_t {
        return false;
    }
    let Some(t1_val) = produced(load_t1, load_t1.reads(), stack2) else {
        return false;
    };

    let Some(Operation::Invoke(to_str_call)) = ops.get(to_string.bci()) else {
        return false;
    };
    if to_str_call.kind() != InvokeKind::Virtual
        || to_str_call.is_interface_reference()
        || to_str_call.raw_owner().0 != THROWABLE_CLASS
        || to_str_call.raw_name().0 != THROWABLE_TO_STRING_NAME
        || to_str_call.raw_descriptor().0 != THROWABLE_TO_STRING_DESC
    {
        return false;
    }
    let Some(msg_val) = produced(to_string, &[(stack2, t1_val)], stack2) else {
        return false;
    };

    if load_slot(ops, load_t2) != Some(t_slot) {
        return false;
    }
    let [(l2_slot, l2_val)] = load_t2.reads() else {
        return false;
    };
    if *l2_slot != Slot::Local(t_slot) || resolved(ssa, *l2_val) != stored_t {
        return false;
    }
    let Some(t2_val) = produced(load_t2, load_t2.reads(), stack3) else {
        return false;
    };

    let Some(Operation::Invoke(init_call)) = ops.get(init.bci()) else {
        return false;
    };
    if init_call.kind() != InvokeKind::Special
        || init_call.is_interface_reference()
        || init_call.raw_owner().0 != MATCH_EXCEPTION_CLASS
        || init_call.raw_name().0 != MATCH_EXCEPTION_INIT_NAME
        || init_call.raw_descriptor().0 != MATCH_EXCEPTION_INIT_DESC
    {
        return false;
    }
    let Some(init_reads) = sorted_stack_reads(init) else {
        return false;
    };
    if init_reads != [(1, *high), (2, msg_val), (3, t2_val)] {
        return false;
    }
    let expected_thrown = match init.writes() {
        [] => *low,
        [(slot, val)] if *slot == stack0 => *val,
        _ => return false,
    };

    if ops.get(athrow.bci()) != Some(&Operation::Throw) || !athrow.writes().is_empty() {
        return false;
    }
    let [(throw_slot, thrown)] = athrow.reads() else {
        return false;
    };
    *throw_slot == stack0 && resolved(ssa, *thrown) == expected_thrown
}

/// Verifies the exact 6-instruction javac 21 synthetic exhaustive default block:
/// ```text
/// new java/lang/MatchException
/// dup
/// aconst_null
/// aconst_null
/// invokespecial java/lang/MatchException.<init>:(Ljava/lang/String;Ljava/lang/Throwable;)V
/// athrow
/// ```
fn verify_synthetic_default_match_exception_block(
    block: &SsaBlock,
    ops: &Operations,
    ssa: &SsaTable,
) -> bool {
    let [alloc, dup, null1, null2, init, athrow] = block.instructions() else {
        return false;
    };
    let stack0 = Slot::Stack(0);
    let stack1 = Slot::Stack(1);
    let stack2 = Slot::Stack(2);
    let stack3 = Slot::Stack(3);

    let Some(Operation::Allocate { ty }) = ops.get(alloc.bci()) else {
        return false;
    };
    if ty.0 != MATCH_EXCEPTION_CLASS {
        return false;
    }
    let Some(alloc_val) = produced(alloc, &[], stack0) else {
        return false;
    };

    if ops.get(dup.bci()) != Some(&Operation::Duplicate) {
        return false;
    }
    let [(low_slot, low), (high_slot, high)] = dup.writes() else {
        return false;
    };
    if dup.reads() != [(stack0, alloc_val)]
        || *low_slot != stack0
        || *high_slot != stack1
        || !dup.copies().contains(&(*low, alloc_val))
        || !dup.copies().contains(&(*high, alloc_val))
    {
        return false;
    }

    if ops.get(null1.bci()) != Some(&Operation::Push(ConstantValue::Null))
        || ops.get(null2.bci()) != Some(&Operation::Push(ConstantValue::Null))
    {
        return false;
    }
    let Some(n1) = produced(null1, &[], stack2) else {
        return false;
    };
    let Some(n2) = produced(null2, &[], stack3) else {
        return false;
    };

    let Some(Operation::Invoke(init_call)) = ops.get(init.bci()) else {
        return false;
    };
    if init_call.kind() != InvokeKind::Special
        || init_call.is_interface_reference()
        || init_call.raw_owner().0 != MATCH_EXCEPTION_CLASS
        || init_call.raw_name().0 != MATCH_EXCEPTION_INIT_NAME
        || init_call.raw_descriptor().0 != MATCH_EXCEPTION_INIT_DESC
    {
        return false;
    }
    let Some(init_reads) = sorted_stack_reads(init) else {
        return false;
    };
    if init_reads != [(1, *high), (2, n1), (3, n2)] {
        return false;
    }
    let expected_thrown = match init.writes() {
        [] => *low,
        [(slot, val)] if *slot == stack0 => *val,
        _ => return false,
    };

    if ops.get(athrow.bci()) != Some(&Operation::Throw) || !athrow.writes().is_empty() {
        return false;
    }
    let [(throw_slot, thrown)] = athrow.reads() else {
        return false;
    };
    *throw_slot == stack0 && resolved(ssa, *thrown) == expected_thrown
}

/// Returns whether a record pattern unconditionally matches EVERY non-null instance of `class_name`
/// (i.e., every component pattern is a leaf binding whose type matches the declared component type
/// or `Object`; nested record patterns reject `null` components and are never unconditional).
fn is_unconditional_record_pattern(
    class_name: &JvmBytes,
    components: &[RecordComponentProof],
    record_map: &BTreeMap<&[u8], &RecordPatternTargetInput>,
) -> bool {
    let Some(target) = record_map.get(class_name.0.as_slice()) else {
        return false;
    };
    if target.components.len() != components.len() {
        return false;
    }
    target
        .components
        .iter()
        .zip(components.iter())
        .all(|(declared, pattern)| match pattern {
            RecordComponentProof::Binding(b) => {
                b.descriptor == declared.descriptor
                    || ((declared.descriptor.0.starts_with(b"L")
                        || declared.descriptor.0.starts_with(b"["))
                        && b.descriptor.0 == b"Ljava/lang/Object;")
            }
            // A nested record deconstruction rejects `null` component values (JLS §14.11.1.1).
            RecordComponentProof::Record { .. } => false,
        })
}

/// Checks that `SealedSelectorInput` matches `selector_class` and every permitted subtype is
/// unconditionally covered by an unguarded arm.
fn sealed_selector_exhaustively_covered(
    selector_class: &JvmBytes,
    arms: &[PatternSwitchArm],
    sealed_selectors: &[SealedSelectorInput],
    record_map: &BTreeMap<&[u8], &RecordPatternTargetInput>,
) -> bool {
    let Some(sealed) = sealed_selectors
        .iter()
        .find(|s| s.selector_class == *selector_class)
    else {
        return false;
    };
    if sealed.permitted_subtypes.is_empty() {
        return false;
    }
    sealed.permitted_subtypes.iter().all(|permitted| {
        arms.iter().any(|arm| {
            if arm.guard.is_some() {
                return false;
            }
            match &arm.pattern {
                ArmPatternProof::Type { label, .. } => {
                    label == permitted || label == selector_class || label.0 == OBJECT_CLASS
                }
                ArmPatternProof::Record {
                    class_name,
                    components,
                    ..
                } => {
                    class_name == permitted
                        && is_unconditional_record_pattern(class_name, components, record_map)
                }
            }
        })
    })
}

/// Checks JLS §14.11.1.1 pattern dominance across ordered arms.
fn pattern_dominance_legal(
    arms: &[PatternSwitchArm],
    record_map: &BTreeMap<&[u8], &RecordPatternTargetInput>,
) -> bool {
    for (i, earlier) in arms.iter().enumerate() {
        if earlier.guard.is_some() {
            continue;
        }
        match &earlier.pattern {
            ArmPatternProof::Type {
                label: earlier_cls, ..
            } => {
                let earlier_bytes = earlier_cls.0.as_slice();
                if earlier_bytes == OBJECT_CLASS && i + 1 < arms.len() {
                    return false;
                }
                for later in &arms[i + 1..] {
                    let later_cls = later.pattern.top_level_class();
                    if earlier_bytes == later_cls.0.as_slice() {
                        return false;
                    }
                    if is_final_or_primitive_array(earlier_bytes) {
                        continue;
                    }
                    let (Some(earlier_dot), Some(later_dot)) = (
                        crate::names::source_class_name(earlier_cls),
                        crate::names::source_class_name(later_cls),
                    ) else {
                        return false;
                    };
                    if crate::assignability::reference_intrinsically_assignable(
                        &later_dot,
                        &earlier_dot,
                    ) {
                        return false;
                    }
                }
            }
            ArmPatternProof::Record {
                class_name: earlier_cls,
                components,
                ..
            } => {
                if !is_unconditional_record_pattern(earlier_cls, components, record_map) {
                    continue;
                }
                for later in &arms[i + 1..] {
                    if later.pattern.top_level_class() == earlier_cls {
                        return false;
                    }
                }
            }
        }
    }
    true
}
