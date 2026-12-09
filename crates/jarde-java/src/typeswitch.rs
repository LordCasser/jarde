//! The Java 21 `switch` type-pattern bootstrap one or two `Class` label sites are proved against,
//! and the whole-method lowering javac writes for them: one or two constant type arms, an
//! optional constant `case null` arm, and a default.
//!
//! One `invokedynamic` site is a `SwitchBootstraps.typeSwitch` call over exactly one or two class
//! labels when the site's own name and descriptor are `typeSwitch:(Ljava/lang/Object;I)I`, its
//! `InvokeDynamic` entry points at the bootstrap row the caller holds, that row's method handle is
//! `REF_invokeStatic` to the real `Methodref` of `SwitchBootstraps.typeSwitch` with the JVMS
//! descriptor, and the row carries only static arguments that are each a `CONSTANT_Class` — never
//! an `ldc` string or a `MethodType`. The proof answers those classes' internal names, in the
//! bootstrap's order; whether the source may spell a label (`Object`, patterns, `null`) is the
//! producer's decision.
//!
//! The body proof reads the same run's typed `Code`, decoded operations, canonical CFG, SSA and
//! frames: javac 21 lowers `switch (x) { case null -> k; case Label name -> k; default -> d; }` to
//! the `Object` parameter saved into a selector local, a restart local initialized to `0`, the
//! `typeSwitch` call and a `lookupswitch` on its result — over `0` (and `1`) for the labels, over
//! `-1` for `case null` — the `checkcast` + binding store of each matched label, one `int`
//! constant per arm closed over a single `ireturn`. Without `case null` the parameter is
//! null-checked by `Objects.requireNonNull` first and the key `-1` is never taken; with it, no
//! check is written and `-1` reaches its own constant. The cyclic single-String guard uses the
//! separate whole-body proof in [`guarded`].

mod guarded;
mod record_pattern;
#[cfg(test)]
mod record_pattern_tests;
pub(crate) use guarded::{ExprArm, GeneralProof, GuardExprProof, prove_general_type_switch_body};
pub(crate) use record_pattern::{
    ArmPatternProof, PatternBindingProof, PatternSwitchProof, RecordComponentProof,
    prove_record_pattern_switch_body,
};

use std::collections::{BTreeMap, BTreeSet};

use jarde_jvm::method_ir::{
    CanonicalBlockId, CanonicalEdgeKind, CfgCompleteness, Definition, MethodIr, PhiInput, Slot,
    SsaInstruction, Value, ValueId,
};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{BootstrapMethodFacts, CpEntryFacts, CpEntryKind, cp_entry};
use jarde_reader::model::JvmBytes;

use crate::decode::Operations;

use crate::facts::{ConstantValue, DynamicSite, InvokeKind, Operation};
use crate::stop::{StopReason, charge, poll, stop_from_error};

const TYPE_SWITCH: &[u8] = b"typeSwitch";
const TYPE_SWITCH_SITE: &[u8] = b"(Ljava/lang/Object;I)I";
const SWITCH_BOOTSTRAPS: &[u8] = b"java/lang/runtime/SwitchBootstraps";
const TYPE_SWITCH_BOOTSTRAP: &[u8] = b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;";
const CONSTANT_BOOTSTRAPS: &[u8] = b"java/lang/invoke/ConstantBootstraps";
const PRIMITIVE_CLASS_NAME: &[u8] = b"primitiveClass";
const PRIMITIVE_CLASS_BOOTSTRAP: &[u8] = b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/Class;)Ljava/lang/Class;";
const CLASS_DESCRIPTOR: &[u8] = b"Ljava/lang/Class;";
/// JVMS 5.4.3.5 `REF_invokeStatic`.
const REF_INVOKE_STATIC: u8 = 6;

/// One verified static label argument of a `SwitchBootstraps.typeSwitch` bootstrap row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TypeSwitchArg {
    /// A `CONSTANT_Class` reference or array type, in constant-pool internal form.
    Class(JvmBytes),
    /// A `CONSTANT_Dynamic` resolved via `ConstantBootstraps.primitiveClass` for one of the
    /// eight JVM primitive field descriptors (`B`, `C`, `D`, `F`, `I`, `J`, `S`, `Z`).
    PrimitiveClass(crate::ast::Type),
}

fn primitive_type_from_descriptor(name: &[u8]) -> Option<crate::ast::Type> {
    use crate::ast::Type;
    match name {
        b"B" => Some(Type::Byte),
        b"C" => Some(Type::Char),
        b"D" => Some(Type::Double),
        b"F" => Some(Type::Float),
        b"I" => Some(Type::Int),
        b"J" => Some(Type::Long),
        b"S" => Some(Type::Short),
        b"Z" => Some(Type::Boolean),
        _ => None,
    }
}

fn verify_primitive_class_dynamic(
    bootstrap_method_attr_index: u16,
    name: &JvmBytes,
    descriptor: &JvmBytes,
    rows: &[BootstrapMethodFacts],
    pool: &[CpEntryFacts],
    budget: &mut Budget,
    at: u32,
) -> Result<Option<crate::ast::Type>, StopReason> {
    charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
    if descriptor.0 != CLASS_DESCRIPTOR {
        return Ok(None);
    }
    let Some(primitive) = primitive_type_from_descriptor(&name.0) else {
        return Ok(None);
    };
    let Some(condy_row) = rows.get(usize::from(bootstrap_method_attr_index)) else {
        return Ok(None);
    };
    if !condy_row.arguments.is_empty() {
        return Ok(None);
    }
    let Ok(handle) = cp_entry(pool, condy_row.method_ref) else {
        return Ok(None);
    };
    let CpEntryKind::MethodHandle {
        reference_kind,
        reference_index,
    } = &handle.kind
    else {
        return Ok(None);
    };
    let Ok(method) = cp_entry(pool, *reference_index) else {
        return Ok(None);
    };
    let CpEntryKind::MethodRef {
        owner,
        name: bsm_name,
        descriptor: bsm_descriptor,
        ..
    } = &method.kind
    else {
        return Ok(None);
    };
    if *reference_kind != REF_INVOKE_STATIC
        || owner.0 != CONSTANT_BOOTSTRAPS
        || bsm_name.0 != PRIMITIVE_CLASS_NAME
        || bsm_descriptor.0 != PRIMITIVE_CLASS_BOOTSTRAP
    {
        return Ok(None);
    }
    Ok(Some(primitive))
}

/// Proves that `site` is a `SwitchBootstraps.typeSwitch` call whose static arguments are each a
/// `CONSTANT_Class` or a `CONSTANT_Dynamic` resolving `ConstantBootstraps.primitiveClass` for one
/// of the eight JVM primitive types, and returns them in the bootstrap's order.
///
/// `site` is the typed `invokedynamic` the caller read from the same class whose `rows` and
/// `pool` these are. A mismatch of any kind — the site's name or descriptor, the entry the site's
/// pool index resolves to, the bootstrap row, the handle's kind or target, an empty argument list,
/// or an argument that is neither a `CONSTANT_Class` nor a valid `ConstantBootstraps.primitiveClass`
/// dynamic constant — is `Ok(None)`; an index the pool does not hold is a mismatch too. `Err` is
/// only the budget or cancellation stop of the proof's own poll and charge.
pub(crate) fn verify_type_switch(
    site: &DynamicSite,
    rows: &[BootstrapMethodFacts],
    pool: &[CpEntryFacts],
    budget: &mut Budget,
    at: u32,
) -> Result<Option<Vec<TypeSwitchArg>>, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, Some(at)))?;
    charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
    if site.raw_name().0 != TYPE_SWITCH || site.raw_descriptor().0 != TYPE_SWITCH_SITE {
        return Ok(None);
    }
    let Ok(entry) = cp_entry(pool, site.cp()) else {
        return Ok(None);
    };
    let CpEntryKind::InvokeDynamic {
        bootstrap_method_attr_index,
        name,
        descriptor,
        ..
    } = &entry.kind
    else {
        return Ok(None);
    };
    if *bootstrap_method_attr_index != site.bootstrap_index()
        || name.0 != TYPE_SWITCH
        || descriptor.0 != TYPE_SWITCH_SITE
    {
        return Ok(None);
    }
    let Some(row) = rows.get(usize::from(*bootstrap_method_attr_index)) else {
        return Ok(None);
    };
    let Ok(handle) = cp_entry(pool, row.method_ref) else {
        return Ok(None);
    };
    let CpEntryKind::MethodHandle {
        reference_kind,
        reference_index,
    } = &handle.kind
    else {
        return Ok(None);
    };
    let Ok(method) = cp_entry(pool, *reference_index) else {
        return Ok(None);
    };
    let CpEntryKind::MethodRef {
        owner,
        name,
        descriptor,
        ..
    } = &method.kind
    else {
        return Ok(None);
    };
    if *reference_kind != REF_INVOKE_STATIC
        || owner.0 != SWITCH_BOOTSTRAPS
        || name.0 != TYPE_SWITCH
        || descriptor.0 != TYPE_SWITCH_BOOTSTRAP
        || row.arguments.is_empty()
    {
        return Ok(None);
    }
    let mut labels = Vec::with_capacity(row.arguments.len());
    for argument in &row.arguments {
        let Ok(argument) = cp_entry(pool, *argument) else {
            return Ok(None);
        };
        match &argument.kind {
            CpEntryKind::Class { name, .. } => labels.push(TypeSwitchArg::Class(name.clone())),
            CpEntryKind::Dynamic {
                bootstrap_method_attr_index: condy_index,
                name,
                descriptor,
                ..
            } => {
                let Some(primitive) = verify_primitive_class_dynamic(
                    *condy_index,
                    name,
                    descriptor,
                    rows,
                    pool,
                    budget,
                    at,
                )?
                else {
                    return Ok(None);
                };
                labels.push(TypeSwitchArg::PrimitiveClass(primitive));
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(labels))
}

/// The method shape the whole-body proof admits: a static method taking one `Object`, returning
/// `int`.
const SINGLE_OBJECT_SELECTOR: &[u8] = b"(Ljava/lang/Object;)I";
/// The exact null check javac writes for a pattern switch selector without `case null`, as
/// `invokestatic`.
const REQUIRE_NON_NULL: (&[u8], &[u8], &[u8]) = (
    b"java/util/Objects",
    b"requireNonNull",
    b"(Ljava/lang/Object;)Ljava/lang/Object;",
);
/// The key the restart local is initialized with and the first matched label dispatches on; a
/// second label dispatches on the next key. A `case null` arm dispatches on [`NULL_KEY`] instead.
const FIRST_KEY: i64 = 0;
/// The dispatch key of `case null`.
const NULL_KEY: i64 = -1;
/// `pop` (JVMS 6.5): the one instruction that discards the null check's returned reference.
const POP: u8 = 0x57;
/// `ireturn` (JVMS 6.5): the one exit a `(Ljava/lang/Object;)I` switch expression has.
const IRETURN: u8 = 0xac;

/// One constant result of the proved switch expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Arm {
    /// The `int` the arm pushes, as the decoded constant states it.
    pub(crate) value: i64,
    /// The SSA value of the arm's constant push, which the method's single `ireturn` merges.
    pub(crate) value_id: ValueId,
    /// The BCI of that push.
    pub(crate) eval_bci: u32,
    /// The arm's closing `goto` BCI, or `None` when it falls through into the return.
    pub(crate) exit_bci: Option<u32>,
}

/// One constant type arm of the proved switch expression, at the dispatch key of its position.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TypeArm {
    /// The `Class` label the site proves for this arm, in the pool's internal form.
    pub(crate) label: JvmBytes,
    /// The BCI of the `checkcast` to that label.
    pub(crate) checkcast_bci: u32,
    /// The binding `astore`, which javac writes even when nothing reads the binding.
    pub(crate) binding_store_bci: u32,
    pub(crate) binding_slot: u16,
    /// The arm's result and transfer.
    pub(crate) result: Arm,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum TypeArms {
    Unguarded(Vec<TypeArm>),
    General(Box<GeneralProof>),
    Pattern(Box<PatternSwitchProof>),
}

/// How a `null` selector leaves the proved method. javac writes one or the other, never both: a
/// switch without `case null` checks every selector first, and a switch with `case null` needs
/// no check because the null selector has its own arm.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum NullPath {
    /// Every selector is null-checked by `invokestatic Objects.requireNonNull` at this BCI before
    /// the dispatch; a `null` selector throws there and no arm runs.
    Throws { check_bci: u32 },
    /// `case null` dispatches on the key `-1` to this arm: one `int` constant and its `goto`.
    Returns(Arm),
}

/// The whole-method certificate of javac 21's one- or two-arm type `switch` expression lowering,
/// with or without a `case null` arm.
///
/// Every instruction of the method belongs to the shape; nothing else is in the body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BodyProof {
    /// The typed `typeSwitch` site, bound to the arms' labels by [`verify_type_switch`] over the
    /// same pool and bootstrap rows.
    pub(crate) site: DynamicSite,
    /// The entry `Object` parameter every selector read carries (the null check's argument, the
    /// selector store, the site's argument and every arm's `checkcast`), and the `aload`
    /// through which the site consumed it.
    pub(crate) selector: ValueId,
    /// The local slot of the entry parameter that supplies the selector.
    pub(crate) selector_parameter_slot: u16,
    pub(crate) selector_eval_bci: u32,
    pub(crate) selector_store_bci: u32,
    pub(crate) selector_slot: u16,
    pub(crate) restart_store_bci: u32,
    /// The `lookupswitch` over the site's result.
    pub(crate) dispatch_bci: u32,
    /// What a `null` selector does: throw at the null check, or return the `case null` arm.
    pub(crate) null_path: NullPath,
    /// The type arms in bootstrap order, which is the order of their dispatch keys above
    /// [`NULL_KEY`].
    type_arms: TypeArms,
    /// The independent default arm.
    pub(crate) default: Arm,
    pub(crate) return_bci: u32,
    /// Every instruction of the method, which the lowering may replace as one unit.
    pub(crate) owned_bcis: BTreeSet<u32>,
}

impl BodyProof {
    pub(crate) fn arms(&self) -> &[TypeArm] {
        match &self.type_arms {
            TypeArms::Unguarded(arms) => arms,
            TypeArms::General(_) | TypeArms::Pattern(_) => &[],
        }
    }

    pub(crate) fn general(&self) -> Option<&GeneralProof> {
        match &self.type_arms {
            TypeArms::General(general) => Some(general),
            TypeArms::Unguarded(_) | TypeArms::Pattern(_) => None,
        }
    }

    pub(crate) fn pattern(&self) -> Option<&PatternSwitchProof> {
        match &self.type_arms {
            TypeArms::Pattern(pattern) => Some(pattern),
            TypeArms::Unguarded(_) | TypeArms::General(_) => None,
        }
    }

    pub(crate) fn cyclic_blocks(&self) -> Option<&[CanonicalBlockId]> {
        match &self.type_arms {
            TypeArms::Unguarded(_) => None,
            TypeArms::General(general) => general.has_cycle.then_some(general.blocks.as_slice()),
            TypeArms::Pattern(pattern) => (pattern.has_cycle
                || pattern.has_exception_handlers
                || pattern.synthetic_default_match_exception_bci.is_some())
            .then_some(pattern.blocks.as_slice()),
        }
    }

    pub(crate) fn all_labels(&self) -> Vec<&JvmBytes> {
        match &self.type_arms {
            TypeArms::Unguarded(arms) => arms.iter().map(|arm| &arm.label).collect(),
            TypeArms::General(general) => general.arms.iter().map(|arm| &arm.label).collect(),
            TypeArms::Pattern(pattern) => pattern.class_labels.iter().collect(),
        }
    }
}

/// A `CONSTANT_Class` name that is an array of a primitive element type at any rank the JVMS
/// admits (at most 255 dimensions), as a field descriptor states it: `[` repeated, then one
/// primitive type character. `[V` is not a descriptor, and neither is a longer element.
fn is_primitive_array(label: &[u8]) -> bool {
    let rank = label.iter().take_while(|&&byte| byte == b'[').count();
    let Some([element]) = label.get(rank..) else {
        return false;
    };
    (1..=255).contains(&rank) && b"BCDFIJSZ".contains(element)
}

/// The head without `case null`, in order: aload_0, dup, requireNonNull, pop, astore selector,
/// iconst_0, istore restart, aload selector, iload restart, invokedynamic, lookupswitch. Eleven
/// instructions, so every index it spans is a position in that grammar, not a BCI.
const CHECKED_HEAD: usize = 11;
/// The head with `case null`, which needs no null check, in order: aload_0, astore selector,
/// iconst_0, istore restart, aload selector, iload restart, invokedynamic, lookupswitch. Eight
/// instructions.
const NULL_HEAD: usize = 8;
/// One type arm, in order: aload selector, checkcast, astore binding, int push, goto.
const ARM: usize = 5;
/// One `case null` arm, in order: int push, goto.
const NULL_ARM: usize = 2;

/// Proves that the whole method `ir` analyzed is javac 21's lowering of
/// `switch (x) { [case null -> k;] case <Label> name -> k; [case <Label> name -> k;]
/// default -> d; }` — no guard — and returns the facts a builder needs to emit it without reading
/// the bytecode again.
///
/// The proof is over structural facts of this run only: the decoded [`Operation`]s, the SSA
/// value identities, the canonical CFG and the frames. It admits a body when
///
/// - the method is static, `(Ljava/lang/Object;)I`, completely decoded, with no exception row;
/// - the entry parameter is saved once into a selector local, either directly or as the `dup`
///   copy of its lift whose other copy an exact `invokestatic Objects.requireNonNull` checks,
///   the check's result popped and read by nothing else;
/// - a restart local is initialized to `0` by the method's only write to it and read only by the
///   `typeSwitch` site, which has no other consumer than the one `lookupswitch`;
/// - without `case null` that switch has exactly the keys `0..n` with `n` one or two, targets
///   ascending in key order and a distinct default after them, and the site proves
///   ([`verify_type_switch`]) to exactly `n` `Class` labels in the same order; two labels are
///   admitted only when they are distinct and both primitive arrays, which cannot dominate one
///   another under an `Object` selector;
/// - with `case null` that switch has exactly the independent keys `-1` and `0`, three distinct
///   targets — the null arm, the one type arm and the default, the two arms in either physical
///   order — and the site proves to exactly one `Class` label; the null arm pushes one `int` and
///   `goto`s the return;
/// - each type arm reloads the selector, `checkcast`s it to its label, `astore`s the binding into
///   a local nothing else writes or reads and no other arm binds, pushes one `int` and `goto`s
///   the return;
/// - the default arm pushes one `int` and falls through into the method's only `ireturn`;
/// - the canonical graph is exactly `n + 3` blocks — the head the `lookupswitch` closes, one
///   block per case arm closed by its `goto`, the default push and the `ireturn` — partitioning
///   the instructions, joined by exactly the normal edges `head→arm`, `arm→return` per arm and
///   `head→default`, `default→return`, with no clone, unreachable node or handler; the return's
///   local phis are the trivial identity merges of the head's three locals, and its one stack
///   phi merges exactly the arms' and the default's `int` constants, each matched to the
///   predecessor the frame table says delivered it.
///
/// Anything else is `Ok(None)`; `Err` is only the budget or cancellation stop.
pub(crate) fn prove_type_switch_body(
    ir: &MethodIr,
    budget: &mut Budget,
) -> Result<Option<BodyProof>, StopReason> {
    let (Some(code), Some(ssa), Some(canonical), Some(frames)) =
        (ir.code(), ir.ssa(), ir.canonical(), ir.frames())
    else {
        return Ok(None);
    };
    let Some(declaration) = ir.declaration() else {
        return Ok(None);
    };
    poll(budget, Some(0))?;
    if !matches!(canonical.completeness(), CfgCompleteness::Complete)
        || code.stopped_at.is_some()
        || !code.exception_handlers.is_empty()
        || !declaration.is_static()
        || declaration.parameter_slots() != 1
        || declaration.descriptor().0 != SINGLE_OBJECT_SELECTOR
    {
        return Ok(None);
    }
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
        Some(0),
    )?;
    let ops = Operations::of(code, ir.constant_pool());
    let bcis: Vec<u32> = code.instructions.iter().map(|item| item.bci).collect();
    let positions: BTreeMap<u32, usize> =
        bcis.iter().enumerate().map(|(i, bci)| (*bci, i)).collect();
    if positions.len() != bcis.len() {
        return Ok(None);
    }
    let mut instructions: BTreeMap<u32, &SsaInstruction> = BTreeMap::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            instructions.insert(instruction.bci(), instruction);
        }
    }
    if instructions.len() != bcis.len() {
        return Ok(None);
    }
    let at = |bci: u32| instructions.get(&bci).copied();
    let load_slot = |bci: u32| {
        ops.get(bci).and_then(|op| match op {
            Operation::Load { slot } => Some(*slot),
            _ => None,
        })
    };
    let store_slot = |bci: u32| {
        ops.get(bci).and_then(|op| match op {
            Operation::Store { slot } => Some(*slot),
            _ => None,
        })
    };
    let int_push = |bci: u32| {
        ops.get(bci).and_then(|op| match op {
            Operation::Push(ConstantValue::Int(value)) => Some(*value),
            _ => None,
        })
    };
    // A value's uses are counted over instructions; the merges at the return are checked over
    // the phis and the frames below.
    let reads_exactly =
        |bci: u32, reads: &[(Slot, ValueId)]| at(bci).is_some_and(|i| i.reads() == reads);
    let writes_exactly =
        |bci: u32, writes: &[(Slot, ValueId)]| at(bci).is_some_and(|i| i.writes() == writes);
    let the_write = |bci: u32, slot: Slot| -> Option<ValueId> {
        let instruction = at(bci)?;
        let mut writes = instruction.writes().iter().filter(|(s, _)| *s == slot);
        let (_, value) = writes.next()?;
        writes.next().is_none().then_some(*value)
    };
    let instruction_uses = |value: ValueId| -> BTreeSet<u32> {
        ssa.value(value)
            .uses()
            .iter()
            .filter_map(|use_| use_.bci())
            .collect()
    };

    // The head opens with `aload_0`. Without `case null` a `dup` follows and the parameter's
    // null check stands between the lift and the store; with `case null` the store is next. From
    // the store on, both grammars agree: astore selector, iconst_0, istore restart, aload
    // selector, iload restart, invokedynamic, lookupswitch, each one position after the other.
    if bcis.len() <= CHECKED_HEAD || load_slot(bcis[0]) != Some(0) {
        return Ok(None);
    }
    let null_checked = matches!(ops.get(bcis[1]), Some(Operation::Duplicate));
    let (store, head) = if null_checked {
        (4, CHECKED_HEAD)
    } else {
        (1, NULL_HEAD)
    };
    let (push_bci, restart_bci, selector_load, restart_load, site_bci, dispatch_bci) = (
        bcis[store + 1],
        bcis[store + 2],
        bcis[store + 3],
        bcis[store + 4],
        bcis[store + 5],
        bcis[store + 6],
    );
    if null_checked {
        let Some(Operation::Invoke(call)) = ops.get(bcis[2]) else {
            return Ok(None);
        };
        if call.kind() != InvokeKind::Static
            || call.is_interface_reference()
            || call.raw_owner().0 != REQUIRE_NON_NULL.0
            || call.raw_name().0 != REQUIRE_NON_NULL.1
            || call.raw_descriptor().0 != REQUIRE_NON_NULL.2
            || at(bcis[3]).map(SsaInstruction::opcode) != Some(POP)
        {
            return Ok(None);
        }
    }
    let Some(selector_slot) = store_slot(bcis[store]) else {
        return Ok(None);
    };
    let Some(initial_restart) = int_push(push_bci) else {
        return Ok(None);
    };
    let Some(restart_slot) = store_slot(restart_bci) else {
        return Ok(None);
    };
    if load_slot(selector_load) != Some(selector_slot)
        || load_slot(restart_load) != Some(restart_slot)
    {
        return Ok(None);
    }
    let Some(Operation::InvokeDynamic(site)) = ops.get(site_bci) else {
        return Ok(None);
    };
    let site = site.clone();
    let Some((cases, default_target)) = ops.get(dispatch_bci).and_then(Operation::switch) else {
        return Ok(None);
    };
    if initial_restart != FIRST_KEY || !matches!(cases.len(), 1 | 2) {
        return Ok(None);
    }
    // The dispatch, by decoded target. The positions each key opens, in key order: without
    // `case null` every key opens a type arm, the first right after the head and the next after
    // it; with `case null` the key `-1` opens the null arm and the key `0` the one type arm, in
    // either physical order, directly after the head. In both the default is the push right after
    // the last arm, closed by the method's last instruction.
    let Some(default_at) = positions.get(&default_target).copied() else {
        return Ok(None);
    };
    let (case_at, null_at) = if null_checked {
        let mut case_at = Vec::with_capacity(cases.len());
        let mut previous_target = dispatch_bci;
        for (index, (key, target)) in cases.iter().enumerate() {
            let Some(at) = positions.get(target).copied() else {
                return Ok(None);
            };
            if i64::try_from(index).ok() != Some(*key)
                || *target <= previous_target
                || at != head + ARM * index
            {
                return Ok(None);
            }
            previous_target = *target;
            case_at.push(at);
        }
        if default_target <= previous_target || default_at != head + ARM * cases.len() {
            return Ok(None);
        }
        (case_at, None)
    } else {
        let [(null_key, null_target), (label_key, label_target)] = cases else {
            return Ok(None);
        };
        let (Some(null_at), Some(type_at)) = (
            positions.get(null_target).copied(),
            positions.get(label_target).copied(),
        ) else {
            return Ok(None);
        };
        let null_first = null_at == head && type_at == head + NULL_ARM;
        let type_first = type_at == head && null_at == head + ARM;
        if *null_key != NULL_KEY
            || *label_key != FIRST_KEY
            || *null_target == *label_target
            || default_target == *null_target
            || default_target == *label_target
            || !(null_first || type_first)
            || default_at != head + ARM + NULL_ARM
        {
            return Ok(None);
        }
        (vec![null_at, type_at], Some(null_at))
    };
    if default_at + 2 != bcis.len() {
        return Ok(None);
    }
    let return_bci = bcis[default_at + 1];
    let Some(raw_labels) = verify_type_switch(
        &site,
        ir.bootstrap_methods(),
        ir.constant_pool(),
        budget,
        site_bci,
    )?
    else {
        return Ok(None);
    };
    let Some(labels) = raw_labels
        .into_iter()
        .map(|arg| match arg {
            TypeSwitchArg::Class(name) => Some(name),
            TypeSwitchArg::PrimitiveClass(_) => None,
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    if labels.len() != case_at.len() - usize::from(null_at.is_some())
        || (labels.len() == 2
            && !(labels[0] != labels[1] && labels.iter().all(|label| is_primitive_array(&label.0))))
    {
        return Ok(None);
    }

    let Some(default_value) = int_push(bcis[default_at]) else {
        return Ok(None);
    };
    if !matches!(ops.get(return_bci), Some(Operation::Return))
        || code.instructions[default_at + 1].opcode != IRETURN
        || bcis
            .iter()
            .any(|&bci| matches!(ops.get(bci), Some(Operation::Return)) && bci != return_bci)
    {
        return Ok(None);
    }

    // Value identities, along the SSA's own def-use and copy edges. The entry parameter is the one
    // selector source: `aload_0` lifts it, and the selector store takes that lift — directly
    // with `case null`, or as the `dup` copy whose other copy the null check takes without.
    // The null check's result is popped and has no other reader. The restart local is written
    // once from the zero push and read once. The locals the shape owns are accessed only where
    // the shape says.
    let Some(selector) = ssa
        .blocks()
        .iter()
        .find(|block| block.block().bci() == 0)
        .and_then(|block| {
            block
                .entry()
                .iter()
                .find(|(slot, _)| *slot == Slot::Local(0))
                .map(|(_, value)| *value)
        })
    else {
        return Ok(None);
    };
    let (Some(lifted), Some(saved), Some(restart_init), Some(restart)) = (
        the_write(bcis[0], Slot::Stack(0)),
        the_write(bcis[store], Slot::Local(selector_slot)),
        the_write(push_bci, Slot::Stack(0)),
        the_write(restart_bci, Slot::Local(restart_slot)),
    ) else {
        return Ok(None);
    };
    let (Some(selector_argument), Some(restart_argument), Some(dispatch_value)) = (
        the_write(selector_load, Slot::Stack(0)),
        the_write(restart_load, Slot::Stack(1)),
        the_write(site_bci, Slot::Stack(0)),
    ) else {
        return Ok(None);
    };
    let (selector_operand, null_check) = if null_checked {
        let (Some(copy_low), Some(copy_high), Some(null_result)) = (
            the_write(bcis[1], Slot::Stack(0)),
            the_write(bcis[1], Slot::Stack(1)),
            the_write(bcis[2], Slot::Stack(1)),
        ) else {
            return Ok(None);
        };
        (copy_low, Some((copy_high, null_result)))
    } else {
        (lifted, None)
    };
    let Some(default_id) = the_write(bcis[default_at], Slot::Stack(0)) else {
        return Ok(None);
    };
    // The `case null` arm: one `int` constant no instruction reads and its `goto` to the return.
    let null_arm = match null_at {
        Some(at) => {
            let (null_push_bci, null_exit_bci) = (bcis[at], bcis[at + 1]);
            let (Some(value), Some(value_id)) = (
                int_push(null_push_bci),
                the_write(null_push_bci, Slot::Stack(0)),
            ) else {
                return Ok(None);
            };
            if !matches!(ops.get(null_exit_bci), Some(Operation::Transfer))
                || branch_target(code, at + 1) != Some(return_bci)
                || instruction_uses(value_id) != BTreeSet::new()
            {
                return Ok(None);
            }
            Some(Arm {
                value,
                value_id,
                eval_bci: null_push_bci,
                exit_bci: Some(null_exit_bci),
            })
        }
        None => None,
    };
    // Each type arm, in dispatch order. Its reload reads the saved selector, its `checkcast` is
    // to its own label, its binding is written once into a slot no other arm or the head owns
    // and never read, its constant has no instruction reader, and its `goto` closes on the
    // return: only the return's merge takes the constants.
    let mut arms = Vec::with_capacity(labels.len());
    let mut saved_reads = BTreeSet::from([selector_load]);
    let mut taken = vec![selector_slot, restart_slot];
    // The positions of the type arms, in dispatch order: every case the null arm does not open.
    let type_at = case_at.iter().copied().filter(|at| Some(*at) != null_at);
    for (label, first) in labels.into_iter().zip(type_at) {
        let (reload_bci, checkcast_bci, binding_bci, push_bci, exit_bci) = (
            bcis[first],
            bcis[first + 1],
            bcis[first + 2],
            bcis[first + 3],
            bcis[first + 4],
        );
        let (Some(Operation::CheckCast { ty }), Some(binding_slot), Some(value)) = (
            ops.get(checkcast_bci),
            store_slot(binding_bci),
            int_push(push_bci),
        ) else {
            return Ok(None);
        };
        let (Some(reload), Some(cast), Some(binding), Some(pushed)) = (
            the_write(reload_bci, Slot::Stack(0)),
            the_write(checkcast_bci, Slot::Stack(0)),
            the_write(binding_bci, Slot::Local(binding_slot)),
            the_write(push_bci, Slot::Stack(0)),
        ) else {
            return Ok(None);
        };
        if load_slot(reload_bci) != Some(selector_slot)
            || *ty != label
            || !matches!(ops.get(exit_bci), Some(Operation::Transfer))
            || branch_target(code, first + ARM - 1) != Some(return_bci)
            || !reads_exactly(reload_bci, &[(Slot::Local(selector_slot), saved)])
            || !writes_exactly(reload_bci, &[(Slot::Stack(0), reload)])
            || !reads_exactly(checkcast_bci, &[(Slot::Stack(0), reload)])
            || !writes_exactly(checkcast_bci, &[(Slot::Stack(0), cast)])
            || !reads_exactly(binding_bci, &[(Slot::Stack(0), cast)])
            || !writes_exactly(binding_bci, &[(Slot::Local(binding_slot), binding)])
            || instruction_uses(reload) != BTreeSet::from([checkcast_bci])
            || instruction_uses(cast) != BTreeSet::from([binding_bci])
            || !ssa.value(binding).uses().is_empty()
            || local_accesses(ssa, Slot::Local(binding_slot))
                != (BTreeSet::new(), BTreeSet::from([binding_bci]))
            || instruction_uses(pushed) != BTreeSet::new()
            || binding_slot == 0
            || taken.contains(&binding_slot)
        {
            return Ok(None);
        }
        saved_reads.insert(reload_bci);
        taken.push(binding_slot);
        arms.push(TypeArm {
            label,
            checkcast_bci,
            binding_store_bci: binding_bci,
            binding_slot,
            result: Arm {
                value,
                value_id: pushed,
                eval_bci: push_bci,
                exit_bci: Some(exit_bci),
            },
        });
    }
    // The null check of the head that has one: the two `dup` copies of the lift are the check's
    // argument and the selector store's operand, and the check's result is consumed by the `pop`
    // and by nothing else.
    if let Some((copy_high, null_result)) = null_check
        && (!reads_exactly(bcis[1], &[(Slot::Stack(0), lifted)])
            || !writes_exactly(
                bcis[1],
                &[
                    (Slot::Stack(0), selector_operand),
                    (Slot::Stack(1), copy_high),
                ],
            )
            || !at(bcis[1]).is_some_and(|i| {
                i.copies().contains(&(selector_operand, lifted))
                    && i.copies().contains(&(copy_high, lifted))
            })
            || !reads_exactly(bcis[2], &[(Slot::Stack(1), copy_high)])
            || !writes_exactly(bcis[2], &[(Slot::Stack(1), null_result)])
            || !reads_exactly(bcis[3], &[(Slot::Stack(1), null_result)])
            || instruction_uses(null_result) != BTreeSet::from([bcis[3]]))
    {
        return Ok(None);
    }
    if !matches!(ssa.value(selector).def(), Definition::Entry { slot: Slot::Local(0), .. })
        || !reads_exactly(bcis[0], &[(Slot::Local(0), selector)])
        || !writes_exactly(bcis[0], &[(Slot::Stack(0), lifted)])
        || !reads_exactly(bcis[store], &[(Slot::Stack(0), selector_operand)])
        || !writes_exactly(bcis[store], &[(Slot::Local(selector_slot), saved)])
        || !reads_exactly(restart_bci, &[(Slot::Stack(0), restart_init)])
        || !writes_exactly(restart_bci, &[(Slot::Local(restart_slot), restart)])
        || !reads_exactly(selector_load, &[(Slot::Local(selector_slot), saved)])
        || !writes_exactly(selector_load, &[(Slot::Stack(0), selector_argument)])
        || !reads_exactly(restart_load, &[(Slot::Local(restart_slot), restart)])
        || !writes_exactly(restart_load, &[(Slot::Stack(1), restart_argument)])
        || !reads_exactly(site_bci, &[(Slot::Stack(1), restart_argument), (Slot::Stack(0), selector_argument)])
        || !writes_exactly(site_bci, &[(Slot::Stack(0), dispatch_value)])
        || !reads_exactly(dispatch_bci, &[(Slot::Stack(0), dispatch_value)])
        || instruction_uses(lifted)
            != BTreeSet::from([if null_checked { bcis[1] } else { bcis[store] }])
        || instruction_uses(selector_operand) != BTreeSet::from([bcis[store]])
        || instruction_uses(restart_init) != BTreeSet::from([restart_bci])
        || instruction_uses(dispatch_value) != BTreeSet::from([dispatch_bci])
        || instruction_uses(restart) != BTreeSet::from([restart_load])
        || instruction_uses(selector) != BTreeSet::from([bcis[0]])
        || instruction_uses(saved) != saved_reads
        || instruction_uses(selector_argument) != BTreeSet::from([site_bci])
        || instruction_uses(restart_argument) != BTreeSet::from([site_bci])
        || instruction_uses(default_id) != BTreeSet::new()
        // No local is touched outside the shape: the parameter is read once, the selector local
        // is written and read where the head and the arms say, the restart local exactly as the
        // head says, and each binding once by its own arm. The parameter, the selector and the
        // restart local share no slot; a binding shares none of them.
        || local_accesses(ssa, Slot::Local(0)) != (BTreeSet::from([bcis[0]]), BTreeSet::new())
        || local_accesses(ssa, Slot::Local(selector_slot))
            != (saved_reads, BTreeSet::from([bcis[store]]))
        || local_accesses(ssa, Slot::Local(restart_slot))
            != (BTreeSet::from([restart_load]), BTreeSet::from([restart_bci]))
        || selector_slot == 0
        || restart_slot == 0
        || selector_slot == restart_slot
    {
        return Ok(None);
    }

    // Control, over the canonical blocks as the normalization published them: the head is one
    // straight chain the dispatch closes (javac puts no branch target inside the head, so it is
    // one fused node), each case arm is one node its `goto` closes, the default arm is its one
    // push, and the return is the `ireturn`. No clone, no unreachable node, no handler row, no
    // protected effect, and exactly the normal edges the dispatch and the arms state.
    let block_of = |bci: u32| -> Option<CanonicalBlockId> {
        ssa.blocks()
            .iter()
            .find(|block| {
                block
                    .instructions()
                    .iter()
                    .any(|instruction| instruction.bci() == bci)
            })
            .map(|block| block.block().clone())
    };
    let (Some(head_block), Some(default_block), Some(return_block)) = (
        block_of(bcis[0]),
        block_of(bcis[default_at]),
        block_of(return_bci),
    ) else {
        return Ok(None);
    };
    // Each case arm is one node: the one its decoded dispatch target opens.
    let Some(case_blocks) = cases
        .iter()
        .map(|(_, target)| block_of(*target))
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    let instruction_bcis_of = |id: &CanonicalBlockId| -> BTreeSet<u32> {
        ssa.block(id)
            .map(|block| {
                block
                    .instructions()
                    .iter()
                    .map(|instruction| instruction.bci())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut expected_edges = BTreeSet::from([
        (head_block.clone(), default_block.clone()),
        (default_block.clone(), return_block.clone()),
    ]);
    for block in &case_blocks {
        expected_edges.insert((head_block.clone(), block.clone()));
        expected_edges.insert((block.clone(), return_block.clone()));
    }
    let edges: BTreeSet<_> = canonical
        .edges()
        .iter()
        .map(|edge| (edge.from().clone(), edge.to().clone()))
        .collect();
    if canonical.blocks().iter().any(|block| block.id().is_clone())
        || !canonical.unreachable().is_empty()
        || !canonical.handler_rows().is_empty()
        || canonical
            .throw_sites()
            .iter()
            .any(|site| !site.handlers().is_empty())
        || canonical.blocks().len() != cases.len() + 3
        || ssa.blocks().len() != cases.len() + 3
        || canonical.edges().len() != 2 * (cases.len() + 1)
        || canonical
            .edges()
            .iter()
            .any(|edge| !matches!(edge.kind(), CanonicalEdgeKind::Normal))
        || edges != expected_edges
        || block_of(dispatch_bci).as_ref() != Some(&head_block)
        || instruction_bcis_of(&head_block) != bcis[..head].iter().copied().collect()
        || case_blocks.iter().zip(&case_at).any(|(block, at)| {
            // A type arm is `ARM` instructions and the null arm `NULL_ARM`.
            let len = if Some(*at) == null_at { NULL_ARM } else { ARM };
            instruction_bcis_of(block) != bcis[*at..*at + len].iter().copied().collect()
        })
        || instruction_bcis_of(&default_block) != BTreeSet::from([bcis[default_at]])
        || instruction_bcis_of(&return_block) != BTreeSet::from([return_bci])
    {
        return Ok(None);
    }

    // The merge at the return. Every phi sits in the return block. A local phi is the trivial
    // identity merge of the value every predecessor arrives with — the parameter, the selector
    // and the restart; the bindings are not merged, since each is set on one edge only. The one
    // stack phi merges exactly the arms' and the default's constants, and each of its inputs is
    // the value the predecessor the frame table's logical input names delivered; the return is
    // entered with a stack of one `int` and reads the phi.
    let Some(returned) = at(return_bci).and_then(|instruction| {
        instruction
            .reads()
            .iter()
            .find(|(slot, _)| *slot == Slot::Stack(0))
            .map(|(_, value)| *value)
    }) else {
        return Ok(None);
    };
    let phis = ssa.phis();
    let identity_locals = [
        (Slot::Local(0), selector),
        (Slot::Local(selector_slot), saved),
        (Slot::Local(restart_slot), restart),
    ];
    if phis.iter().any(|phi| phi.block() != &return_block)
        || phis.len() != identity_locals.len() + 1
        || !identity_locals.iter().all(|(slot, value)| {
            phis.iter().filter(|phi| phi.slot() == *slot).count() == 1
                && phis.iter().filter(|phi| phi.slot() == *slot).all(|phi| {
                    phi.inputs().len() == cases.len() + 1
                        && phi
                            .inputs()
                            .iter()
                            .all(|input| *input == PhiInput::Value(*value))
                        && ssa.value(phi.value()).replaced_by() == Some(*value)
                })
        })
    {
        return Ok(None);
    }
    let [stack_phi] = phis
        .iter()
        .filter(|phi| matches!(phi.slot(), Slot::Stack(_)))
        .collect::<Vec<_>>()[..]
    else {
        return Ok(None);
    };
    // The constant each case block delivers, in dispatch order: the null arm's where the head
    // has one, then each type arm's.
    let case_ids = null_arm
        .iter()
        .map(|arm| arm.value_id)
        .chain(arms.iter().map(|arm| arm.result.value_id));
    let mut delivered_by = BTreeMap::from([(default_block.clone(), default_id)]);
    for (block, id) in case_blocks.iter().zip(case_ids) {
        delivered_by.insert(block.clone(), id);
    }
    let Some(entry) = frames.entry(&return_block) else {
        return Ok(None);
    };
    let returned = ssa.value(returned).replaced_by().unwrap_or(returned);
    let inputs = stack_phi.inputs().iter().zip(entry.inputs());
    if stack_phi.value() != returned
        || !matches!(ssa.value(returned).def(), Definition::Phi { .. })
        || stack_phi.inputs().len() != cases.len() + 1
        || entry.stack() != [Value::Int]
        || entry.inputs().len() != cases.len() + 1
        || entry
            .inputs()
            .iter()
            .map(|input| input.from().clone())
            .collect::<BTreeSet<_>>()
            != delivered_by.keys().cloned().collect()
        || inputs.into_iter().any(|(input, edge)| {
            edge.exception().is_some()
                || delivered_by
                    .get(edge.from())
                    .is_none_or(|value| *input != PhiInput::Value(*value))
        })
    {
        return Ok(None);
    }
    // Every instruction is accounted for: the head, the arms, the default arm, the return.
    let owned_bcis: BTreeSet<u32> = bcis.iter().copied().collect();
    for bci in &owned_bcis {
        poll(budget, Some(*bci))?;
    }
    Ok(Some(BodyProof {
        site,
        selector,
        selector_parameter_slot: 0,
        selector_eval_bci: selector_load,
        selector_store_bci: bcis[store],
        selector_slot,
        restart_store_bci: restart_bci,
        dispatch_bci,
        null_path: match null_arm {
            Some(arm) => NullPath::Returns(arm),
            None => NullPath::Throws { check_bci: bcis[2] },
        },
        type_arms: TypeArms::Unguarded(arms),
        default: Arm {
            value: default_value,
            value_id: default_id,
            eval_bci: bcis[default_at],
            exit_bci: None,
        },
        return_bci,
        owned_bcis,
    }))
}

/// The BCIs of the instructions that read and that write one local, as the SSA states them.
fn local_accesses(
    ssa: &jarde_jvm::method_ir::SsaTable,
    slot: Slot,
) -> (BTreeSet<u32>, BTreeSet<u32>) {
    let mut reads = BTreeSet::new();
    let mut writes = BTreeSet::new();
    for instruction in ssa.blocks().iter().flat_map(|block| block.instructions()) {
        if instruction
            .reads()
            .iter()
            .any(|(access, _)| *access == slot)
        {
            reads.insert(instruction.bci());
        }
        if instruction
            .writes()
            .iter()
            .any(|(access, _)| *access == slot)
        {
            writes.insert(instruction.bci());
        }
    }
    (reads, writes)
}

/// The BCI a `goto` at `index` of `code` transfers to.
fn branch_target(code: &jarde_reader::classfile::MethodCodeFacts, index: usize) -> Option<u32> {
    let instruction = code.instructions.get(index)?;
    let offset = code.operands().get(index)?.branch_offset?;
    instruction.bci.checked_add_signed(offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_jvm::engine::analyze_method_ir;
    use jarde_jvm::environment::ResolutionEnvironment;
    use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
    use jarde_jvm::method_ir::MethodIrAnalysis;
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::Limits;
    use jarde_reader::classfile::{
        AttributeShell, ClassFacts, OutputLevel, attribute_facts, bootstrap_methods, class_facts,
    };
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId,
        PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, ModuleMode, MultiReleasePolicy,
        PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
    };

    const SINGLES: &[u8] = include_bytes!("../tests/fixtures/java21-type-switch/Singles.class");
    const NULL_CASE: &[u8] =
        include_bytes!("../tests/fixtures/java21-type-switch/NullArm/probe12/NullArm.class");
    const GUARD: &[u8] =
        include_bytes!("../tests/fixtures/java21-type-switch/Guard/probe12/Guard.class");

    fn budget() -> Budget {
        Budget::new(Limits {
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            analysis_steps: 1 << 20,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        })
    }

    struct Fixture {
        facts: ClassFacts,
        rows: Vec<BootstrapMethodFacts>,
    }

    /// A class's own pool and bootstrap table, read through the ordinary reader path.
    fn fixture(class: &[u8]) -> Fixture {
        let mut budget = budget();
        let facts = class_facts(class, &mut budget).expect("fixture reads");
        let shell: AttributeShell = facts
            .attributes
            .iter()
            .find(|shell| shell.name.raw().0 == b"BootstrapMethods")
            .expect("fixture carries BootstrapMethods")
            .clone();
        assert!(
            attribute_facts(class, &facts.attributes, &facts.constant_pool, &mut budget).is_ok()
        );
        let _ = OutputLevel::Java8;
        let rows = bootstrap_methods(class, &shell, &facts.constant_pool, &mut budget)
            .expect("bootstrap rows read");
        Fixture { facts, rows }
    }

    /// The one `typeSwitch` `InvokeDynamic` entry of the pool, found by its own name.
    fn site(facts: &ClassFacts) -> DynamicSite {
        let entry = facts
            .constant_pool
            .iter()
            .find(|entry| {
                matches!(&entry.kind, CpEntryKind::InvokeDynamic { name, .. } if name.0 == b"typeSwitch")
            })
            .expect("fixture holds a typeSwitch site");
        let CpEntryKind::InvokeDynamic {
            bootstrap_method_attr_index,
            name,
            descriptor,
            ..
        } = &entry.kind
        else {
            unreachable!()
        };
        DynamicSite::from_raw(
            entry.index,
            *bootstrap_method_attr_index,
            name.clone(),
            descriptor.clone(),
        )
    }

    fn labels(class: &[u8]) -> Vec<TypeSwitchArg> {
        let fixture = fixture(class);
        verify_type_switch(
            &site(&fixture.facts),
            &fixture.rows,
            &fixture.facts.constant_pool,
            &mut budget(),
            11,
        )
        .unwrap()
        .expect("site is a typeSwitch bootstrap")
    }

    #[test]
    fn the_real_single_class_type_switch_is_proved_with_its_label() {
        assert_eq!(
            labels(SINGLES),
            [TypeSwitchArg::Class(JvmBytes(b"java/lang/String".to_vec()))]
        );
    }

    #[test]
    fn site_shape_and_bootstrap_linkage_mismatches_are_refused() {
        let fixture = fixture(SINGLES);
        let pool = &fixture.facts.constant_pool;
        let real = site(&fixture.facts);
        // Site descriptor.
        let wrong_site = DynamicSite::from_raw(
            real.cp(),
            real.bootstrap_index(),
            JvmBytes(b"typeSwitch".to_vec()),
            JvmBytes(b"(Ljava/lang/Object;I)V".to_vec()),
        );
        assert_eq!(
            verify_type_switch(&wrong_site, &fixture.rows, pool, &mut budget(), 11),
            Ok(None)
        );
        // Site's bootstrap row index disagreeing with the pool entry.
        let wrong_row = DynamicSite::from_raw(
            real.cp(),
            real.bootstrap_index().wrapping_add(1),
            real.raw_name().clone(),
            real.raw_descriptor().clone(),
        );
        assert_eq!(
            verify_type_switch(&wrong_row, &fixture.rows, pool, &mut budget(), 11),
            Ok(None)
        );
        // Handle kind: the same Methodref through a REF_getField handle is not the bootstrap.
        let handle_ok = fixture.rows[0].method_ref;
        let CpEntryKind::MethodHandle {
            reference_index, ..
        } = &pool
            .iter()
            .find(|entry| entry.index == handle_ok)
            .unwrap()
            .kind
        else {
            unreachable!()
        };
        let wrong_kind = BootstrapMethodFacts {
            method_ref: *reference_index,
            arguments: fixture.rows[0].arguments.clone(),
        };
        assert_eq!(
            verify_type_switch(&real, &[wrong_kind], pool, &mut budget(), 11),
            Ok(None)
        );
        // Argument kind: a Utf8 constant is not a Class label.
        let utf8 = pool
            .iter()
            .find_map(|entry| matches!(entry.kind, CpEntryKind::Utf8 { .. }).then_some(entry.index))
            .expect("fixture holds Utf8 constants");
        let wrong_argument = BootstrapMethodFacts {
            method_ref: handle_ok,
            arguments: vec![utf8],
        };
        assert_eq!(
            verify_type_switch(&real, &[wrong_argument], pool, &mut budget(), 11),
            Ok(None)
        );
        // Argument count: two class labels prove both, in the row's order; three prove none.
        let second_class = pool
            .iter()
            .find_map(|entry| match &entry.kind {
                CpEntryKind::Class { name, .. } if name.0 != b"java/lang/String" => {
                    Some(entry.index)
                }
                _ => None,
            })
            .expect("fixture holds another class");
        let two_labels = BootstrapMethodFacts {
            method_ref: handle_ok,
            arguments: vec![fixture.rows[0].arguments[0], second_class],
        };
        let CpEntryKind::Class { name, .. } = &pool
            .iter()
            .find(|entry| entry.index == second_class)
            .unwrap()
            .kind
        else {
            unreachable!()
        };
        assert_eq!(
            verify_type_switch(
                &real,
                std::slice::from_ref(&two_labels),
                pool,
                &mut budget(),
                11
            ),
            Ok(Some(vec![
                TypeSwitchArg::Class(JvmBytes(b"java/lang/String".to_vec())),
                TypeSwitchArg::Class(name.clone()),
            ]))
        );
        let three_labels = BootstrapMethodFacts {
            method_ref: handle_ok,
            arguments: vec![
                fixture.rows[0].arguments[0],
                second_class,
                fixture.rows[0].arguments[0],
            ],
        };
        assert_eq!(
            verify_type_switch(&real, &[three_labels], pool, &mut budget(), 11),
            Ok(Some(vec![
                TypeSwitchArg::Class(JvmBytes(b"java/lang/String".to_vec())),
                TypeSwitchArg::Class(name.clone()),
                TypeSwitchArg::Class(JvmBytes(b"java/lang/String".to_vec())),
            ]))
        );
        let empty_labels = BootstrapMethodFacts {
            method_ref: handle_ok,
            arguments: Vec::new(),
        };
        assert_eq!(
            verify_type_switch(&real, &[empty_labels], pool, &mut budget(), 11),
            Ok(None)
        );
    }

    #[test]
    fn primitive_class_dynamic_args_are_verified_for_all_eight_primitives_and_invalid_condy_refused()
     {
        use crate::ast::Type;
        use jarde_reader::model::ByteSpan;

        let fixture = fixture(SINGLES);
        let real = site(&fixture.facts);
        let handle_ok = fixture.rows[0].method_ref;
        let string_class_cp = fixture.rows[0].arguments[0];

        let next_index = fixture
            .facts
            .constant_pool
            .iter()
            .map(|e| e.index)
            .max()
            .unwrap_or(0)
            + 1;
        let cp = |index: u16, kind: CpEntryKind| CpEntryFacts {
            index,
            span: ByteSpan {
                start: 0,
                length: 0,
            },
            kind,
        };
        let make_pool_and_rows = |dyn_name: &[u8],
                                  dyn_desc: &[u8],
                                  condy_bsm_owner: &[u8],
                                  condy_bsm_name: &[u8],
                                  condy_bsm_desc: &[u8],
                                  condy_handle_kind: u8,
                                  condy_extra_args: Vec<u16>,
                                  condy_row_index: u16| {
            let mut pool = fixture.facts.constant_pool.clone();
            let method_idx = next_index;
            let handle_idx = next_index + 1;
            let dyn_idx = next_index + 2;
            pool.push(cp(
                method_idx,
                CpEntryKind::MethodRef {
                    class_index: 1,
                    name_and_type_index: 1,
                    owner: JvmBytes(condy_bsm_owner.to_vec()),
                    name: JvmBytes(condy_bsm_name.to_vec()),
                    descriptor: JvmBytes(condy_bsm_desc.to_vec()),
                },
            ));
            pool.push(cp(
                handle_idx,
                CpEntryKind::MethodHandle {
                    reference_kind: condy_handle_kind,
                    reference_index: method_idx,
                },
            ));
            pool.push(cp(
                dyn_idx,
                CpEntryKind::Dynamic {
                    bootstrap_method_attr_index: condy_row_index,
                    name_and_type_index: 1,
                    name: JvmBytes(dyn_name.to_vec()),
                    descriptor: JvmBytes(dyn_desc.to_vec()),
                },
            ));
            let rows = vec![
                BootstrapMethodFacts {
                    method_ref: handle_ok,
                    arguments: vec![string_class_cp, dyn_idx],
                },
                BootstrapMethodFacts {
                    method_ref: handle_idx,
                    arguments: condy_extra_args,
                },
            ];
            (pool, rows)
        };

        // All 8 valid JVM primitive descriptors succeed alongside a Class argument.
        let primitives: [(&[u8], Type); 8] = [
            (b"B", Type::Byte),
            (b"C", Type::Char),
            (b"D", Type::Double),
            (b"F", Type::Float),
            (b"I", Type::Int),
            (b"J", Type::Long),
            (b"S", Type::Short),
            (b"Z", Type::Boolean),
        ];
        for (desc, expected_ty) in primitives {
            let (pool, rows) = make_pool_and_rows(
                desc,
                CLASS_DESCRIPTOR,
                CONSTANT_BOOTSTRAPS,
                PRIMITIVE_CLASS_NAME,
                PRIMITIVE_CLASS_BOOTSTRAP,
                REF_INVOKE_STATIC,
                Vec::new(),
                1,
            );
            assert_eq!(
                verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
                Ok(Some(vec![
                    TypeSwitchArg::Class(JvmBytes(b"java/lang/String".to_vec())),
                    TypeSwitchArg::PrimitiveClass(expected_ty),
                ])),
                "primitive descriptor {:?}",
                std::str::from_utf8(desc)
            );
        }

        // Refusal 1: `"V"` (void) is NOT a primitive pattern class.
        let (pool, rows) = make_pool_and_rows(
            b"V",
            CLASS_DESCRIPTOR,
            CONSTANT_BOOTSTRAPS,
            PRIMITIVE_CLASS_NAME,
            PRIMITIVE_CLASS_BOOTSTRAP,
            REF_INVOKE_STATIC,
            Vec::new(),
            1,
        );
        assert_eq!(
            verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
            Ok(None)
        );

        // Refusal 2: wrong dynamic descriptor (`Ljava/lang/Object;` instead of `Ljava/lang/Class;`).
        let (pool, rows) = make_pool_and_rows(
            b"I",
            b"Ljava/lang/Object;",
            CONSTANT_BOOTSTRAPS,
            PRIMITIVE_CLASS_NAME,
            PRIMITIVE_CLASS_BOOTSTRAP,
            REF_INVOKE_STATIC,
            Vec::new(),
            1,
        );
        assert_eq!(
            verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
            Ok(None)
        );

        // Refusal 3: non-`primitiveClass` condy bootstrap (e.g. `ConstantBootstraps.nullConstant`).
        let (pool, rows) = make_pool_and_rows(
            b"I",
            CLASS_DESCRIPTOR,
            CONSTANT_BOOTSTRAPS,
            b"nullConstant",
            PRIMITIVE_CLASS_BOOTSTRAP,
            REF_INVOKE_STATIC,
            Vec::new(),
            1,
        );
        assert_eq!(
            verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
            Ok(None)
        );

        // Refusal 4: wrong condy bootstrap owner.
        let (pool, rows) = make_pool_and_rows(
            b"I",
            CLASS_DESCRIPTOR,
            b"example/CustomBootstraps",
            PRIMITIVE_CLASS_NAME,
            PRIMITIVE_CLASS_BOOTSTRAP,
            REF_INVOKE_STATIC,
            Vec::new(),
            1,
        );
        assert_eq!(
            verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
            Ok(None)
        );

        // Refusal 5: extra bootstrap arguments on `primitiveClass` row.
        let (pool, rows) = make_pool_and_rows(
            b"I",
            CLASS_DESCRIPTOR,
            CONSTANT_BOOTSTRAPS,
            PRIMITIVE_CLASS_NAME,
            PRIMITIVE_CLASS_BOOTSTRAP,
            REF_INVOKE_STATIC,
            vec![string_class_cp],
            1,
        );
        assert_eq!(
            verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
            Ok(None)
        );

        // Refusal 6: wrong handle kind (non-`REF_invokeStatic`).
        let (pool, rows) = make_pool_and_rows(
            b"I",
            CLASS_DESCRIPTOR,
            CONSTANT_BOOTSTRAPS,
            PRIMITIVE_CLASS_NAME,
            PRIMITIVE_CLASS_BOOTSTRAP,
            5, // REF_invokeVirtual
            Vec::new(),
            1,
        );
        assert_eq!(
            verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
            Ok(None)
        );

        // Refusal 7: out-of-bounds condy bootstrap_method_attr_index.
        let (pool, rows) = make_pool_and_rows(
            b"I",
            CLASS_DESCRIPTOR,
            CONSTANT_BOOTSTRAPS,
            PRIMITIVE_CLASS_NAME,
            PRIMITIVE_CLASS_BOOTSTRAP,
            REF_INVOKE_STATIC,
            Vec::new(),
            9,
        );
        assert_eq!(
            verify_type_switch(&real, &rows, &pool, &mut budget(), 11),
            Ok(None)
        );
    }

    #[test]
    fn budget_and_cancellation_are_stops() {
        let fixture = fixture(SINGLES);
        let site = site(&fixture.facts);
        let mut cancelled = budget();
        cancelled.cancellation_token().cancel();
        assert_eq!(
            verify_type_switch(
                &site,
                &fixture.rows,
                &fixture.facts.constant_pool,
                &mut cancelled,
                11
            ),
            Err(StopReason::Cancelled { at: Some(11) })
        );
        let mut exhausted = Budget::new(Limits {
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        assert!(matches!(
            verify_type_switch(
                &site,
                &fixture.rows,
                &fixture.facts.constant_pool,
                &mut exhausted,
                11
            ),
            Err(StopReason::Budget { .. })
        ));
    }

    #[test]
    fn only_primitive_array_labels_are_primitive_arrays() {
        for element in b"BCDFIJSZ" {
            for rank in [1, 2, 255] {
                let label = format!("[{}{}", "[".repeat(rank - 1), *element as char);
                assert!(is_primitive_array(label.as_bytes()), "{label}");
            }
        }
        for label in ["[I", "[[J", "[[[Z"] {
            assert!(is_primitive_array(label.as_bytes()), "{label}");
        }
        let invalid = [
            "java/lang/String".to_owned(),
            "[Ljava/lang/String;".to_owned(),
            "[[Ljava/lang/Object;".to_owned(),
            "[V".to_owned(),
            "[".to_owned(),
            "[II".to_owned(),
            "I".to_owned(),
            "[".repeat(256),
            format!("[{}V", "[".repeat(254)),
        ];
        for label in invalid {
            assert!(!is_primitive_array(label.as_bytes()), "{label}");
        }
    }

    /// A budget large enough for the real analysis of one fixture method.
    fn full_budget() -> Budget {
        Budget::new(Limits {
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
        })
    }

    /// Runs the real JVM analysis (every stage, Java 21 runtime profile) over `class` bytes and
    /// returns the `MethodIr` of `name(Ljava/lang/Object;)I`. The analysis itself must succeed:
    /// a body the engine cannot frame-check is not evidence for this proof either way.
    fn analyze(class: &[u8], owner: &str, name: &str, budget: &mut Budget) -> MethodIrAnalysis {
        let snapshot =
            ArtifactSnapshot::open(ArtifactInput::bytes(class.to_vec()), budget).unwrap();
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
            descriptor: JvmBytes(b"(Ljava/lang/Object;)I".to_vec()),
        };
        let domain = LoadDomain {
            loader: jarde_reader::view::LoaderId("app".to_owned()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let environment = ResolutionEnvironment {
            runtime: RuntimeView {
                physical: PhysicalView {
                    snapshot: snapshot.id().clone(),
                    scope: PhysicalScope::SnapshotAll,
                },
                profile: RuntimeProfile {
                    java_release: 21,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                load_domain: domain.clone(),
            },
            domains: vec![domain],
            providers: Vec::new(),
        };
        let request = MethodAnalysisRequest {
            environment,
            method,
            stages: AnalysisStage::ALL.to_vec(),
        };
        let analysis = analyze_method_ir(&[snapshot], &request, budget)
            .unwrap_or_else(|error| panic!("{owner} analysis: {error:?}"));
        let ir = analysis.ir();
        assert!(ir.code().is_some(), "{owner} analysis has code");
        assert!(ir.canonical().is_some(), "{owner} normalizes");
        assert!(ir.ssa().is_some(), "{owner} has consistent SSA");
        assert!(ir.frames().is_some(), "{owner} has frames");
        analysis
    }

    fn prove(class: &[u8], owner: &str, name: &str, budget: &mut Budget) -> Option<BodyProof> {
        let analysis = analyze(class, owner, name, budget);
        prove_type_switch_body(analysis.ir(), budget).unwrap()
    }

    /// The frozen `select` body, as `javap -c` states it:
    ///
    /// ```text
    ///  0: aload_0   1: dup   2: invokestatic Objects.requireNonNull   5: pop   6: astore_1
    ///  7: iconst_0  8: istore_2   9: aload_1  10: iload_2  11: invokedynamic typeSwitch
    /// 16: lookupswitch { 0: 36, default: 45 }
    /// 36: aload_1  37: checkcast String  40: astore_3  41: iconst_4  42: goto 46
    /// 45: iconst_m1  46: ireturn
    /// ```
    #[test]
    fn the_real_single_type_arm_method_is_proved_whole() {
        let proof = prove(SINGLES, "Singles", "select", &mut full_budget())
            .expect("real javac --release 21 lowering is proved");
        let [matched] = proof.arms() else {
            panic!("one type arm: {:?}", proof.arms());
        };
        assert_eq!(matched.label, JvmBytes(b"java/lang/String".to_vec()));
        assert_eq!(proof.site.raw_descriptor().0, b"(Ljava/lang/Object;I)I");
        assert_eq!(proof.null_path, NullPath::Throws { check_bci: 2 });
        assert_eq!(proof.selector_slot, 1);
        assert_eq!(proof.selector_store_bci, 6);
        assert_eq!(proof.restart_store_bci, 8);
        assert_eq!(proof.selector_eval_bci, 9);
        assert_eq!(proof.dispatch_bci, 16);
        assert_eq!(matched.checkcast_bci, 37);
        assert_eq!(matched.binding_slot, 3);
        assert_eq!(matched.binding_store_bci, 40);
        assert_eq!(
            (
                matched.result.value,
                matched.result.eval_bci,
                matched.result.exit_bci,
            ),
            (4, 41, Some(42))
        );
        assert_eq!(
            (
                proof.default.value,
                proof.default.eval_bci,
                proof.default.exit_bci,
            ),
            (-1, 45, None)
        );
        assert_ne!(matched.result.value_id, proof.default.value_id);
        assert_eq!(proof.return_bci, 46);
        // Every instruction javap lists, and nothing else.
        assert_eq!(
            proof.owned_bcis,
            [
                0, 1, 2, 5, 6, 7, 8, 9, 10, 11, 16, 36, 37, 40, 41, 42, 45, 46,
            ]
            .into_iter()
            .collect()
        );
    }

    /// The real javac lowering this slice refuses: a guard rewrites the restart local and jumps
    /// back to the site.
    #[test]
    fn guard_lowering_is_refused() {
        assert!(prove(GUARD, "Guard", "select", &mut full_budget()).is_none());
    }

    /// The frozen `case null, String` body, as `javap -c` states it. javac writes no null check:
    /// the head saves the parameter into the selector and reaches the dispatch in eight
    /// instructions, and the key `-1` opens one `int` push and its `goto`.
    ///
    /// ```text
    ///  0: aload_0  1: astore_1  2: iconst_0  3: istore_2  4: aload_1  5: iload_2
    ///  6: invokedynamic typeSwitch  11: lookupswitch { -1: 36, 0: 40, default: 49 }
    /// 36: iconst_2  37: goto 50
    /// 40: aload_1  41: checkcast String  44: astore_3  45: iconst_4  46: goto 50
    /// 49: iconst_m1  50: ireturn
    /// ```
    #[test]
    fn the_real_null_case_body_is_proved_whole() {
        let proof = prove(NULL_CASE, "NullArm", "select", &mut full_budget())
            .expect("real javac --release 21 lowering with `case null` is proved");
        let [matched] = proof.arms() else {
            panic!("one type arm: {:?}", proof.arms());
        };
        assert_eq!(matched.label, JvmBytes(b"java/lang/String".to_vec()));
        assert_eq!(proof.selector_store_bci, 1);
        assert_eq!(proof.restart_store_bci, 3);
        assert_eq!(proof.selector_eval_bci, 4);
        assert_eq!(proof.dispatch_bci, 11);
        assert_eq!(proof.return_bci, 50);
        assert_eq!(
            (
                matched.checkcast_bci,
                matched.binding_store_bci,
                matched.binding_slot,
            ),
            (41, 44, 3)
        );
        let NullPath::Returns(null) = &proof.null_path else {
            panic!("a `case null` arm: {:?}", proof.null_path);
        };
        assert_eq!(
            (null.value, null.eval_bci, null.exit_bci),
            (2, 36, Some(37))
        );
        assert_eq!(
            (
                matched.result.value,
                matched.result.eval_bci,
                matched.result.exit_bci,
            ),
            (4, 45, Some(46))
        );
        assert_eq!(
            (
                proof.default.value,
                proof.default.eval_bci,
                proof.default.exit_bci,
            ),
            (-1, 49, None)
        );
        assert_ne!(null.value_id, matched.result.value_id);
        assert_ne!(null.value_id, proof.default.value_id);
        // Every instruction javap lists, and nothing else.
        assert_eq!(
            proof.owned_bcis,
            [0, 1, 2, 3, 4, 5, 6, 11, 36, 37, 40, 41, 44, 45, 46, 49, 50]
                .into_iter()
                .collect()
        );
    }

    /// Byte-level mutations of the frozen one-arm body, each still a class the engine analyzes: a
    /// restart initialized to `1`, a `checkcast` to a valid class other than the label the
    /// bootstrap proves, a `lookupswitch` whose default shares the matched target, a `typeSwitch`
    /// argument taken from the parameter instead of the saved selector, and a matched arm
    /// reloading the parameter instead of the saved selector.
    #[test]
    fn restart_target_and_dispatch_mutations_are_refused() {
        // `iconst_0; istore_2` (BCI 7–8) becomes `iconst_1; istore_2`.
        let mut restart = SINGLES.to_vec();
        let at = restart
            .windows(2)
            .position(|bytes| bytes == [0x03, 0x3d])
            .expect("one iconst_0 istore_2 pair");
        restart[at] = 0x04;
        assert!(prove(&restart, "Singles", "select", &mut full_budget()).is_none());

        // `checkcast #17` (BCI 37) names `java/lang/Object` (#2) instead of the proved label.
        let mut target = SINGLES.to_vec();
        let at = target
            .windows(3)
            .position(|bytes| bytes == [0xc0, 0x00, 0x11])
            .expect("one checkcast String");
        target[at + 2] = 0x02;
        assert!(prove(&target, "Singles", "select", &mut full_budget()).is_none());

        // The lookupswitch (BCI 16: opcode, three pad bytes, default offset 29, one pair `0: 20`)
        // has its default offset replaced by the matched pair's: both keys close on the type arm
        // and the default is no longer independent.
        let mut dispatch = SINGLES.to_vec();
        let table = [
            0xab, 0, 0, 0, 0, 0, 0, 0x1d, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0x14,
        ];
        let at = dispatch
            .windows(table.len())
            .position(|bytes| bytes == table)
            .expect("one lookupswitch over key 0");
        dispatch[at + 7] = 0x14;
        assert!(prove(&dispatch, "Singles", "select", &mut full_budget()).is_none());

        // `aload_1; iload_2` (BCI 9–10) becomes `aload_0; iload_2`: the site classifies the
        // parameter, not the value the head saved. The frame still types it as an `Object`.
        let mut site_argument = SINGLES.to_vec();
        let at = site_argument
            .windows(2)
            .position(|bytes| bytes == [0x2b, 0x1c])
            .expect("one aload_1 iload_2 pair");
        site_argument[at] = 0x2a;
        assert!(prove(&site_argument, "Singles", "select", &mut full_budget()).is_none());

        // `aload_1; checkcast` (BCI 36–37) becomes `aload_0; checkcast`: the matched arm binds a
        // cast of the parameter, not of the saved selector.
        let mut reload = SINGLES.to_vec();
        let at = reload
            .windows(2)
            .position(|bytes| bytes == [0x2b, 0xc0])
            .expect("one aload_1 checkcast pair");
        reload[at] = 0x2a;
        assert!(prove(&reload, "Singles", "select", &mut full_budget()).is_none());
    }

    /// Budget and cancellation are stops of the proof itself, through the same IR the positive
    /// tests prove.
    #[test]
    fn body_proof_stops_on_cancel_and_exhausted_budget() {
        // Both admitted heads: the null-checked one and the `case null` one.
        for (class, owner, name) in [
            (SINGLES, "Singles", "select"),
            (NULL_CASE, "NullArm", "select"),
        ] {
            let mut budget = full_budget();
            let analysis = analyze(class, owner, name, &mut budget);
            let ir = analysis.ir();
            budget.cancellation_token().cancel();
            assert_eq!(
                prove_type_switch_body(ir, &mut budget),
                Err(StopReason::Cancelled { at: Some(0) })
            );
            let mut exhausted = Budget::new(Limits {
                elapsed_millis: u64::MAX,
                ..Limits::default()
            });
            assert!(matches!(
                prove_type_switch_body(ir, &mut exhausted),
                Err(StopReason::Budget { .. })
            ));
        }
    }
}
