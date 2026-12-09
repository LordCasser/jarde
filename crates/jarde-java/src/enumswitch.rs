//! The dispatch table a compiler's `switch` over an enum reads (P3 2.3, rule `enumswitch@1`).
//!
//! # The shape, exactly as far as the evidence goes
//!
//! For `switch (e) { case A: … }` a compiler does not branch on the enum constant; it builds a
//! synthetic `int[]` table indexed by the constant's ordinal and branches on the element:
//!
//! ```text
//! getstatic S.$SwitchMap$T [I ─ e.ordinal() ─ iaload ─ tableswitch { … }
//! ```
//!
//! What this rule verifies is the **read**: a `getstatic` of a static field whose descriptor is
//! `[I`, indexed by the result of an instance call whose descriptor is `()I` — both facts the decode
//! and the pool of this run state, and neither a guess about what the call is *called*. Its output
//! is that read, written where the value is consumed, which for this shape is the selector of the
//! `switch`.
//!
//! # What it deliberately does not claim, and why
//!
//! It does not write `switch (e)` with `case T.CONST:` labels, because use the two facts that spelling
//! needs are not in this run:
//!
//! * **which enum constants the table's indices stand for** — the enum class's own fields, which are
//!   a class-level fact of *another* class;
//! * **that the entries are the constants' dense index** — the table's contents, written by the
//!   *synthetic* class's own static initializer, again a different class's body.
//!
//! Neither is the field's name: `$SwitchMap$…` is a compiler convention, and a convention is not
//! evidence — the same discipline that keeps `lambda$…` and `access$…` names from deciding their
//! shapes ([`crate::lambda`], [`crate::accessor`]). So what is presented is the table read the
//! bytecode really performs, which selects exactly what the source's `switch` selected, and the run
//! states in its record and its diagnostics that the constant mapping is not claimed rather than
//! inventing labels for it. A read that is *not* this shape is refused and quoted.

use jarde_reader::model::JvmBytes;
use std::collections::{BTreeMap, BTreeSet};

use jarde_jvm::method_ir::{Definition, SsaTable, ValueId};
use serde::Serialize;

use crate::build::stack_operands;
use crate::decode::Operations;
use crate::evidence::Publication;
use crate::facts::{FieldAccess, InvokeKind, Operation};
use crate::pass::{ENUMSWITCH, Precondition, RuleVersion};
use crate::refusal::{Gap, Refusal};

/// The pass answerable for every verdict of this module.
pub(crate) const RULE: RuleVersion = ENUMSWITCH.rule();

/// The table read one body performs, the ones it does not, and the gaps it states in every
/// selection.
///
/// The plan holds the **decisions**: every array read the rule claimed (with the table and the call
/// it names, which the builder writes) and every candidate it refused, with the link that failed.
/// [`Self::materialize`] writes the owning [`EnumSwitchRecord`]s from them after the artifact is
/// committed, one record per charge and only when the request selected `RuleDetails`.
pub(crate) struct Plan {
    claimed: BTreeMap<u32, (TableRead, IndexCall)>,
    /// Why a candidate read was not presented, in BCI order: the internal decision every selection
    /// reports as a gap beside the records only a selected run materializes.
    refusals: Vec<(u32, Refusal)>,
}

pub(crate) use crate::class_unit::sidecars::ClassSourceEnumSwitchCandidate;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EnumSwitchProjectionSource {
    pub(crate) program: crate::build::Program,
    pub(crate) facts: crate::facts::RecoveryFacts,
    pub(crate) declaration: Option<crate::declaration::Declaration>,
    /// The staging request's `RecoveryRequest.declared_types_cause`, so the re-emission repeats
    /// the envelope's declared-types comment line from the same value the commit wrote.
    pub(crate) declared_types_cause: Option<crate::report::DeclaredTypesCause>,
    pub(crate) member: Option<jarde_reader::model::PhysicalMethodId>,
    pub(crate) projection_needles: Vec<String>,
}

/// One enum constant to integer relationship proven from a helper's actual `<clinit>` code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EnumSwitchMapEntry {
    pub(crate) key: i64,
    pub(crate) constant: Vec<u8>,
    pub(crate) constant_field_bci: u32,
    pub(crate) ordinal_bci: u32,
    pub(crate) table_read_bci: u32,
    pub(crate) store_bci: u32,
    pub(crate) handler_ordinal: u32,
    pub(crate) handler_bci: u32,
}

/// Complete fixed-map proof for one helper initializer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EnumSwitchMapProof {
    pub(crate) initializer: Option<jarde_reader::model::PhysicalMethodId>,
    pub(crate) allocation_bci: u32,
    pub(crate) table_write_bci: u32,
    pub(crate) entries: Vec<EnumSwitchMapEntry>,
}

/// One selected enum/table pair in a closed shared helper initializer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EnumSwitchMapRequest {
    pub(crate) table_name: JvmBytes,
    pub(crate) enum_owner: JvmBytes,
    pub(crate) enum_constants: Vec<Vec<u8>>,
    pub(crate) switch_keys: Vec<i64>,
}

/// How `E.<clinit>()` publishes the `$VALUES` array.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum EnumValuesPublication {
    /// JDK 15+: `<clinit>` calls a private static synthetic `$values()` factory.
    Factory(JvmBytes),
    /// Native JDK 8: `<clinit>` allocates and populates `$VALUES` inline before `putstatic`.
    Inline,
}

/// Complete structural summary of `E.<clinit>()` after verifying every constant initialization and
/// `$VALUES` publication.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EnumClinitPlan {
    pub(crate) values_publication: EnumValuesPublication,
    /// Distinct `(target_class, constructor_descriptor)` pairs invoked by constant initializations.
    pub(crate) invoked_constructors: Vec<(JvmBytes, JvmBytes)>,
}

/// One verified step along an enum constructor chain forwarding `(this, name, ordinal)` untouched.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum EnumConstructorStep {
    /// Terminal call `java/lang/Enum.<init>(Ljava/lang/String;I)V` from `E.<init>`.
    SuperEnum,
    /// Delegation `E.<init>(Ljava/lang/String;I...)V` from either `E.<init>` or a direct subclass
    /// `T_k.<init>`.
    DelegatesToEnum(JvmBytes),
}

/// The array factory named by the actual final call in the enum initializer. The caller resolves
/// this symbolic reference against the selected physical enum definition before reading its body.
#[cfg(test)]
pub(crate) fn enum_values_factory_name(
    initializer: &jarde_jvm::method_ir::MethodIr,
    enum_owner: &JvmBytes,
    values_field: &JvmBytes,
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<JvmBytes, String>, crate::stop::StopReason> {
    use jarde_reader::budget::CountedBudgetDimension;

    let Some(code) = initializer.code() else {
        return Ok(Err(
            "the enum <clinit> has no complete Code facts".to_owned()
        ));
    };
    if code.stopped_at.is_some() || code.instructions.len() < 3 {
        return Ok(Err("the enum <clinit> is incomplete".to_owned()));
    }
    crate::stop::charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let ops = Operations::of(code, initializer.constant_pool());
    let tail: Vec<_> = code.instructions[code.instructions.len() - 3..]
        .iter()
        .map(|instruction| {
            crate::stop::poll(budget, Some(instruction.bci))?;
            Ok(ops.get(instruction.bci))
        })
        .collect::<Result<_, crate::stop::StopReason>>()?;
    let array_descriptor = JvmBytes([b"[L".as_slice(), enum_owner.0.as_slice(), b";"].concat());
    let [
        Some(Operation::Invoke(call)),
        Some(Operation::Field {
            access: FieldAccess::Write,
            is_static: true,
            owner,
            name,
            descriptor,
        }),
        Some(Operation::Return),
    ] = tail.as_slice()
    else {
        return Ok(Err(
            "the enum <clinit> has no canonical values-array publication".to_owned(),
        ));
    };
    if call.kind() != InvokeKind::Static
        || call.raw_owner() != enum_owner
        || call.raw_descriptor().0 != [b"()".as_slice(), array_descriptor.0.as_slice()].concat()
        || call.is_interface_reference()
        || owner != enum_owner
        || name != values_field
        || descriptor != &array_descriptor
    {
        return Ok(Err(
            "the enum <clinit> does not call its own values-array factory".to_owned(),
        ));
    }
    Ok(Ok(call.raw_name().clone()))
}

/// Verifies `iconst_N; anewarray E; [dup; iconst_k; getstatic E.C_k; aastore]*` starting at
/// `start_idx` in `code`/`ops`, checking the exact length, raw CP `anewarray` component `E`, and
/// exact `0..N` ordinal-to-constant placement.
fn verify_values_array_population(
    code: &jarde_reader::classfile::MethodCodeFacts,
    constant_pool: &[jarde_reader::classfile::CpEntryFacts],
    ops: &[Operation],
    start_idx: usize,
    enum_owner: &JvmBytes,
    enum_constants: &[Vec<u8>],
) -> bool {
    use crate::facts::ConstantValue;

    let population_len = enum_constants.len().saturating_mul(4).saturating_add(2);
    let Some(slice) = ops.get(start_idx..start_idx.saturating_add(population_len)) else {
        return false;
    };
    let anewarray_idx = start_idx + 1;
    let component = code
        .instructions
        .get(anewarray_idx)
        .and_then(|instruction| {
            if instruction.opcode != 0xbd {
                return None;
            }
            let index = code
                .operands()
                .get(anewarray_idx)
                .and_then(|operand| operand.constant_pool_index)
                .or(instruction.constant_pool_index)?;
            match &jarde_reader::classfile::cp_entry(constant_pool, index)
                .ok()?
                .kind
            {
                jarde_reader::classfile::CpEntryKind::Class { name, .. } => Some(name),
                _ => None,
            }
        });
    if !matches!(
        slice.first(),
        Some(Operation::Push(ConstantValue::Int(length)))
            if *length == i64::try_from(enum_constants.len()).unwrap_or(i64::MAX)
    ) || !matches!(
        slice.get(1),
        Some(Operation::NewArray {
            element: crate::ast::Type::Reference(_),
            dimensions: 1,
            total_dimensions: 1,
        })
    ) || component != Some(enum_owner)
    {
        return false;
    }
    let descriptor = JvmBytes(enum_descriptor(enum_owner));
    for (index, constant) in enum_constants.iter().enumerate() {
        let start = 2 + index * 4;
        if !matches!(
            &slice[start..start + 4],
            [
                Operation::Duplicate,
                Operation::Push(ConstantValue::Int(ordinal)),
                Operation::Field {
                    access: FieldAccess::Read,
                    is_static: true,
                    owner,
                    name,
                    descriptor: field_descriptor,
                },
                Operation::ArrayStore { element: None },
            ] if *ordinal == i64::try_from(index).unwrap_or(i64::MAX)
                && owner == enum_owner
                && name.0.as_slice() == constant
                && field_descriptor == &descriptor
        ) {
            return false;
        }
    }
    true
}

fn resolved_ssa_value(ssa: &SsaTable, mut value: ValueId) -> ValueId {
    for _ in 0..64 {
        match ssa.value(value).replaced_by() {
            Some(next) => value = next,
            None => break,
        }
    }
    value
}

fn enum_straight_line_operations(
    ir: &jarde_jvm::method_ir::MethodIr,
    label: &str,
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<Vec<Operation>, String>, crate::stop::StopReason> {
    use jarde_reader::budget::CountedBudgetDimension;

    let Some(code) = ir.code() else {
        return Ok(Err(format!("the enum {label} has no complete Code facts")));
    };
    let Some(cfg) = ir.canonical() else {
        return Ok(Err(format!("the enum {label} has no canonical CFG")));
    };
    if code.stopped_at.is_some()
        || code.instructions.is_empty()
        || !code.exception_handlers.is_empty()
        || !cfg.completeness().is_complete()
        || !cfg.unreachable().is_empty()
        || cfg.blocks().len() != 1
        || cfg.blocks().iter().any(|block| block.id().is_clone())
        || ir.ssa().is_none()
    {
        return Ok(Err(format!(
            "the enum {label} is not one complete straight-line body"
        )));
    }
    crate::stop::charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let ops = Operations::of(code, ir.constant_pool());
    let mut actual = Vec::with_capacity(code.instructions.len());
    for instruction in &code.instructions {
        crate::stop::poll(budget, Some(instruction.bci))?;
        let Some(op) = ops.get(instruction.bci) else {
            return Ok(Err(format!(
                "the enum {label} has an undecoded instruction"
            )));
        };
        actual.push(op.clone());
    }
    Ok(Ok(actual))
}

/// Proves that `E.<clinit>()` assigns each enum constant `C_k` once to a distinct fresh allocation
/// `new T_k; dup; ldc "<C_k>"; iconst_k; ...args...; invokespecial T_k.<init>(String,I,...)V; putstatic E.C_k`
/// and ends with either a JDK 15+ `$values()` factory call or a native JDK 8 inline `$VALUES`
/// array construction + `putstatic E.$VALUES; return`.
pub(crate) fn extract_enum_clinit_plan(
    initializer: &jarde_jvm::method_ir::MethodIr,
    enum_owner: &JvmBytes,
    enum_constants: &[Vec<u8>],
    values_field: &JvmBytes,
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<EnumClinitPlan, String>, crate::stop::StopReason> {
    use crate::facts::ConstantValue;

    let shape = |reason: &str| Ok(Err(reason.to_owned()));
    if enum_constants.is_empty()
        || enum_constants.iter().collect::<BTreeSet<_>>().len() != enum_constants.len()
    {
        return shape("the enum has no unique constant list for <clinit> proof");
    }
    let actual = match enum_straight_line_operations(initializer, "<clinit>", budget)? {
        Ok(ops) => ops,
        Err(reason) => return Ok(Err(reason)),
    };
    let code = initializer.code().expect("checked in straight-line helper");
    let ssa = initializer.ssa().expect("checked in straight-line helper");
    let Some(ssa_block) = ssa.blocks().first() else {
        return shape("the enum <clinit> has no SSA block");
    };
    let ssa_insts = ssa_block.instructions();
    if ssa_insts.len() != code.instructions.len()
        || ssa_insts
            .iter()
            .zip(&code.instructions)
            .any(|(ssa_inst, fact)| ssa_inst.bci() != fact.bci)
    {
        return shape("the enum <clinit> SSA block does not match its instruction sequence");
    }
    let ops_by_bci = Operations::of(code, initializer.constant_pool());

    let descriptor = JvmBytes(enum_descriptor(enum_owner));
    let array_descriptor = JvmBytes([b"[L".as_slice(), enum_owner.0.as_slice(), b";"].concat());
    let expected_values_descriptor =
        JvmBytes([b"()[L".as_slice(), enum_owner.0.as_slice(), b";"].concat());

    // Identify either the JDK 15+ `$values()` factory tail or the native JDK 8 inline `$VALUES`
    // array publication tail.
    let inline_tail_len = enum_constants.len().saturating_mul(4).saturating_add(4);
    let (tail_start, values_publication) = if actual.len() >= 3
        && let [
            Operation::Invoke(call),
            Operation::Field {
                access: FieldAccess::Write,
                is_static: true,
                owner,
                name,
                descriptor: field_descriptor,
            },
            Operation::Return,
        ] = &actual[actual.len() - 3..]
        && call.kind() == InvokeKind::Static
        && call.raw_owner() == enum_owner
        && call.raw_descriptor() == &expected_values_descriptor
        && !call.is_interface_reference()
        && owner == enum_owner
        && name == values_field
        && field_descriptor == &array_descriptor
    {
        (
            actual.len() - 3,
            EnumValuesPublication::Factory(call.raw_name().clone()),
        )
    } else if actual.len() >= inline_tail_len
        && matches!(
            &actual[actual.len() - 2..],
            [
                Operation::Field {
                    access: FieldAccess::Write,
                    is_static: true,
                    owner,
                    name,
                    descriptor: field_descriptor,
                },
                Operation::Return,
            ] if owner == enum_owner
                && name == values_field
                && field_descriptor == &array_descriptor
        )
        && verify_values_array_population(
            code,
            initializer.constant_pool(),
            &actual,
            actual.len() - inline_tail_len,
            enum_owner,
            enum_constants,
        )
    {
        (
            actual.len() - inline_tail_len,
            EnumValuesPublication::Inline,
        )
    } else {
        return shape(
            "the enum <clinit> does not end with a canonical factory or inline values-array publication and return",
        );
    };

    // Every instruction before `tail_start` must be part of the `N` constant initializations,
    // with zero reads/writes of `$VALUES` and no `putstatic` outside the `N` constant assignments.
    let mut putstatic_indices = Vec::with_capacity(enum_constants.len());
    for (idx, op) in actual[..tail_start].iter().enumerate() {
        crate::stop::poll(budget, Some(code.instructions[idx].bci))?;
        if let Operation::Field {
            access,
            is_static: true,
            owner,
            name,
            descriptor: field_descriptor,
        } = op
        {
            if owner == enum_owner && name == values_field {
                return shape(
                    "the enum <clinit> accesses $VALUES outside its canonical publication tail",
                );
            }
            if *access == FieldAccess::Write {
                if owner != enum_owner || field_descriptor != &descriptor {
                    return shape(
                        "the enum <clinit> writes a static field outside the declared enum constants",
                    );
                }
                putstatic_indices.push((idx, name.0.as_slice()));
            }
        }
    }
    if putstatic_indices.len() != enum_constants.len()
        || putstatic_indices
            .last()
            .is_none_or(|(last_idx, _)| *last_idx + 1 != tail_start)
    {
        return shape(
            "the enum <clinit> does not assign each declared enum constant exactly once before publishing $VALUES",
        );
    }

    let mut ordinals = BTreeSet::new();
    let mut invoked_set: BTreeSet<(Vec<u8>, Vec<u8>)> = BTreeSet::new();
    let mut slice_start = 0usize;
    for (index, (constant, &(put_idx, put_name))) in
        enum_constants.iter().zip(&putstatic_indices).enumerate()
    {
        if put_name != constant.as_slice() {
            return shape(
                "the enum <clinit> constant assignments do not match the declared enum constants in order",
            );
        }
        let Some(name_unicode) = JvmBytes(constant.clone()).to_unicode() else {
            return shape("an enum constant field name has no Unicode constructor name");
        };
        let expected_name = jarde_reader::model::JvmString::from_unicode(&name_unicode);
        let expected_ordinal = i64::try_from(index).unwrap_or(i64::MAX);

        if put_idx < slice_start + 5 {
            return shape(
                "the enum <clinit> constant is not initialized by a fresh allocation and constructor call",
            );
        }
        let Operation::Allocate { ty: target_class } = &actual[slice_start] else {
            return shape(
                "the enum <clinit> constant initialization does not start with a fresh allocation",
            );
        };
        let alloc_bci = code.instructions[slice_start].bci;
        let dup_idx = slice_start + 1;
        let dup_inst = &ssa_insts[dup_idx];
        let dup_bci = dup_inst.bci();
        if actual[dup_idx] != Operation::Duplicate || dup_inst.opcode() != 0x59 {
            return shape(
                "the enum <clinit> constant allocation is not immediately followed by `dup`",
            );
        }
        let dup_operands = stack_operands(dup_inst);
        if dup_operands.len() != 1
            || !matches!(
                ssa.value(resolved_ssa_value(ssa, dup_operands[0].1)).def(),
                Definition::Instruction { bci, .. } if *bci == alloc_bci
            )
        {
            return shape(
                "the enum <clinit> constant `dup` does not duplicate its fresh allocation",
            );
        }

        let call_idx = put_idx - 1;
        let Operation::Invoke(call) = &actual[call_idx] else {
            return shape(
                "the enum <clinit> constant `putstatic` is not immediately preceded by its constructor call",
            );
        };
        if call.kind() != InvokeKind::Special
            || call.is_interface_reference()
            || call.raw_owner() != target_class
            || call.raw_name().0 != b"<init>"
            || !call.raw_descriptor().0.starts_with(b"(Ljava/lang/String;I")
            || !call.raw_descriptor().0.ends_with(b")V")
        {
            return shape(
                "the enum <clinit> constant constructor call does not invoke `<init>(Ljava/lang/String;I...)V` on the allocated class",
            );
        }

        let call_inst = &ssa_insts[call_idx];
        let call_bci = call_inst.bci();
        let call_operands = stack_operands(call_inst);
        if call_operands.len() < 3 {
            return shape(
                "the enum <clinit> constant constructor call lacks receiver, name, and ordinal operands",
            );
        }
        let receiver_def = ssa.value(resolved_ssa_value(ssa, call_operands[0].1)).def();
        if !matches!(
            receiver_def,
            Definition::Instruction { bci, .. } if *bci == dup_bci || *bci == alloc_bci
        ) {
            return shape(
                "the enum <clinit> constant constructor receiver does not come from its fresh allocation",
            );
        }
        let name_def = ssa.value(resolved_ssa_value(ssa, call_operands[1].1)).def();
        let Definition::Instruction { bci: name_bci, .. } = name_def else {
            return shape(
                "the enum <clinit> constant constructor name argument is not a string literal",
            );
        };
        if *name_bci <= dup_bci
            || *name_bci >= call_bci
            || !matches!(
                ops_by_bci.get(*name_bci),
                Some(Operation::Push(ConstantValue::String(constructor_name)))
                    if constructor_name == &expected_name
            )
        {
            return shape(
                "the enum <clinit> constant constructor name does not match its constant field",
            );
        }
        let ord_def = ssa.value(resolved_ssa_value(ssa, call_operands[2].1)).def();
        let Definition::Instruction { bci: ord_bci, .. } = ord_def else {
            return shape(
                "the enum <clinit> constant constructor ordinal argument is not an int literal",
            );
        };
        if *ord_bci <= dup_bci
            || *ord_bci >= call_bci
            || !matches!(
                ops_by_bci.get(*ord_bci),
                Some(Operation::Push(ConstantValue::Int(ordinal)))
                    if *ordinal == expected_ordinal
            )
            || !ordinals.insert(expected_ordinal)
        {
            return shape(
                "the enum <clinit> constant lacks a unique sequential runtime ordinal passed directly to its constructor",
            );
        }

        let put_inst = &ssa_insts[put_idx];
        let put_operands = stack_operands(put_inst);
        if put_operands.len() != 1
            || !matches!(
                ssa.value(resolved_ssa_value(ssa, put_operands[0].1)).def(),
                Definition::Instruction { bci, .. }
                    if *bci == dup_bci || *bci == alloc_bci || *bci == call_bci
            )
        {
            return shape(
                "the enum <clinit> constant `putstatic` does not store the freshly constructed instance",
            );
        }

        invoked_set.insert((target_class.0.clone(), call.raw_descriptor().0.clone()));
        slice_start = put_idx + 1;
    }

    Ok(Ok(EnumClinitPlan {
        values_publication,
        invoked_constructors: invoked_set
            .into_iter()
            .map(|(owner, desc)| (JvmBytes(owner), JvmBytes(desc)))
            .collect(),
    }))
}

/// Proves that one constructor (`E.<init>` or direct subclass `T_k.<init>`) unconditionally
/// forwards its entry slots `(0, 1, 2)` untouched to `java/lang/Enum.<init>(String,I)V` (only for
/// `E`) or delegates untouched to `E.<init>(String,I,...)V`, without accessing `$VALUES` or writing
/// any enum constant field.
pub(crate) fn prove_enum_constructor_step(
    constructor: &jarde_jvm::method_ir::MethodIr,
    ctor_owner: &JvmBytes,
    enum_owner: &JvmBytes,
    enum_constants: &[Vec<u8>],
    values_field: &JvmBytes,
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<EnumConstructorStep, String>, crate::stop::StopReason> {
    use jarde_reader::budget::CountedBudgetDimension;

    let shape = |reason: &str| Ok(Err(reason.to_owned()));
    let Some(code) = constructor.code() else {
        return shape("the enum constructor has no complete Code facts");
    };
    if code.stopped_at.is_some() || code.instructions.is_empty() {
        return shape("the enum constructor has incomplete Code facts");
    }
    let Some(cfg) = constructor.canonical() else {
        return shape("the enum constructor has no canonical CFG");
    };
    if !cfg.completeness().is_complete() || cfg.blocks().is_empty() {
        return shape("the enum constructor CFG is incomplete");
    }
    let entry_block_id = cfg.blocks()[0].id();
    if entry_block_id.bci() != 0 || entry_block_id.is_clone() {
        return shape("the enum constructor does not begin at a canonical entry block");
    }
    let Some(ssa) = constructor.ssa() else {
        return shape("the enum constructor has no SSA table");
    };
    let Some(entry_ssa) = ssa.block(entry_block_id) else {
        return shape("the enum constructor entry block is absent from SSA");
    };
    crate::stop::charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
        None,
    )?;
    let ops = Operations::of(code, constructor.constant_pool());
    let enum_desc = enum_descriptor(enum_owner);
    let mut target_init_calls = Vec::new();
    for instruction in &code.instructions {
        crate::stop::poll(budget, Some(instruction.bci))?;
        let Some(op) = ops.get(instruction.bci) else {
            return shape("the enum constructor contains an undecoded instruction");
        };
        match op {
            Operation::Field {
                access,
                is_static: true,
                owner,
                name,
                descriptor,
            } => {
                if owner == enum_owner && name == values_field {
                    return shape("the enum constructor accesses $VALUES");
                }
                if *access == FieldAccess::Write
                    && owner == enum_owner
                    && descriptor.0 == enum_desc
                    && enum_constants
                        .iter()
                        .any(|constant| constant.as_slice() == name.0.as_slice())
                {
                    return shape("the enum constructor mutates an enum constant field");
                }
            }
            Operation::Invoke(call)
                if call.kind() == InvokeKind::Special
                    && call.raw_name().0 == b"<init>"
                    && (call.raw_owner().0 == b"java/lang/Enum"
                        || call.raw_owner() == enum_owner) =>
            {
                target_init_calls.push((instruction.bci, call));
            }
            _ => {}
        }
    }
    let [(call_bci, call)] = target_init_calls.as_slice() else {
        return shape(
            "the enum constructor does not contain exactly one super/this enum constructor invocation",
        );
    };
    let call_bci = *call_bci;
    if code
        .exception_handlers
        .iter()
        .any(|handler| handler.start_bci <= call_bci)
    {
        return shape(
            "the enum constructor protects its super/this constructor call with an exception handler",
        );
    }
    let Some(call_ssa_inst) = entry_ssa
        .instructions()
        .iter()
        .find(|inst| inst.bci() == call_bci)
    else {
        return shape(
            "the enum constructor does not execute its super/this call unconditionally in its entry block",
        );
    };
    let entry_slot = |slot: u16| {
        entry_ssa
            .entry()
            .iter()
            .find_map(|(s, v)| (*s == jarde_jvm::method_ir::Slot::Local(slot)).then_some(*v))
    };
    let (Some(entry_0), Some(entry_1), Some(entry_2)) =
        (entry_slot(0), entry_slot(1), entry_slot(2))
    else {
        return shape("the enum constructor entry block lacks slots (0, 1, 2)");
    };
    let call_operands = stack_operands(call_ssa_inst);
    if call_operands.len() < 3 {
        return shape("the enum constructor delegation passes fewer than 3 arguments");
    }
    let is_untouched_entry_load =
        |operand: ValueId, expected_slot: u16, expected_entry: ValueId| {
            let resolved = resolved_ssa_value(ssa, operand);
            let Definition::Instruction { block, bci } = ssa.value(resolved).def() else {
                return false;
            };
            if block != entry_block_id {
                return false;
            }
            if !matches!(ops.get(*bci), Some(Operation::Load { slot }) if *slot == expected_slot) {
                return false;
            }
            entry_ssa
                .instructions()
                .iter()
                .find(|inst| inst.bci() == *bci)
                .and_then(|inst| {
                    inst.reads().iter().find_map(|(s, v)| {
                        (*s == jarde_jvm::method_ir::Slot::Local(expected_slot)).then_some(*v)
                    })
                })
                .is_some_and(|read_val| resolved_ssa_value(ssa, read_val) == expected_entry)
        };
    if !is_untouched_entry_load(call_operands[0].1, 0, entry_0)
        || !is_untouched_entry_load(call_operands[1].1, 1, entry_1)
        || !is_untouched_entry_load(call_operands[2].1, 2, entry_2)
    {
        return shape(
            "the enum constructor does not forward entry slots (0, 1, 2) untouched to its super/this constructor",
        );
    }
    if call.is_interface_reference() {
        return shape("the enum constructor delegation uses an interface method reference");
    }
    if ctor_owner == enum_owner && call.raw_owner().0 == b"java/lang/Enum" {
        if call.raw_descriptor().0 != b"(Ljava/lang/String;I)V" || call_operands.len() != 3 {
            return shape(
                "the enum constructor does not forward its exact name and ordinal to java/lang/Enum",
            );
        }
        return Ok(Ok(EnumConstructorStep::SuperEnum));
    }
    if call.raw_owner() == enum_owner
        && call.raw_descriptor().0.starts_with(b"(Ljava/lang/String;I")
        && call.raw_descriptor().0.ends_with(b")V")
    {
        return Ok(Ok(EnumConstructorStep::DelegatesToEnum(
            call.raw_descriptor().clone(),
        )));
    }
    shape("the enum constructor does not delegate to its declaring enum or java/lang/Enum")
}

/// Proves the `$values()` factory (when `Some`, JDK 15+) and public `values()` clone method on `E`.
pub(crate) fn prove_enum_values_bodies(
    values_factory: Option<&jarde_jvm::method_ir::MethodIr>,
    values_method: &jarde_jvm::method_ir::MethodIr,
    enum_owner: &JvmBytes,
    enum_constants: &[Vec<u8>],
    values_field: &JvmBytes,
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<(), String>, crate::stop::StopReason> {
    let shape = |reason: &str| Ok(Err(reason.to_owned()));
    let Some(values_declaration) = values_method.declaration() else {
        return shape("the enum public values() has no physical declaration");
    };
    let expected_values_descriptor =
        JvmBytes([b"()[L".as_slice(), enum_owner.0.as_slice(), b";"].concat());
    let array_descriptor = JvmBytes([b"[L".as_slice(), enum_owner.0.as_slice(), b";"].concat());
    if values_declaration.class_name().0 != enum_owner.0.as_slice()
        || values_declaration.name().0 != b"values"
        || values_declaration.descriptor().0 != expected_values_descriptor.0.as_slice()
    {
        return shape("the enum values-array bodies have mismatched physical declarations");
    }

    if let Some(factory) = values_factory {
        let Some(factory_declaration) = factory.declaration() else {
            return shape("the enum values-array factory has no physical declaration");
        };
        if factory_declaration.class_name().0 != enum_owner.0.as_slice()
            || factory_declaration.descriptor().0 != expected_values_descriptor.0.as_slice()
        {
            return shape("the enum values-array bodies have mismatched physical declarations");
        }
        let factory_ops =
            match enum_straight_line_operations(factory, "values-array factory", budget)? {
                Ok(ops) => ops,
                Err(reason) => return Ok(Err(reason)),
            };
        let factory_code = factory.code().expect("checked in straight-line helper");
        if factory_ops.len() != enum_constants.len().saturating_mul(4).saturating_add(3)
            || !verify_values_array_population(
                factory_code,
                factory.constant_pool(),
                &factory_ops,
                0,
                enum_owner,
                enum_constants,
            )
            || !matches!(factory_ops.last(), Some(Operation::Return))
        {
            return shape(
                "the enum values-array factory does not allocate and return one exact-length enum array",
            );
        }
    }

    let values_ops = match enum_straight_line_operations(values_method, "public values()", budget)?
    {
        Ok(ops) => ops,
        Err(reason) => return Ok(Err(reason)),
    };
    if !matches!(
        values_ops.as_slice(),
        [
            Operation::Field {
                access: FieldAccess::Read,
                is_static: true,
                owner,
                name,
                descriptor: field_descriptor,
            },
            Operation::Invoke(call),
            Operation::CheckCast { ty },
            Operation::Return,
        ] if owner == enum_owner
            && name == values_field
            && field_descriptor == &array_descriptor
            && call.kind() == InvokeKind::Virtual
            && call.raw_owner() == &array_descriptor
            && call.raw_name().0 == b"clone"
            && call.raw_descriptor().0 == b"()Ljava/lang/Object;"
            && !call.is_interface_reference()
            && ty == &array_descriptor
    ) {
        return shape(
            "the enum public values() does not only clone and return the published array",
        );
    }
    Ok(Ok(()))
}

/// Proves that every declared enum constant is backed by a distinct object with a distinct
/// ordinal, and that the enum constructor chain forwards its name and ordinal to `java/lang/Enum`.
#[cfg(test)]
pub(crate) fn prove_enum_constant_ordinals(
    initializer: &jarde_jvm::method_ir::MethodIr,
    constructors: &[(&JvmBytes, &jarde_jvm::method_ir::MethodIr)],
    values_bodies: (
        Option<&jarde_jvm::method_ir::MethodIr>,
        &jarde_jvm::method_ir::MethodIr,
    ),
    enum_owner: &JvmBytes,
    enum_constants: &[Vec<u8>],
    values_field: &JvmBytes,
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<(), String>, crate::stop::StopReason> {
    let plan = match extract_enum_clinit_plan(
        initializer,
        enum_owner,
        enum_constants,
        values_field,
        budget,
    )? {
        Ok(plan) => plan,
        Err(reason) => return Ok(Err(reason)),
    };
    let (values_factory, values_method) = values_bodies;
    match (&plan.values_publication, values_factory) {
        (EnumValuesPublication::Factory(expected_name), Some(factory)) => {
            let Some(decl) = factory.declaration() else {
                return Ok(Err(
                    "the enum values-array factory has no physical declaration".to_owned(),
                ));
            };
            if decl.name() != expected_name {
                return Ok(Err(
                    "the enum values-array factory name does not match <clinit>".to_owned(),
                ));
            }
        }
        (EnumValuesPublication::Factory(_), None) => {
            return Ok(Err(
                "the enum <clinit> calls a values-array factory but none was supplied".to_owned(),
            ));
        }
        (EnumValuesPublication::Inline, Some(_)) => {
            return Ok(Err(
                "the enum <clinit> publishes $VALUES inline without a values-array factory"
                    .to_owned(),
            ));
        }
        (EnumValuesPublication::Inline, None) => {}
    }
    if let Err(reason) = prove_enum_values_bodies(
        values_factory,
        values_method,
        enum_owner,
        enum_constants,
        values_field,
        budget,
    )? {
        return Ok(Err(reason));
    }

    let mut ctor_map: BTreeMap<(Vec<u8>, Vec<u8>), &jarde_jvm::method_ir::MethodIr> =
        BTreeMap::new();
    for &(owner, ctor_ir) in constructors {
        let Some(decl) = ctor_ir.declaration() else {
            return Ok(Err(
                "an enum constructor has no physical declaration".to_owned()
            ));
        };
        if decl.class_name() != owner || decl.name().0 != b"<init>" {
            return Ok(Err(
                "an enum constructor has a mismatched physical declaration".to_owned(),
            ));
        }
        ctor_map.insert((owner.0.clone(), decl.descriptor().0.clone()), ctor_ir);
    }
    let mut proved: BTreeSet<(Vec<u8>, Vec<u8>)> = BTreeSet::new();
    for (start_owner, start_desc) in &plan.invoked_constructors {
        let mut chain_seen: BTreeSet<(Vec<u8>, Vec<u8>)> = BTreeSet::new();
        let mut cur_owner = start_owner.clone();
        let mut cur_desc = start_desc.clone();
        loop {
            let key = (cur_owner.0.clone(), cur_desc.0.clone());
            if proved.contains(&key) {
                proved.extend(chain_seen);
                break;
            }
            if !chain_seen.insert(key.clone()) || chain_seen.len() > 16 {
                return Ok(Err(
                    "enum constructor delegation chain is cyclic or exceeds depth bound".to_owned(),
                ));
            }
            let Some(&ctor_ir) = ctor_map.get(&key) else {
                return Ok(Err(
                    "the enum constructor invoked by <clinit> was not provided".to_owned(),
                ));
            };
            match prove_enum_constructor_step(
                ctor_ir,
                &cur_owner,
                enum_owner,
                enum_constants,
                values_field,
                budget,
            )? {
                Ok(EnumConstructorStep::SuperEnum) => {
                    proved.extend(chain_seen);
                    break;
                }
                Ok(EnumConstructorStep::DelegatesToEnum(next_desc)) => {
                    cur_owner = enum_owner.clone();
                    cur_desc = next_desc;
                }
                Err(reason) => return Ok(Err(reason)),
            }
        }
    }
    Ok(Ok(()))
}

/// Proves the complete javac-style table initializer from this method's decoded code, CFG and SSA.
///
/// The accepted bytecode has one `values().length` allocation assigned once to the selected table,
/// followed by one independently `NoSuchFieldError`-guarded array write for each used switch key.
/// Every instruction and both continuations of every handler must be accounted for. The field and
/// call owners are supplied from the selected physical class facts; this function does not consult
/// helper names or enum declaration order to create a mapping.
pub(crate) fn prove_enum_switch_map_initializer(
    ir: &jarde_jvm::method_ir::MethodIr,
    helper_owner: &[u8],
    table_name: &[u8],
    enum_owner: &JvmBytes,
    enum_constants: &[Vec<u8>],
    switch_keys: &[i64],
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<EnumSwitchMapProof, String>, crate::stop::StopReason> {
    let request = EnumSwitchMapRequest {
        table_name: JvmBytes(table_name.to_owned()),
        enum_owner: enum_owner.to_owned(),
        enum_constants: enum_constants.to_vec(),
        switch_keys: switch_keys.to_vec(),
    };
    match prove_enum_switch_map_initializer_group(ir, helper_owner, &[request], budget)? {
        Ok(mut proofs) if proofs.len() == 1 => Ok(Ok(proofs.remove(0))),
        Ok(_) => Ok(Err(
            "the helper proof did not return exactly one map".to_owned()
        )),
        Err(reason) => Ok(Err(reason)),
    }
}

/// Proves every selected enum table in one shared javac helper `<clinit>` with one complete scan.
/// Any helper field or operation outside the closed request set is refused.
pub(crate) fn prove_enum_switch_map_initializer_group(
    ir: &jarde_jvm::method_ir::MethodIr,
    helper_owner: &[u8],
    requests: &[EnumSwitchMapRequest],
    budget: &mut jarde_reader::budget::Budget,
) -> Result<Result<Vec<EnumSwitchMapProof>, String>, crate::stop::StopReason> {
    use jarde_reader::budget::CountedBudgetDimension;

    let Some(code) = ir.code() else {
        return Ok(Err(
            "the helper `<clinit>` has no complete Code facts".to_owned()
        ));
    };
    let Some(cfg) = ir.canonical() else {
        return Ok(Err("the helper `<clinit>` has no canonical CFG".to_owned()));
    };
    let Some(ssa) = ir.ssa() else {
        return Ok(Err("the helper `<clinit>` has no SSA table".to_owned()));
    };
    if requests.is_empty()
        || code.stopped_at.is_some()
        || code.instructions.is_empty()
        || code.instructions.len() > usize::from(u16::MAX)
        || !cfg.completeness().is_complete()
        || !cfg.unreachable().is_empty()
        || cfg.blocks().iter().any(|block| block.id().is_clone())
    {
        return Ok(Err(
            "the shared helper `<clinit>` is incomplete or has no selected tables".to_owned(),
        ));
    }
    let mut request_by_table = BTreeMap::new();
    for request in requests {
        if request.table_name.0.is_empty()
            || request.enum_owner.0.is_empty()
            || request.enum_constants.is_empty()
            || request.switch_keys.is_empty()
            || request_by_table
                .insert(request.table_name.0.clone(), request)
                .is_some()
        {
            return Ok(Err(
                "the shared helper proof has duplicate or incomplete selected tables".to_owned(),
            ));
        }
    }
    let operations = Operations::of(code, ir.constant_pool());
    let by_bci: BTreeMap<u32, &jarde_reader::classfile::InstructionFact> = code
        .instructions
        .iter()
        .map(|instruction| (instruction.bci, instruction))
        .collect();
    let operation_at = |bci| operations.get(bci);
    let shape = |message: &str| Ok(Err(message.to_owned()));
    crate::stop::charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(code.instructions.len()).unwrap_or(u64::MAX),
        None,
    )?;

    let mut table_writes: BTreeMap<Vec<u8>, u32> = BTreeMap::new();
    let mut table_reads: BTreeMap<Vec<u8>, Vec<u32>> = BTreeMap::new();
    let mut enum_field_reads = Vec::new();
    let mut values_calls: BTreeMap<&[u8], Vec<u32>> = BTreeMap::new();
    let mut ordinal_calls: BTreeMap<&[u8], Vec<u32>> = BTreeMap::new();
    let mut arrays = Vec::new();
    let mut lengths = Vec::new();
    let mut stores = Vec::new();
    let mut transfers = Vec::new();
    let mut local_stores = Vec::new();
    let mut returns = Vec::new();
    let mut used_pushes = BTreeSet::new();
    for instruction in &code.instructions {
        crate::stop::poll(budget, Some(instruction.bci))?;
        let Some(operation) = operation_at(instruction.bci) else {
            return shape("the shared helper `<clinit>` contains an undecoded instruction");
        };
        match operation {
            Operation::Field {
                access: FieldAccess::Write,
                is_static: true,
                owner,
                name,
                descriptor,
            } if owner.0.as_slice() == helper_owner && descriptor.0.as_slice() == b"[I" => {
                let Some(request) = request_by_table.get(&name.0) else {
                    return shape("the shared helper `<clinit>` writes an unselected int[] table");
                };
                if table_writes
                    .insert(request.table_name.0.clone(), instruction.bci)
                    .is_some()
                {
                    return shape("the shared helper writes a selected table more than once");
                }
            }
            Operation::Field {
                access: FieldAccess::Read,
                is_static: true,
                owner,
                name,
                descriptor,
            } if owner.0.as_slice() == helper_owner && descriptor.0.as_slice() == b"[I" => {
                if !request_by_table.contains_key(&name.0) {
                    return shape("the shared helper `<clinit>` reads an unselected int[] table");
                }
                table_reads
                    .entry(name.0.clone())
                    .or_default()
                    .push(instruction.bci);
            }
            Operation::Field {
                access: FieldAccess::Read,
                is_static: true,
                owner,
                name,
                descriptor,
            } => {
                let Some(request) = requests.iter().find(|request| owner == &request.enum_owner)
                else {
                    return shape("the shared helper `<clinit>` reads an unrelated field");
                };
                if descriptor.0.as_slice() != enum_descriptor(&request.enum_owner).as_slice()
                    || !request
                        .enum_constants
                        .iter()
                        .any(|constant| constant == name.0.as_slice())
                {
                    return shape("the shared helper `<clinit>` reads an unproved enum field");
                }
                enum_field_reads.push((
                    instruction.bci,
                    owner.0.clone(),
                    name.0.as_slice().to_vec(),
                ));
            }
            Operation::Field { .. } => {
                return shape("the shared helper `<clinit>` writes or reads an unrelated field");
            }
            Operation::Invoke(target)
                if target.kind() == crate::facts::InvokeKind::Static
                    && target.raw_name().0 == b"values"
                    && requests.iter().any(|request| {
                        target.raw_owner() == &request.enum_owner
                            && target.raw_descriptor().0
                                == [b"()[L".as_slice(), request.enum_owner.0.as_slice(), b";"]
                                    .concat()
                    }) =>
            {
                values_calls
                    .entry(target.raw_owner().0.as_slice())
                    .or_default()
                    .push(instruction.bci);
            }
            Operation::Invoke(target)
                if target.kind() == crate::facts::InvokeKind::Virtual
                    && target.raw_name().0 == b"ordinal"
                    && target.raw_descriptor().0 == b"()I"
                    && requests
                        .iter()
                        .any(|request| target.raw_owner() == &request.enum_owner) =>
            {
                ordinal_calls
                    .entry(target.raw_owner().0.as_slice())
                    .or_default()
                    .push(instruction.bci);
            }
            Operation::Invoke(_) => {
                return shape("the shared helper `<clinit>` invokes an unrelated method");
            }
            Operation::NewArray {
                element: crate::ast::Type::Int,
                dimensions: 1,
                total_dimensions: 1,
            } => arrays.push(instruction.bci),
            Operation::NewArray { .. } => {
                return shape("the shared helper `<clinit>` allocates an array other than int[]");
            }
            Operation::ArrayLength => lengths.push(instruction.bci),
            Operation::ArrayStore {
                element: Some(crate::ast::Type::Int),
            } => stores.push(instruction.bci),
            Operation::ArrayStore { .. } => {
                return shape("the shared helper `<clinit>` performs a non-int array write");
            }
            Operation::Transfer => transfers.push(instruction.bci),
            Operation::Store { .. } => local_stores.push(instruction.bci),
            Operation::Return => returns.push(instruction.bci),
            Operation::Push(crate::facts::ConstantValue::Int(_)) => {
                used_pushes.insert(instruction.bci);
            }
            Operation::Push(_) => {
                return shape("the shared helper `<clinit>` pushes a non-integer constant");
            }
            Operation::Other
            | Operation::Load { .. }
            | Operation::Arithmetic { .. }
            | Operation::Shift { .. }
            | Operation::Bitwise { .. }
            | Operation::Negate
            | Operation::PrimitiveConversion { .. }
            | Operation::Increment { .. }
            | Operation::Comparison { .. }
            | Operation::NumericComparison { .. }
            | Operation::Switch { .. }
            | Operation::Allocate { .. }
            | Operation::Duplicate
            | Operation::CheckCast { .. }
            | Operation::InstanceOf { .. }
            | Operation::InvokeDynamic(_)
            | Operation::ArrayLoad
            | Operation::ArrayElementLoad { .. }
            | Operation::Monitor { .. }
            | Operation::Throw => {
                return shape(
                    "the shared helper `<clinit>` contains an unproved operation or side effect",
                );
            }
        }
    }

    let selected_table_count = requests.len();
    if table_writes.len() != selected_table_count
        || table_reads.values().map(Vec::len).sum::<usize>() != stores.len()
        || enum_field_reads.len() != stores.len()
        || ordinal_calls.values().map(Vec::len).sum::<usize>() != stores.len()
        || transfers.len() != stores.len()
        || local_stores.len() != code.exception_handlers.len()
        || returns.len() != 1
        || code.exception_handlers.len() != stores.len()
        || values_calls.values().map(Vec::len).sum::<usize>() != selected_table_count
        || arrays.len() != selected_table_count
        || lengths.len() != selected_table_count
        || stores.is_empty()
    {
        return shape(
            "the shared helper does not contain exactly one complete initializer per selected table",
        );
    }

    let mut proofs = Vec::with_capacity(selected_table_count);
    let mut globally_accounted = BTreeSet::from([returns[0]]);
    let mut mapped_pushes = BTreeSet::new();
    let mut all_handlers = BTreeSet::new();
    for request in requests {
        let table_name = request.table_name.0.as_slice();
        let table_label = crate::facts::display_jvm_bytes(&request.table_name);
        let Some(table_write_bci) = table_writes.get(table_name).copied() else {
            return shape("the shared helper omits one selected table assignment");
        };
        let table_write_fact = by_bci.get(&table_write_bci).copied();
        let Some((_, allocated_array)) = ssa
            .blocks()
            .iter()
            .flat_map(|block| block.instructions())
            .find(|instruction| instruction.bci() == table_write_bci)
            .and_then(|instruction| stack_operands(instruction).last().copied())
        else {
            return shape("a selected table assignment has no SSA value");
        };
        let Some((allocation_bci, Operation::NewArray { .. })) =
            producer(ssa, allocated_array, &operations)
        else {
            return shape("a selected table is not assigned a proved int[] allocation");
        };
        let Some(allocation_instruction) = ssa
            .blocks()
            .iter()
            .flat_map(|block| block.instructions())
            .find(|instruction| instruction.bci() == allocation_bci)
        else {
            return shape("a selected table allocation has no SSA instruction");
        };
        let Some((_, array_length)) = stack_operands(allocation_instruction).last().copied() else {
            return shape("a selected int[] allocation has no SSA length");
        };
        let Some((length_bci, Operation::ArrayLength)) = producer(ssa, array_length, &operations)
        else {
            return shape("a selected int[] length is not the enum values-array length");
        };
        let Some(length_instruction) = ssa
            .blocks()
            .iter()
            .flat_map(|block| block.instructions())
            .find(|instruction| instruction.bci() == length_bci)
        else {
            return shape("a selected enum values-array length has no SSA instruction");
        };
        let Some((_, values_array)) = stack_operands(length_instruction).last().copied() else {
            return shape("a selected values-array length reads no array");
        };
        let Some((values_bci, Operation::Invoke(_))) = producer(ssa, values_array, &operations)
        else {
            return shape("a selected allocation is not produced by enum values()");
        };
        let Some(values_at_bci) = operation_at(values_bci) else {
            return shape("a selected values() call is missing its decoded operation");
        };
        let Operation::Invoke(values_target) = values_at_bci else {
            return shape("a selected values() producer is not an invocation");
        };
        if values_target.kind() != crate::facts::InvokeKind::Static
            || values_target.raw_owner() != &request.enum_owner
            || values_target.raw_name().0 != b"values"
            || values_target.raw_descriptor().0
                != [b"()[L".as_slice(), request.enum_owner.0.as_slice(), b";"].concat()
            || !instruction_follows(
                by_bci.get(&values_bci).copied(),
                by_bci.get(&length_bci).copied(),
            )
            || !instruction_follows(
                by_bci.get(&length_bci).copied(),
                by_bci.get(&allocation_bci).copied(),
            )
            || !instruction_follows(by_bci.get(&allocation_bci).copied(), table_write_fact)
        {
            return shape(
                "a selected table is not initialized in values()->length->int[]->putstatic order",
            );
        }
        let (Some(table_read_bcis), Some(values_owner_calls), Some(ordinal_owner_calls)) = (
            table_reads.get(table_name),
            values_calls.get(request.enum_owner.0.as_slice()),
            ordinal_calls.get(request.enum_owner.0.as_slice()),
        ) else {
            return shape("a selected table has no complete reads or enum calls");
        };
        if values_owner_calls.len()
            != requests
                .iter()
                .filter(|other| other.enum_owner == request.enum_owner)
                .count()
        {
            return shape("selected table initializers are not unique or ordered");
        }
        let mut entries = Vec::new();
        let mut seen_keys = BTreeSet::new();
        let mut seen_constants = BTreeSet::new();
        if !claim_bcis(
            &mut globally_accounted,
            &[values_bci, length_bci, allocation_bci, table_write_bci],
        ) {
            return shape(
                "a shared initializer instruction is assigned to more than one table group",
            );
        }
        let mut table_store_bcis = Vec::new();
        for store_bci in stores.iter().copied() {
            let Some(store_instruction) = ssa
                .blocks()
                .iter()
                .flat_map(|block| block.instructions())
                .find(|instruction| instruction.bci() == store_bci)
            else {
                return shape("a shared mapping write has no SSA instruction");
            };
            let operands = stack_operands(store_instruction);
            if operands.len() != 3 {
                return shape("an int[] mapping write does not read exactly array, index and key");
            }
            let Some((
                table_read_bci,
                Operation::Field {
                    access: FieldAccess::Read,
                    is_static: true,
                    owner,
                    name,
                    descriptor,
                },
            )) = producer(ssa, operands[0].1, &operations)
            else {
                return shape("a shared mapping write does not use a static table field read");
            };
            if owner.0.as_slice() != helper_owner
                || name.0.as_slice() != table_name
                || descriptor.0.as_slice() != b"[I"
            {
                continue;
            }
            let Some((ordinal_bci, Operation::Invoke(target))) =
                producer(ssa, operands[1].1, &operations)
            else {
                return shape("a selected table index is not produced by enum ordinal()");
            };
            if target.kind() != crate::facts::InvokeKind::Virtual
                || target.raw_owner() != &request.enum_owner
                || target.raw_name().0 != b"ordinal"
                || target.raw_descriptor().0 != b"()I"
                || !ordinal_owner_calls.contains(&ordinal_bci)
            {
                return shape("a selected table index is not produced by its enum ordinal() call");
            }
            let Some(ordinal_instruction) = ssa
                .blocks()
                .iter()
                .flat_map(|block| block.instructions())
                .find(|instruction| instruction.bci() == ordinal_bci)
            else {
                return shape("a selected ordinal call has no SSA instruction");
            };
            let Some((_, constant_receiver)) = stack_operands(ordinal_instruction).first().copied()
            else {
                return shape("a selected ordinal call has no enum receiver");
            };
            let Some((
                constant_bci,
                Operation::Field {
                    access: FieldAccess::Read,
                    is_static: true,
                    owner: constant_owner,
                    name: constant,
                    descriptor: constant_descriptor,
                },
            )) = producer(ssa, constant_receiver, &operations)
            else {
                return shape("a selected ordinal receiver is not an enum constant field read");
            };
            if constant_owner != &request.enum_owner
                || constant_descriptor.0.as_slice()
                    != enum_descriptor(&request.enum_owner).as_slice()
                || !request
                    .enum_constants
                    .iter()
                    .any(|candidate| candidate.as_slice() == constant.0.as_slice())
                || !enum_field_reads.iter().any(|(bci, owner, name)| {
                    *bci == constant_bci
                        && owner == &constant_owner.0
                        && name.as_slice() == constant.0.as_slice()
                })
            {
                return shape("a selected ordinal receiver is not a declared constant of its enum");
            }
            let Some((key_bci, Operation::Push(crate::facts::ConstantValue::Int(key)))) =
                producer(ssa, operands[2].1, &operations)
            else {
                return shape("a selected table mapping value is not an integer constant");
            };
            if !used_pushes.contains(&key_bci)
                || !seen_keys.insert(*key)
                || !seen_constants.insert(constant.0.as_slice().to_vec())
            {
                return shape(&format!(
                    "selected table `{table_label}` repeats a key, enum constant, or key producer"
                ));
            }
            let (
                Some(table_read_fact),
                Some(constant_fact),
                Some(ordinal_fact),
                Some(key_fact),
                Some(store_fact),
            ) = (
                by_bci.get(&table_read_bci).copied(),
                by_bci.get(&constant_bci).copied(),
                by_bci.get(&ordinal_bci).copied(),
                by_bci.get(&key_bci).copied(),
                by_bci.get(&store_bci).copied(),
            )
            else {
                return shape("a selected mapping operation lacks a physical instruction fact");
            };
            if !instruction_follows(Some(table_read_fact), Some(constant_fact))
                || !instruction_follows(Some(constant_fact), Some(ordinal_fact))
                || !instruction_follows(Some(ordinal_fact), Some(key_fact))
                || !instruction_follows(Some(key_fact), Some(store_fact))
            {
                return shape(
                    "a selected mapping's table, enum, ordinal, key and store are not one ordered path",
                );
            }
            let group_end = store_bci.saturating_add(store_fact.width);
            let Some(handler) = code.exception_handlers.iter().find(|handler| {
                handler.start_bci == table_read_bci && handler.end_bci == group_end
            }) else {
                return shape(
                    "a selected mapping is not enclosed by its exact exception-table range",
                );
            };
            if !catch_type_is(
                ir.constant_pool(),
                handler.catch_type_index,
                b"java/lang/NoSuchFieldError",
            ) {
                return shape("a selected mapping handler does not catch exactly NoSuchFieldError");
            }
            let Some(handler_fact) = by_bci.get(&handler.handler_bci).copied() else {
                return shape("a selected mapping handler has no instruction");
            };
            if !matches!(
                operation_at(handler.handler_bci),
                Some(Operation::Store { .. })
            ) {
                return shape("a selected mapping handler has unproved effects");
            }
            let transfer_bci = store_bci.saturating_add(store_fact.width);
            let Some(_transfer_fact) = by_bci.get(&transfer_bci).copied() else {
                return shape("a selected mapping is not followed by its normal-path transfer");
            };
            if operation_at(transfer_bci) != Some(&Operation::Transfer) {
                return shape("a selected mapping is not followed by a goto");
            }
            let handler_next = handler_fact.bci.saturating_add(handler_fact.width);
            let next_read = table_reads
                .values()
                .flatten()
                .copied()
                .filter(|read| *read > table_read_bci)
                .min();
            let next_values = values_calls
                .values()
                .flatten()
                .copied()
                .filter(|call| *call > table_read_bci)
                .min();
            let continuation = [next_read, next_values, Some(returns[0])]
                .into_iter()
                .flatten()
                .min();
            if Some(handler_next) != continuation {
                return shape(
                    "a selected NoSuchFieldError handler does not rejoin the next mapping or table group",
                );
            }
            let rows: Vec<_> = cfg
                .handler_rows()
                .iter()
                .filter(|row| row.ordinal() == handler.ordinal)
                .collect();
            if rows.len() != 1
                || rows[0].handler().map(|block| block.bci()) != Some(handler.handler_bci)
            {
                return shape(
                    "a selected NoSuchFieldError handler has no unique canonical CFG row",
                );
            }
            let protected_sites: Vec<_> = cfg
                .throw_sites()
                .iter()
                .filter(|site| site.handlers().contains(&handler.ordinal))
                .collect();
            if protected_sites.is_empty()
                || protected_sites
                    .iter()
                    .any(|site| site.bci() < handler.start_bci || site.bci() >= handler.end_bci)
            {
                return shape(
                    "a selected NoSuchFieldError CFG edge is outside its exact protected range",
                );
            }
            let expected_protected: BTreeSet<_> = protected_sites
                .iter()
                .map(|site| site.block().clone())
                .collect();
            let actual_protected: BTreeSet<_> = rows[0].protected().iter().cloned().collect();
            if actual_protected != expected_protected {
                return shape(
                    "a selected NoSuchFieldError CFG row does not match its physical throw sites",
                );
            }
            let handler_target = rows[0].handler().expect("checked above").clone();
            let expected_edges: BTreeSet<_> = expected_protected
                .iter()
                .map(|block| (block.clone(), handler_target.clone()))
                .collect();
            let actual_edge_list: Vec<_> = cfg
                .edges()
                .iter()
                .filter(|edge| {
                    edge.kind()
                        == jarde_jvm::method_ir::CanonicalEdgeKind::Exception {
                            handler_ordinal: handler.ordinal,
                        }
                })
                .map(|edge| (edge.from().clone(), edge.to().clone()))
                .collect();
            let actual_edges: BTreeSet<_> = actual_edge_list.iter().cloned().collect();
            if actual_edge_list.len() != actual_edges.len() || actual_edges != expected_edges {
                return shape(
                    "a selected NoSuchFieldError exception CFG edge is missing, duplicated, or redirected",
                );
            }
            let source_block = cfg.blocks().iter().find(|block| {
                block
                    .blocks()
                    .first()
                    .is_some_and(|start| *start <= transfer_bci && transfer_bci < block.end_bci())
            });
            let target_block = cfg.blocks().iter().find(|block| {
                block
                    .blocks()
                    .first()
                    .is_some_and(|start| *start <= handler_next && handler_next < block.end_bci())
            });
            let (Some(source_block), Some(target_block)) = (source_block, target_block) else {
                return shape("a selected mapping continuation lacks a CFG block");
            };
            let normal_successors: Vec<_> = cfg
                .edges()
                .iter()
                .filter(|edge| {
                    edge.from() == source_block.id()
                        && edge.kind() == jarde_jvm::method_ir::CanonicalEdgeKind::Normal
                })
                .collect();
            if normal_successors.len() != 1 || normal_successors[0].to() != target_block.id() {
                return shape(
                    "a selected mapping goto does not have one normal successor at its verified continuation",
                );
            }
            if !claim_bcis(
                &mut globally_accounted,
                &[
                    table_read_bci,
                    constant_bci,
                    ordinal_bci,
                    key_bci,
                    store_bci,
                    transfer_bci,
                    handler.handler_bci,
                ],
            ) {
                return shape(
                    "a shared initializer instruction is assigned to more than one mapping path",
                );
            }
            mapped_pushes.insert(key_bci);
            if !all_handlers.insert(handler.ordinal) {
                return shape("a shared mapping handler is assigned to more than one table group");
            }
            table_store_bcis.push(store_bci);
            entries.push(EnumSwitchMapEntry {
                key: *key,
                constant: constant.0.as_slice().to_vec(),
                constant_field_bci: constant_bci,
                ordinal_bci,
                table_read_bci,
                store_bci,
                handler_ordinal: handler.ordinal,
                handler_bci: handler.handler_bci,
            });
        }
        if table_store_bcis.is_empty() || table_store_bcis.len() != table_read_bcis.len() {
            return shape("a selected table does not have one proved mapping per table read");
        }
        if request
            .switch_keys
            .iter()
            .any(|key| !seen_keys.contains(key))
        {
            return shape(&format!(
                "selected table `{table_label}` does not map every used switch key"
            ));
        }
        let mut sorted_keys = request.switch_keys.clone();
        sorted_keys.sort_unstable();
        sorted_keys.dedup();
        if sorted_keys.iter().any(|key| !seen_keys.contains(key)) {
            return shape(&format!(
                "selected table `{table_label}` omits a switch case key"
            ));
        }
        let next_group_start = values_calls
            .values()
            .flatten()
            .copied()
            .filter(|call| *call > values_bci)
            .min()
            .unwrap_or(returns[0]);
        if table_write_bci >= next_group_start
            || table_read_bcis
                .iter()
                .any(|read| *read <= table_write_bci || *read >= next_group_start)
            || table_reads.iter().any(|(other, reads)| {
                other.as_slice() != table_name
                    && reads
                        .iter()
                        .any(|read| *read >= values_bci && *read < next_group_start)
            })
        {
            return shape(
                "shared table initializer groups are interleaved or not contiguous in BCI order",
            );
        }
        entries.sort_by_key(|entry| entry.store_bci);
        proofs.push(EnumSwitchMapProof {
            initializer: ir
                .declaration()
                .map(|declaration| declaration.identity().clone()),
            allocation_bci,
            table_write_bci,
            entries,
        });
    }
    if mapped_pushes != used_pushes || all_handlers.len() != code.exception_handlers.len() {
        return shape("the shared helper has an unconsumed key or unmatched handler");
    }
    if globally_accounted.len() != code.instructions.len()
        || code
            .instructions
            .iter()
            .any(|instruction| !globally_accounted.contains(&instruction.bci))
    {
        return shape(
            "the shared helper `<clinit>` has an instruction outside the selected map groups and final return",
        );
    }
    crate::stop::charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(stores.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(8),
        None,
    )?;
    Ok(Ok(proofs))
}

fn enum_descriptor(owner: &JvmBytes) -> Vec<u8> {
    [b"L".as_slice(), owner.0.as_slice(), b";"].concat()
}

fn claim_bcis(claimed: &mut BTreeSet<u32>, bcis: &[u32]) -> bool {
    let unique: BTreeSet<_> = bcis.iter().copied().collect();
    if unique.len() != bcis.len() || unique.iter().any(|bci| claimed.contains(bci)) {
        return false;
    }
    claimed.extend(unique);
    true
}

fn instruction_follows(
    first: Option<&jarde_reader::classfile::InstructionFact>,
    second: Option<&jarde_reader::classfile::InstructionFact>,
) -> bool {
    first
        .zip(second)
        .is_some_and(|(first, second)| first.bci.checked_add(first.width) == Some(second.bci))
}

fn catch_type_is(
    constant_pool: &[jarde_reader::classfile::CpEntryFacts],
    catch_type_index: Option<u16>,
    expected: &[u8],
) -> bool {
    let Some(index) = catch_type_index else {
        return false;
    };
    constant_pool.iter().any(|entry| {
        entry.index == index
            && matches!(
                &entry.kind,
                jarde_reader::classfile::CpEntryKind::Class { name, .. }
                    if name.0.as_slice() == expected
            )
    })
}

/// One verdict of this rule's plan: the read it claimed, or the candidate it refused.
enum Decision<'a> {
    Claimed(u32, &'a (TableRead, IndexCall)),
    Refused(u32, &'a Refusal),
}

impl Decision<'_> {
    fn at(&self) -> u32 {
        match self {
            Self::Claimed(at, _) => *at,
            Self::Refused(at, _) => *at,
        }
    }

    /// The owning record, built here and only here.
    fn record(self) -> EnumSwitchRecord {
        crate::demand_counts::record_built(crate::evidence::RecoveryEvidenceKind::RuleDetails);
        match self {
            Self::Claimed(read, (table, index)) => EnumSwitchRecord {
                read,
                table: Some(table.clone()),
                index: Some(index.clone()),
                presented: true,
                refusal: None,
            },
            Self::Refused(read, refusal) => EnumSwitchRecord {
                read,
                table: None,
                index: None,
                presented: false,
                refusal: Some(EnumSwitchRefusal::of(refusal, read)),
            },
        }
    }
}

impl Plan {
    /// An empty plan: a body that reads no `int[]` element at all.
    pub(crate) fn empty() -> Self {
        Self {
            claimed: BTreeMap::new(),
            refusals: Vec::new(),
        }
    }

    /// Whether the instruction at one BCI is an array read this rule claimed.
    ///
    /// This is the question [`crate::build`] asks before it treats the read as a reader of another
    /// instruction's value: a claimed read writes the values it reads into its own text, and one no
    /// rule claimed is quoted and writes nothing.
    pub(crate) fn owns(&self, bci: u32) -> bool {
        self.claimed.contains_key(&bci)
    }

    /// The table and the call one claimed read names, or `None` when this rule refused it.
    pub(crate) fn claim(&self, bci: u32) -> Option<(&TableRead, &IndexCall)> {
        self.claimed.get(&bci).map(|(table, index)| (table, index))
    }

    /// Every candidate read the rule refused, in BCI order.
    pub(crate) fn refusals(&self) -> impl Iterator<Item = Gap> + '_ {
        self.refusals.iter().map(|(at, refusal)| {
            let refusal = EnumSwitchRefusal::of(refusal, *at);
            Gap::at(refusal.code, *at, refusal.message)
        })
    }

    /// Read-only proof-obligation drafts derived from this plan's already-decided enum switches
    /// (JV-D).
    pub(crate) fn proof_obligations(&self) -> Vec<crate::proof_obligation::ProofObligationDraft> {
        let mut out = Vec::with_capacity(self.claimed.len() + self.refusals.len());
        for (&at, (table, _)) in &self.claimed {
            out.push(crate::proof_obligation::ProofObligationDraft::proved(
                RULE,
                Some(at),
                vec![at],
                format!(
                    "verified enum switch dispatch table read {}.{}",
                    crate::facts::display_jvm_bytes(&table.owner),
                    crate::facts::display_jvm_bytes(&table.name)
                ),
            ));
        }
        for (at, refusal) in &self.refusals {
            let record = EnumSwitchRefusal::of(refusal, *at);
            out.push(crate::proof_obligation::ProofObligationDraft::unproved(
                RULE,
                Some(*at),
                vec![*at],
                record.code,
                record.message,
            ));
        }
        out
    }

    /// The owning records this plan publishes under `publication`, in BCI order, within the phase's
    /// remaining allowance.
    pub(crate) fn materialize(
        &self,
        publication: Publication,
        phase: &mut crate::evidence::EvidencePhase,
        budget: &mut jarde_reader::budget::Budget,
    ) -> (Vec<EnumSwitchRecord>, crate::evidence::Materialized) {
        let mut decisions: Vec<Decision<'_>> = self
            .claimed
            .iter()
            .map(|(at, claim)| Decision::Claimed(*at, claim))
            .chain(
                self.refusals
                    .iter()
                    .map(|(at, refusal)| Decision::Refused(*at, refusal)),
            )
            .collect();
        decisions.sort_by_key(Decision::at);
        phase.materialize(
            budget,
            decisions
                .into_iter()
                .filter(|decision| publication.publishes(&[decision.at()])),
            Decision::record,
        )
    }

    /// Whether this rule decided anything about this body.
    pub(crate) fn answered(&self) -> bool {
        !self.claimed.is_empty() || !self.refusals.is_empty()
    }

    /// How many candidate reads the rule read, and how many of them it presented.
    pub(crate) fn counts(&self) -> (u64, u64) {
        let presented = u64::try_from(self.claimed.len()).unwrap_or(u64::MAX);
        let refused = u64::try_from(self.refusals.len()).unwrap_or(u64::MAX);
        (presented + refused, presented)
    }

    /// Captures enum-switch read candidates consumed by a real integer switch in this same SSA
    /// run. It does not resolve the call or interpret the table name; the class-source layer must
    /// prove both across the selected environment.
    pub(crate) fn class_source_candidates(
        &self,
        ssa: &SsaTable,
        operations: &Operations,
        member: Option<jarde_reader::model::PhysicalMethodId>,
        budget: &mut jarde_reader::budget::Budget,
    ) -> Result<Vec<ClassSourceEnumSwitchCandidate>, crate::stop::StopReason> {
        let mut candidates = Vec::new();
        for switch in ssa
            .blocks()
            .iter()
            .flat_map(|block| block.instructions())
            .filter(|instruction| {
                operations
                    .get(instruction.bci())
                    .is_some_and(|op| op.switch().is_some())
            })
        {
            let switch_bci = switch.bci();
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                Some(switch_bci),
            )?;
            crate::stop::poll(budget, Some(switch_bci))?;
            let Some((_, selector_value)) = stack_operands(switch).last().copied() else {
                continue;
            };
            let Some((read_bci, Operation::ArrayLoad)) = producer(ssa, selector_value, operations)
            else {
                continue;
            };
            let Some((table, index)) = self.claimed.get(&read_bci) else {
                continue;
            };
            let Some(index_instruction) = ssa
                .blocks()
                .iter()
                .flat_map(|block| block.instructions())
                .find(|instruction| instruction.bci() == index.bci)
            else {
                continue;
            };
            let Some((_, selector_receiver)) = stack_operands(index_instruction).first().copied()
            else {
                continue;
            };
            let selector_receiver_type = match ssa.value(selector_receiver).ty() {
                jarde_jvm::method_ir::Value::Ref(jarde_jvm::method_ir::RefType::Named {
                    name,
                    ..
                }) => Some(name.clone()),
                jarde_jvm::method_ir::Value::Top
                | jarde_jvm::method_ir::Value::Second
                | jarde_jvm::method_ir::Value::Int
                | jarde_jvm::method_ir::Value::Float
                | jarde_jvm::method_ir::Value::Long
                | jarde_jvm::method_ir::Value::Double
                | jarde_jvm::method_ir::Value::Null
                | jarde_jvm::method_ir::Value::Ref(jarde_jvm::method_ir::RefType::Unknown)
                | jarde_jvm::method_ir::Value::UninitializedThis
                | jarde_jvm::method_ir::Value::Uninitialized { .. }
                | jarde_jvm::method_ir::Value::ReturnAddress => None,
            };
            let Some((keys, _)) = operations.get(switch_bci).and_then(Operation::switch) else {
                continue;
            };
            crate::stop::charge(
                budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                6_u64.saturating_add(u64::try_from(keys.len()).unwrap_or(u64::MAX)),
                Some(read_bci),
            )?;
            crate::stop::poll(budget, Some(read_bci))?;
            candidates.push(ClassSourceEnumSwitchCandidate {
                member: member.clone(),
                table: table.clone(),
                index: index.clone(),
                read_bci,
                switch_bci,
                selector_value,
                selector_receiver,
                selector_receiver_type,
                keys: keys.iter().map(|(key, _)| *key).collect(),
                projection: None,
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::new(crate::observation::Kind::Candidate),
            });
        }
        Ok(candidates)
    }
}

/// Reads every candidate dispatch-table read of one body.
///
/// The decision — the claim or the refusal — is taken for every selection, and this function builds
/// no owning record: the verdicts stay in the [`Plan`] and [`Plan::materialize`] writes the records
/// from them after the artifact is committed.
pub(crate) fn plan(ssa: &SsaTable, operations: &Operations) -> Plan {
    let mut plan = Plan::empty();
    for instruction in ssa.blocks().iter().flat_map(|block| block.instructions()) {
        let at = instruction.bci();
        if operations.get(at) != Some(&Operation::ArrayLoad) {
            continue;
        }
        match verify(instruction, ssa, operations) {
            Ok((table, index)) => {
                plan.claimed.insert(at, (table, index));
            }
            Err(refusal) => plan.refusals.push((at, refusal)),
        }
    }
    plan.refusals.sort_by_key(|(at, _)| *at);
    plan
}

/// Verifies one array read as a dispatch-table read, or states the link that failed.
fn verify(
    instruction: &jarde_jvm::method_ir::SsaInstruction,
    ssa: &SsaTable,
    operations: &Operations,
) -> Result<(TableRead, IndexCall), Refusal> {
    let at = instruction.bci();
    let shape = |detail: String| Refusal::shape("jre_enumswitch_shape", detail);
    let operands = stack_operands(instruction);
    if operands.len() != 2 {
        return Err(shape(format!(
            "the array read at BCI {at} reads {} value(s), and a dispatch-table read reads the table and the index",
            operands.len()
        )));
    }
    let (_, array) = operands[0];
    let (_, index) = operands[1];
    // The table: a **static** field of descriptor `[I`, named by the class's own pool.
    let table = match producer(ssa, array, operations) {
        Some((
            bci,
            Operation::Field {
                access: FieldAccess::Read,
                is_static: true,
                owner,
                name,
                descriptor,
            },
        )) => {
            if descriptor.0.as_slice() != b"[I" {
                return Err(shape(format!(
                    "the array read at BCI {at} reads `{owner:?}.{name:?}` of descriptor `{descriptor:?}`, and a dispatch table is an `int[]`"
                )));
            }
            TableRead {
                bci,
                owner: owner.clone(),
                name: name.clone(),
                descriptor: descriptor.clone(),
            }
        }
        Some((bci, _)) => {
            return Err(shape(format!(
                "the array the read at BCI {at} indexes is produced at BCI {bci}, which is not a static field of this run's pool"
            )));
        }
        None => {
            return Err(shape(format!(
                "the array the read at BCI {at} indexes was not produced by an instruction of this body, so which table it reads is not stated"
            )));
        }
    };
    // The index: the result of an instance call that returns an `int` — the ordinal a compiler reads
    // the case index out of. Whether that call is *called* `ordinal` is not part of the shape.
    let index_call = match producer(ssa, index, operations) {
        Some((bci, Operation::Invoke(target))) => {
            if target.raw_descriptor().0 != b"()I"
                || !matches!(target.kind(), InvokeKind::Virtual | InvokeKind::Interface)
            {
                return Err(shape(format!(
                    "the read at BCI {at} is indexed by the call at BCI {bci} (`{}`), and a dispatch table is indexed by the result of an instance call returning an `int`",
                    target.descriptor()
                )));
            }
            IndexCall {
                bci,
                owner: target.raw_owner().clone(),
                name: target.raw_name().clone(),
                descriptor: target.raw_descriptor().clone(),
            }
        }
        Some((bci, _)) => {
            return Err(shape(format!(
                "the read at BCI {at} is indexed by the value produced at BCI {bci}, which is not a call"
            )));
        }
        None => {
            return Err(shape(format!(
                "the read at BCI {at} is indexed by a value no instruction of this body produced"
            )));
        }
    };
    Ok((table, index_call))
}

/// The instruction that produced one value, with its operation.
fn producer<'a>(
    ssa: &SsaTable,
    value: ValueId,
    operations: &'a Operations,
) -> Option<(u32, &'a Operation)> {
    let Definition::Instruction { bci, .. } = ssa.value(value).def() else {
        return None;
    };
    operations.get(*bci).map(|operation| (*bci, operation))
}

/// One static `int[]` field the run read as a dispatch table.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TableRead {
    /// The BCI of the `getstatic`.
    pub bci: u32,
    /// The member's owner, in internal form, as the pool states it.
    pub owner: JvmBytes,
    /// The member's name — evidence, never the shape: `$SwitchMap$…` is the compiler's convention.
    pub name: JvmBytes,
    /// The member's descriptor, `[I` for a table this rule presents.
    pub descriptor: JvmBytes,
}

/// The call one dispatch-table read is indexed by.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct IndexCall {
    /// The BCI of the call.
    pub bci: u32,
    /// The call's owner, in internal form.
    pub owner: JvmBytes,
    /// The call's name — evidence, never the shape.
    pub name: JvmBytes,
    /// The call's descriptor, `()I` for an index this rule presents.
    pub descriptor: JvmBytes,
}

/// What one candidate dispatch-table read was presented as, or why it was not (P3 2.3).
///
/// The record states the table and the call with their own BCIs, so "which `int[]` was this, indexed
/// by what" is answered by the run rather than by reading the text. What the record deliberately
/// does **not** state is a mapping to enum constants: that is another class's declaration, and this
/// run never read it (see the module documentation).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EnumSwitchRecord {
    /// The BCI of the array read.
    pub read: u32,
    /// The static `int[]` field it reads, when the walk reached one.
    pub table: Option<TableRead>,
    /// The call it is indexed by, when the walk reached one.
    pub index: Option<IndexCall>,
    /// Whether the read was presented as the table read it is.
    pub presented: bool,
    /// Why it was not, when it was not.
    pub refusal: Option<EnumSwitchRefusal>,
}

impl EnumSwitchRecord {
    /// Whether this read was presented.
    pub fn presented(&self) -> bool {
        self.presented
    }

    /// The rule this record is answerable to.
    pub fn rule(&self) -> RuleVersion {
        RULE
    }
}

/// Why one array read was not presented as a dispatch-table read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct EnumSwitchRefusal {
    /// The diagnostic code, one `jre_enumswitch_*` per link of the verification that can fail.
    pub code: &'static str,
    /// The rule that refused the read.
    pub rule: RuleVersion,
    /// The declared requirement that fell short, when the refusal is one of the rule's own
    /// preconditions.
    pub requirement: Option<String>,
    /// One sentence stating which link failed, with the read's BCI in it.
    pub message: String,
}

impl EnumSwitchRefusal {
    fn of(refusal: &Refusal, read: u32) -> Self {
        Self {
            code: refusal.code(),
            rule: RULE,
            requirement: refusal.requirement().map(Precondition::describe),
            message: format!(
                "the array read at BCI {read} was not presented: {}",
                refusal.message()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pass::IrTable;

    #[test]
    fn the_rule_states_the_tables_it_reads_and_claims_no_mapping() {
        assert!(ENUMSWITCH.requires(Precondition::IrTable(IrTable::Ssa)));
        assert!(ENUMSWITCH.requires(Precondition::IrTable(IrTable::Code)));
        assert_eq!(
            ENUMSWITCH.required_release(),
            None,
            "a `switch` and an array read are Java in every release; the shape is the input's"
        );
        assert_eq!(RULE.citation(), "enumswitch@1");
    }
}
