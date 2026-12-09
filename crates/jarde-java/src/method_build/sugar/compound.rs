//! Bounded field and array compound assignment and postfix update proofs.

use super::super::*;

/// Numeric primitive element types supported by `dup2` array compound updates and
/// expression-position `dup_x2`/`dup2_x2` array updates.
///
/// `boolean[]` is deliberately absent because JVM `baload`/`bastore` share opcodes with `byte[]`
/// and Java forbids arithmetic/shift compound assignments on `boolean`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ArrayCompoundElement {
    Byte,
    Short,
    Char,
    Int,
    Long,
    Float,
    Double,
}

impl ArrayCompoundElement {
    pub(crate) fn from_store_opcode(opcode: u8) -> Option<Self> {
        match opcode {
            0x4f => Some(Self::Int),
            0x50 => Some(Self::Long),
            0x51 => Some(Self::Float),
            0x52 => Some(Self::Double),
            0x54 => Some(Self::Byte),
            0x55 => Some(Self::Char),
            0x56 => Some(Self::Short),
            _ => None,
        }
    }

    pub(crate) fn as_type(self) -> Type {
        match self {
            Self::Byte => Type::Byte,
            Self::Short => Type::Short,
            Self::Char => Type::Char,
            Self::Int => Type::Int,
            Self::Long => Type::Long,
            Self::Float => Type::Float,
            Self::Double => Type::Double,
        }
    }

    pub(crate) fn load_opcode(self) -> u8 {
        match self {
            Self::Int => 0x2e,
            Self::Long => 0x2f,
            Self::Float => 0x30,
            Self::Double => 0x31,
            Self::Byte => 0x33,
            Self::Char => 0x34,
            Self::Short => 0x35,
        }
    }

    pub(crate) fn narrow_spec(self) -> Option<(u8, Type)> {
        match self {
            Self::Byte => Some((0x91, Type::Byte)),
            Self::Char => Some((0x92, Type::Char)),
            Self::Short => Some((0x93, Type::Short)),
            Self::Int | Self::Long | Self::Float | Self::Double => None,
        }
    }

    pub(crate) fn matches_load_operation(self, operation: Option<&Operation>) -> bool {
        match self {
            Self::Int => matches!(operation, Some(Operation::ArrayLoad)),
            Self::Long => matches!(
                operation,
                Some(Operation::ArrayElementLoad {
                    element: Some(Type::Long)
                })
            ),
            Self::Float => matches!(
                operation,
                Some(Operation::ArrayElementLoad {
                    element: Some(Type::Float)
                })
            ),
            Self::Double => matches!(
                operation,
                Some(Operation::ArrayElementLoad {
                    element: Some(Type::Double)
                })
            ),
            Self::Byte | Self::Char | Self::Short => matches!(
                operation,
                Some(Operation::ArrayElementLoad {
                    element: Some(Type::Int)
                })
            ),
        }
    }

    pub(crate) fn matches_store_operation(self, operation: Option<&Operation>) -> bool {
        match self {
            Self::Int | Self::Byte | Self::Char | Self::Short => matches!(
                operation,
                Some(Operation::ArrayStore {
                    element: Some(Type::Int)
                })
            ),
            Self::Long => matches!(
                operation,
                Some(Operation::ArrayStore {
                    element: Some(Type::Long)
                })
            ),
            Self::Float => matches!(
                operation,
                Some(Operation::ArrayStore {
                    element: Some(Type::Float)
                })
            ),
            Self::Double => matches!(
                operation,
                Some(Operation::ArrayStore {
                    element: Some(Type::Double)
                })
            ),
        }
    }

    pub(crate) fn compound_op(self, opcode: u8, operation: Option<&Operation>) -> Option<AssignOp> {
        match self {
            Self::Byte | Self::Short | Self::Char | Self::Int => match (opcode, operation) {
                (
                    0x60,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Add,
                    }),
                ) => Some(AssignOp::Add),
                (
                    0x64,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Subtract,
                    }),
                ) => Some(AssignOp::Subtract),
                (
                    0x68,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Multiply,
                    }),
                ) => Some(AssignOp::Multiply),
                (
                    0x6c,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Divide,
                    }),
                ) => Some(AssignOp::Divide),
                (
                    0x70,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Remainder,
                    }),
                ) => Some(AssignOp::Remainder),
                (
                    0x78,
                    Some(Operation::Shift {
                        op: crate::facts::ShiftOp::Left,
                    }),
                ) => Some(AssignOp::LeftShift),
                (
                    0x7a,
                    Some(Operation::Shift {
                        op: crate::facts::ShiftOp::Right,
                    }),
                ) => Some(AssignOp::RightShift),
                (
                    0x7c,
                    Some(Operation::Shift {
                        op: crate::facts::ShiftOp::UnsignedRight,
                    }),
                ) => Some(AssignOp::UnsignedRightShift),
                (
                    0x7e,
                    Some(Operation::Bitwise {
                        op: crate::facts::BitwiseOp::And,
                    }),
                ) => Some(AssignOp::BitwiseAnd),
                (
                    0x80,
                    Some(Operation::Bitwise {
                        op: crate::facts::BitwiseOp::Or,
                    }),
                ) => Some(AssignOp::BitwiseOr),
                (
                    0x82,
                    Some(Operation::Bitwise {
                        op: crate::facts::BitwiseOp::Xor,
                    }),
                ) => Some(AssignOp::BitwiseXor),
                _ => None,
            },
            Self::Long => match (opcode, operation) {
                (
                    0x61,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Add,
                    }),
                ) => Some(AssignOp::Add),
                (
                    0x65,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Subtract,
                    }),
                ) => Some(AssignOp::Subtract),
                (
                    0x69,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Multiply,
                    }),
                ) => Some(AssignOp::Multiply),
                (
                    0x6d,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Divide,
                    }),
                ) => Some(AssignOp::Divide),
                (
                    0x71,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Remainder,
                    }),
                ) => Some(AssignOp::Remainder),
                (
                    0x79,
                    Some(Operation::Shift {
                        op: crate::facts::ShiftOp::Left,
                    }),
                ) => Some(AssignOp::LeftShift),
                (
                    0x7b,
                    Some(Operation::Shift {
                        op: crate::facts::ShiftOp::Right,
                    }),
                ) => Some(AssignOp::RightShift),
                (
                    0x7d,
                    Some(Operation::Shift {
                        op: crate::facts::ShiftOp::UnsignedRight,
                    }),
                ) => Some(AssignOp::UnsignedRightShift),
                (
                    0x7f,
                    Some(Operation::Bitwise {
                        op: crate::facts::BitwiseOp::And,
                    }),
                ) => Some(AssignOp::BitwiseAnd),
                (
                    0x81,
                    Some(Operation::Bitwise {
                        op: crate::facts::BitwiseOp::Or,
                    }),
                ) => Some(AssignOp::BitwiseOr),
                (
                    0x83,
                    Some(Operation::Bitwise {
                        op: crate::facts::BitwiseOp::Xor,
                    }),
                ) => Some(AssignOp::BitwiseXor),
                _ => None,
            },
            Self::Float => match (opcode, operation) {
                (
                    0x62,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Add,
                    }),
                ) => Some(AssignOp::Add),
                (
                    0x66,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Subtract,
                    }),
                ) => Some(AssignOp::Subtract),
                (
                    0x6a,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Multiply,
                    }),
                ) => Some(AssignOp::Multiply),
                (
                    0x6e,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Divide,
                    }),
                ) => Some(AssignOp::Divide),
                (
                    0x72,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Remainder,
                    }),
                ) => Some(AssignOp::Remainder),
                _ => None,
            },
            Self::Double => match (opcode, operation) {
                (
                    0x63,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Add,
                    }),
                ) => Some(AssignOp::Add),
                (
                    0x67,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Subtract,
                    }),
                ) => Some(AssignOp::Subtract),
                (
                    0x6b,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Multiply,
                    }),
                ) => Some(AssignOp::Multiply),
                (
                    0x6f,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Divide,
                    }),
                ) => Some(AssignOp::Divide),
                (
                    0x73,
                    Some(Operation::Arithmetic {
                        op: ArithmeticOp::Remainder,
                    }),
                ) => Some(AssignOp::Remainder),
                _ => None,
            },
        }
    }

    pub(crate) fn is_category_two(self) -> bool {
        matches!(self, Self::Long | Self::Double)
    }

    pub(crate) fn expr_copy_opcode(self) -> u8 {
        if self.is_category_two() { 0x5e } else { 0x5b }
    }

    pub(crate) fn is_unit_constant(self, operation: Option<&Operation>) -> bool {
        match self {
            Self::Byte | Self::Short | Self::Char | Self::Int => {
                matches!(operation, Some(Operation::Push(ConstantValue::Int(1))))
            }
            Self::Long => matches!(operation, Some(Operation::Push(ConstantValue::Long(1)))),
            Self::Float => matches!(
                operation,
                Some(Operation::Push(ConstantValue::Float(0x3f80_0000)))
            ),
            Self::Double => matches!(
                operation,
                Some(Operation::Push(ConstantValue::Double(
                    0x3ff0_0000_0000_0000
                )))
            ),
        }
    }

    pub(crate) fn return_compatible(self, return_type: &Type) -> bool {
        match self {
            Self::Byte => matches!(return_type, Type::Byte | Type::Short | Type::Int),
            Self::Short => matches!(return_type, Type::Short | Type::Int),
            Self::Char => matches!(return_type, Type::Char | Type::Int),
            Self::Int => *return_type == Type::Int,
            Self::Long => *return_type == Type::Long,
            Self::Float => *return_type == Type::Float,
            Self::Double => *return_type == Type::Double,
        }
    }

    pub(crate) fn ssa_value_type(self) -> Value {
        match self {
            Self::Byte | Self::Short | Self::Char | Self::Int => Value::Int,
            Self::Long => Value::Long,
            Self::Float => Value::Float,
            Self::Double => Value::Double,
        }
    }

    pub(crate) fn rhs_ssa_value_type(self, op: AssignOp) -> Value {
        if matches!(
            op,
            AssignOp::LeftShift | AssignOp::RightShift | AssignOp::UnsignedRightShift
        ) {
            Value::Int
        } else {
            self.ssa_value_type()
        }
    }

    pub(crate) fn rhs_presented_category(self, op: AssignOp) -> Type {
        if matches!(
            op,
            AssignOp::LeftShift | AssignOp::RightShift | AssignOp::UnsignedRightShift
        ) {
            Type::Int
        } else {
            match self {
                Self::Byte | Self::Short | Self::Char | Self::Int => Type::Int,
                Self::Long => Type::Long,
                Self::Float => Type::Float,
                Self::Double => Type::Double,
            }
        }
    }
}

/// The two bounded lvalue-update shapes that the final write can prove.
#[derive(Clone, Copy)]
pub(crate) enum CompoundUpdate {
    Field {
        receiver: ValueId,
        rhs: ValueId,
        duplicate: u32,
        read: u32,
        add: u32,
        op: crate::facts::ArithmeticOp,
    },
    Array {
        array: ValueId,
        index: ValueId,
        rhs: ValueId,
        duplicate: u32,
        read: u32,
        op_bci: u32,
        narrow: Option<u32>,
        element: ArrayCompoundElement,
        op: AssignOp,
    },
}

/// What expression-position array update one `dup_x2`/`dup2_x2` chain represents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ArrayExprKind {
    Postfix(PostfixDirection),
    Prefix(PostfixDirection),
    Compound { rhs: ValueId, op: AssignOp },
}

/// One proved expression-position array prefix/postfix or compound update (`a[i]++`, `a[i]--`,
/// `++a[i]`, `--a[i]`, `(a[i] op= rhs)`) whose `dup_x2` (Cat-1) or `dup2_x2` Form 2 (Cat-2)
/// supplies a single bounded same-block consumer `C`.
#[derive(Clone)]
pub(crate) struct ArrayExprUpdate {
    pub(crate) saved_value: ValueId,
    pub(crate) array: ValueId,
    pub(crate) index: ValueId,
    pub(crate) element: ArrayCompoundElement,
    pub(crate) kind: ArrayExprKind,
    pub(crate) duplicate: u32,
    pub(crate) read: u32,
    pub(crate) op_bci: u32,
    pub(crate) narrow: Option<u32>,
    pub(crate) value_copy: u32,
    pub(crate) store: u32,
    pub(crate) consumer: u32,
    pub(crate) block: CanonicalBlockId,
    pub(crate) lvalue_dependencies: BTreeSet<u32>,
    pub(crate) rhs_dependencies: BTreeSet<u32>,
    pub(crate) postfix_iincs: Vec<u32>,
    pub(crate) owned_bcis: BTreeSet<u32>,
}

impl ArrayExprUpdate {
    pub(crate) fn all_quote_bcis(&self) -> Vec<u32> {
        let mut bcis = BTreeSet::new();
        bcis.extend(self.lvalue_dependencies.iter().copied());
        bcis.extend(self.rhs_dependencies.iter().copied());
        bcis.extend(self.postfix_iincs.iter().copied());
        bcis.extend([
            self.duplicate,
            self.read,
            self.op_bci,
            self.value_copy,
            self.store,
        ]);
        if let Some(narrow) = self.narrow {
            bcis.insert(narrow);
        }
        bcis.into_iter().collect()
    }
}

/// Only the verified copy instruction is hidden until the final store writes its complete update.
#[derive(Default)]
pub(crate) struct CompoundAssignments {
    pub(crate) updates: BTreeMap<u32, CompoundUpdate>,
    pub(crate) copies: BTreeSet<u32>,
    pub(crate) reads: BTreeSet<u32>,
    pub(crate) inline_values: BTreeSet<u32>,
    pub(crate) update_inline_bcis: BTreeMap<u32, BTreeSet<u32>>,
    pub(crate) update_postfix_iincs: BTreeMap<u32, Vec<u32>>,
    pub(crate) expr_updates: BTreeMap<ValueId, ArrayExprUpdate>,
    pub(crate) expr_owned: BTreeSet<u32>,
}

impl CompoundAssignments {
    pub(crate) fn prove(
        ssa: &SsaTable,
        operations: &Operations,
        fields: &field::Plan,
        return_type: Option<&Type>,
        budget: &mut Budget,
    ) -> Result<Self, StopReason> {
        let mut plan = Self::default();
        let mut effects = None;
        for block in ssa.blocks() {
            let instructions = block.instructions();
            for instruction in instructions {
                let at = instruction.bci();
                poll(budget, Some(at))?;
                charge(budget, CountedBudgetDimension::IrItems, 1, Some(at))?;
                if matches!(operations.get(at), Some(Operation::ArrayStore { .. }))
                    && ArrayCompoundElement::from_store_opcode(instruction.opcode()).is_some()
                    && let Some(expr_update) = prove_array_expr_update(
                        ssa,
                        operations,
                        fields,
                        return_type,
                        &mut effects,
                        block,
                        instruction,
                        budget,
                    )?
                {
                    let conflict = plan.copies.contains(&expr_update.duplicate)
                        || plan.copies.contains(&expr_update.value_copy)
                        || plan.reads.contains(&expr_update.read)
                        || plan.updates.contains_key(&expr_update.store)
                        || expr_update
                            .owned_bcis
                            .iter()
                            .any(|bci| plan.expr_owned.contains(bci));
                    if !conflict {
                        plan.copies.insert(expr_update.duplicate);
                        plan.copies.insert(expr_update.value_copy);
                        plan.reads.insert(expr_update.read);
                        plan.expr_owned
                            .extend(expr_update.owned_bcis.iter().copied());
                        plan.expr_updates
                            .insert(expr_update.saved_value, expr_update);
                        continue;
                    }
                }
                let update = match operations.get(at) {
                    Some(Operation::Field {
                        access: FieldAccess::Write,
                        ..
                    }) => prove_field_update(ssa, operations, fields, block, instruction, budget)?
                        .map(|(update, inline)| (update, inline, Vec::new())),
                    Some(Operation::ArrayStore { .. })
                        if ArrayCompoundElement::from_store_opcode(instruction.opcode())
                            .is_some() =>
                    {
                        prove_array_update(ssa, operations, fields, block, instruction, budget)?
                    }
                    _ => None,
                };
                if let Some((update, rhs_dependencies, postfix_iincs)) = update {
                    let duplicate = match update {
                        CompoundUpdate::Field { duplicate, .. }
                        | CompoundUpdate::Array { duplicate, .. } => duplicate,
                    };
                    if plan.copies.insert(duplicate) {
                        let read = match update {
                            CompoundUpdate::Field { read, .. }
                            | CompoundUpdate::Array { read, .. } => read,
                        };
                        plan.reads.insert(read);
                        plan.inline_values.extend(rhs_dependencies.iter().copied());
                        plan.update_inline_bcis.insert(at, rhs_dependencies);
                        if !postfix_iincs.is_empty() {
                            plan.update_postfix_iincs.insert(at, postfix_iincs);
                        }
                        plan.updates.insert(at, update);
                    }
                }
            }
        }
        Ok(plan)
    }

    pub(crate) fn update_at(&self, store: u32) -> Option<CompoundUpdate> {
        self.updates.get(&store).copied()
    }

    pub(crate) fn owns_copy(&self, bci: u32) -> bool {
        self.copies.contains(&bci)
    }

    pub(crate) fn owns_read(&self, bci: u32) -> bool {
        self.reads.contains(&bci)
    }

    pub(crate) fn keeps_inline(&self, bci: u32) -> bool {
        self.inline_values.contains(&bci)
    }

    pub(crate) fn expr_update_for_value(&self, value: ValueId) -> Option<&ArrayExprUpdate> {
        self.expr_updates.get(&value)
    }

    pub(crate) fn owns_expr_instruction(&self, bci: u32) -> bool {
        self.expr_owned.contains(&bci)
    }

    pub(crate) fn revoke_update(&mut self, store: u32) -> Option<u32> {
        let update = self.updates.remove(&store)?;
        let (duplicate, read) = match update {
            CompoundUpdate::Field {
                duplicate, read, ..
            }
            | CompoundUpdate::Array {
                duplicate, read, ..
            } => (duplicate, read),
        };
        self.copies.remove(&duplicate);
        self.reads.remove(&read);
        self.update_postfix_iincs.remove(&store);
        self.update_inline_bcis.remove(&store);
        self.inline_values.clear();
        for bcis in self.update_inline_bcis.values() {
            self.inline_values.extend(bcis.iter().copied());
        }
        Some(duplicate)
    }

    pub(crate) fn revoke_expr_update(&mut self, saved_value: ValueId) -> Option<u32> {
        let removed = self.expr_updates.remove(&saved_value)?;
        self.copies.remove(&removed.duplicate);
        self.copies.remove(&removed.value_copy);
        self.reads.remove(&removed.read);
        self.expr_owned.clear();
        for update in self.expr_updates.values() {
            self.expr_owned.extend(update.owned_bcis.iter().copied());
        }
        Some(removed.duplicate)
    }
}

pub(crate) fn prove_field_update(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    block: &jarde_jvm::method_ir::SsaBlock,
    store: &SsaInstruction,
    budget: &mut Budget,
) -> Result<Option<(CompoundUpdate, BTreeSet<u32>)>, StopReason> {
    let at = store.bci();
    let Some((written_field, write_shape)) = fields.claim(at) else {
        return Ok(None);
    };
    if store.opcode() != 0xb5
        || written_field.access != FieldAccess::Write
        || written_field.is_static
        || written_field.descriptor.0.as_slice() != b"I"
    {
        return Ok(None);
    }
    let (Some(receiver_copy), Some(sum)) = (write_shape.receiver, write_shape.value) else {
        return Ok(None);
    };
    let Some(add_bci) = definition_in_block(ssa, sum, block.block()) else {
        return Ok(None);
    };
    let Some(add) = instruction_in_block(block, add_bci) else {
        return Ok(None);
    };
    // The read-modify-write's one arithmetic step. Each spelling names the same single read and
    // single write the rest of this proof pins down.
    let update_op = match (add.opcode(), operations.get(add_bci)) {
        (
            0x60,
            Some(Operation::Arithmetic {
                op: ArithmeticOp::Add,
            }),
        ) => ArithmeticOp::Add,
        (
            0x64,
            Some(Operation::Arithmetic {
                op: ArithmeticOp::Subtract,
            }),
        ) => ArithmeticOp::Subtract,
        (
            0x68,
            Some(Operation::Arithmetic {
                op: ArithmeticOp::Multiply,
            }),
        ) => ArithmeticOp::Multiply,
        _ => return Ok(None),
    };
    let Some((old, rhs)) = two_stack_values(add) else {
        return Ok(None);
    };
    let Some(read_bci) = definition_in_block(ssa, old, block.block()) else {
        return Ok(None);
    };
    let Some(read) = instruction_in_block(block, read_bci) else {
        return Ok(None);
    };
    if read.opcode() != 0xb4 {
        return Ok(None);
    }
    let Some((read_field, read_shape)) = fields.claim(read_bci) else {
        return Ok(None);
    };
    if read_field.access != FieldAccess::Read
        || read_field.is_static
        || read_field.owner != written_field.owner
        || read_field.name != written_field.name
        || read_field.descriptor != written_field.descriptor
    {
        return Ok(None);
    }
    let Some(read_receiver) = read_shape.receiver else {
        return Ok(None);
    };
    let Some(duplicate_bci) = definition_in_block(ssa, read_receiver, block.block()) else {
        return Ok(None);
    };
    if definition_in_block(ssa, receiver_copy, block.block()) != Some(duplicate_bci) {
        return Ok(None);
    }
    let Some(duplicate) = instruction_in_block(block, duplicate_bci) else {
        return Ok(None);
    };
    if duplicate.opcode() != 0x59
        || !matches!(operations.get(duplicate_bci), Some(Operation::Duplicate))
    {
        return Ok(None);
    }
    let Some((_, receiver)) = single_stack_read(duplicate) else {
        return Ok(None);
    };
    let copies = stack_outputs(duplicate);
    if copies.len() != 2
        || copies[0].1 == copies[1].1
        || read_receiver != copies[1].1
        || receiver_copy != copies[0].1
    {
        return Ok(None);
    }
    let Some((_, old_read)) = one_stack_output(read) else {
        return Ok(None);
    };
    if old_read != old
        || !single_use_at(ssa, receiver, block.block(), duplicate_bci)
        || !single_use_at(ssa, copies[0].1, block.block(), at)
        || !single_use_at(ssa, copies[1].1, block.block(), read_bci)
        || !single_use_at(ssa, old, block.block(), add_bci)
        || !single_use_at(ssa, rhs, block.block(), add_bci)
        || !single_use_at(ssa, sum, block.block(), at)
    {
        return Ok(None);
    }
    let Some(duplicate_pos) = position_in_block(block, duplicate_bci) else {
        return Ok(None);
    };
    let Some(read_pos) = position_in_block(block, read_bci) else {
        return Ok(None);
    };
    let Some(add_pos) = position_in_block(block, add_bci) else {
        return Ok(None);
    };
    let Some(store_pos) = position_in_block(block, at) else {
        return Ok(None);
    };
    if read_pos != duplicate_pos + 1 || !(read_pos < add_pos && add_pos + 1 == store_pos) {
        return Ok(None);
    }
    let mut receiver_dependencies = BTreeSet::new();
    let receiver_context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: 0,
        end: duplicate_pos,
    };
    if !collect_expression_bcis(
        &receiver_context,
        receiver,
        &mut receiver_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !dependency_uses_stay_within(
        ssa,
        block,
        &receiver_dependencies,
        duplicate_bci,
        budget,
    )? || !dependencies_fill_prefix(block, duplicate_pos, &receiver_dependencies, budget)?
    {
        return Ok(None);
    }
    let mut rhs_dependencies = BTreeSet::new();
    let rhs_context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: read_pos + 1,
        end: add_pos,
    };
    if !collect_expression_bcis(
        &rhs_context,
        rhs,
        &mut rhs_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !dependency_uses_stay_within(ssa, block, &rhs_dependencies, add_bci, budget)?
        || !interval_is_expression(block, read_pos + 1, add_pos, &rhs_dependencies, budget)?
    {
        return Ok(None);
    }
    Ok(Some((
        CompoundUpdate::Field {
            receiver,
            rhs,
            duplicate: duplicate_bci,
            read: read_bci,
            add: add_bci,
            op: update_op,
        },
        rhs_dependencies,
    )))
}

pub(crate) fn copy_source(instruction: &SsaInstruction, output: ValueId) -> Option<ValueId> {
    instruction
        .copies()
        .iter()
        .find_map(|(copied_out, copied_in)| (*copied_out == output).then_some(*copied_in))
}

/// Verify Form-1 `dup2` (0x5c) at any base stack depth `d0 >= 0`:
/// 2 inputs `[array, index]` (ref, int) -> 4 distinct outputs `[arr0, idx0, arr1, idx1]`
/// with frame-verified `copies()` wiring matching `[array, index, array, index]`.
pub(crate) fn verify_dup2_copy(
    ssa: &SsaTable,
    duplicate: &SsaInstruction,
) -> Option<(ValueId, ValueId, ValueId, ValueId, ValueId, ValueId)> {
    if duplicate.opcode() != 0x5c {
        return None;
    }
    let duplicate_operands = stack_operands(duplicate);
    let [(_, array), (_, index)] = duplicate_operands.as_slice() else {
        return None;
    };
    let (array, index) = (*array, *index);
    if !matches!(ssa.value(array).ty(), Value::Ref(_)) || ssa.value(index).ty() != &Value::Int {
        return None;
    }
    let copies = stack_outputs(duplicate);
    let [(d0, arr0), (d1, idx0), (d2, arr1), (d3, idx1)] = copies.as_slice() else {
        return None;
    };
    let (arr0, idx0, arr1, idx1) = (*arr0, *idx0, *arr1, *idx1);
    if *d1 != d0.saturating_add(1)
        || *d2 != d0.saturating_add(2)
        || *d3 != d0.saturating_add(3)
        || arr0 == idx0
        || arr0 == arr1
        || arr0 == idx1
        || idx0 == arr1
        || idx0 == idx1
        || arr1 == idx1
        || duplicate.copies().len() != 4
        || copy_source(duplicate, arr0) != Some(array)
        || copy_source(duplicate, idx0) != Some(index)
        || copy_source(duplicate, arr1) != Some(array)
        || copy_source(duplicate, idx1) != Some(index)
    {
        return None;
    }
    Some((array, index, arr0, idx0, arr1, idx1))
}

/// Recognize adjacent `(iload s, iinc s, ±1)` postfix pairs inside `[start..end)` whose `iload`
/// belongs to `expr_bcis`. Returns `(load_bci, iinc_bci)` pairs that satisfy single-use stack
/// output, identical local SSA read `old`, no intervening uses of `updated` before `consumer`,
/// and no non-expression gap instructions between `iinc` and `consumer`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_postfix_pairs_in_interval(
    ssa: &SsaTable,
    operations: &Operations,
    block: &jarde_jvm::method_ir::SsaBlock,
    start: usize,
    end: usize,
    terminal_bci: u32,
    expr_bcis: &BTreeSet<u32>,
    budget: &mut Budget,
) -> Result<Vec<(u32, u32)>, StopReason> {
    let instructions = block.instructions();
    let mut pairs = Vec::new();
    for &load_bci in expr_bcis {
        poll(budget, Some(load_bci))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(load_bci))?;
        let Some(Operation::Load { slot }) = operations.get(load_bci) else {
            continue;
        };
        let slot = *slot;
        let Some(load_pos) = position_in_block(block, load_bci) else {
            continue;
        };
        if load_pos < start || load_pos + 1 >= end {
            continue;
        }
        let load_inst = &instructions[load_pos];
        let inc_pos = load_pos + 1;
        let inc_inst = &instructions[inc_pos];
        let inc_bci = inc_inst.bci();
        if !matches!(
            operations.get(inc_bci),
            Some(Operation::Increment {
                slot: inc_slot,
                amount,
            }) if *inc_slot == slot && (*amount == 1 || *amount == -1)
        ) {
            continue;
        }
        let (Some(old), Some((_, loaded))) =
            (local_read(load_inst, slot), one_stack_output(load_inst))
        else {
            continue;
        };
        let (Some(inc_read), Some(updated)) =
            (local_read(inc_inst, slot), local_write(inc_inst, slot))
        else {
            continue;
        };
        if inc_read != old {
            continue;
        }
        let [usage] = ssa.value(loaded).uses() else {
            continue;
        };
        let Some(consumer_bci) = usage.bci() else {
            continue;
        };
        if usage.block() != block.block()
            || (consumer_bci != terminal_bci && !expr_bcis.contains(&consumer_bci))
        {
            continue;
        }
        let Some(consumer_pos) = position_in_block(block, consumer_bci) else {
            continue;
        };
        if consumer_pos <= inc_pos || consumer_pos > end {
            continue;
        }
        let mut updated_used_before_consumer = false;
        for use_ in ssa.value(updated).uses() {
            poll(budget, use_.bci())?;
            charge(budget, CountedBudgetDimension::IrItems, 1, use_.bci())?;
            if use_.block() == block.block()
                && use_
                    .bci()
                    .is_some_and(|bci| bci > inc_bci && bci < consumer_bci)
            {
                updated_used_before_consumer = true;
                break;
            }
        }
        if updated_used_before_consumer {
            continue;
        }
        let mut gap_clean = true;
        for mid in &instructions[inc_pos + 1..consumer_pos] {
            poll(budget, Some(mid.bci()))?;
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(mid.bci()))?;
            if !expr_bcis.contains(&mid.bci()) {
                gap_clean = false;
                break;
            }
        }
        if !gap_clean {
            continue;
        }
        pairs.push((load_bci, inc_bci));
    }
    Ok(pairs)
}

/// Verify Category-1 `dup_x2` (0x5b, Form 1) or Category-2 `dup2_x2` (0x5e, Form 2) at any base
/// stack depth `d0 >= 0`:
/// 3 inputs `[array, index, value]` -> 4 distinct outputs `[saved, arr_out, idx_out, val_use]`
/// with frame-verified `copies()` wiring `[value, array, index, value]`.
///
/// Rejects `dup2_x2` Forms 1, 3, and 4, `dup_x2` Form 2, and any mismatched SSA copy wiring.
pub(crate) fn verify_value_copy(
    ssa: &SsaTable,
    copy: &SsaInstruction,
    element: ArrayCompoundElement,
    expected_array: ValueId,
    expected_index: ValueId,
    expected_value: ValueId,
) -> Option<(ValueId, ValueId, ValueId, ValueId)> {
    if copy.opcode() != element.expr_copy_opcode() {
        return None;
    }
    let inputs = stack_operands(copy);
    let [(_, in_arr), (_, in_idx), (_, in_val)] = inputs.as_slice() else {
        return None;
    };
    if *in_arr != expected_array
        || *in_idx != expected_index
        || *in_val != expected_value
        || !matches!(ssa.value(expected_array).ty(), Value::Ref(_))
        || ssa.value(expected_index).ty() != &Value::Int
        || ssa.value(expected_value).ty() != &element.ssa_value_type()
    {
        return None;
    }
    let outputs = stack_outputs(copy);
    let [(d0, saved), (d1, out_arr), (d2, out_idx), (d3, out_use)] = outputs.as_slice() else {
        return None;
    };
    let (saved, out_arr, out_idx, out_use) = (*saved, *out_arr, *out_idx, *out_use);
    let saved_width = if element.is_category_two() { 2 } else { 1 };
    if *d1 != d0.saturating_add(saved_width)
        || *d2 != d0.saturating_add(saved_width + 1)
        || *d3 != d0.saturating_add(saved_width + 2)
        || saved == out_arr
        || saved == out_idx
        || saved == out_use
        || out_arr == out_idx
        || out_arr == out_use
        || out_idx == out_use
        || copy.copies().len() != 4
        || copy_source(copy, saved) != Some(expected_value)
        || copy_source(copy, out_arr) != Some(expected_array)
        || copy_source(copy, out_idx) != Some(expected_index)
        || copy_source(copy, out_use) != Some(expected_value)
    {
        return None;
    }
    Some((saved, out_arr, out_idx, out_use))
}

/// Whether one instruction between `xastore` and its consumer `C` is strictly pure and cannot
/// observe or reorder effects, local writes, or heap/array state.
pub(crate) fn is_pure_between_store_and_consumer(operations: &Operations, bci: u32) -> bool {
    match operations.get(bci) {
        Some(
            Operation::Push(_)
            | Operation::Load { .. }
            | Operation::Shift { .. }
            | Operation::Bitwise { .. }
            | Operation::Negate
            | Operation::PrimitiveConversion { .. }
            | Operation::InstanceOf { .. },
        ) => true,
        Some(Operation::Arithmetic { op }) => matches!(
            op,
            ArithmeticOp::Add | ArithmeticOp::Subtract | ArithmeticOp::Multiply
        ),
        _ => false,
    }
}

/// Prove an expression-position array prefix (`++a[i]`/`--a[i]`), postfix (`a[i]++`/`a[i]--`), or
/// value-producing compound assignment (`(a[i] op= rhs)`) for any of the 7 numeric primitive array
/// types using Cat-1 `dup_x2` (0x5b) or Cat-2 `dup2_x2` Form 2 (0x5e).
#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_array_expr_update<'a>(
    ssa: &'a SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    return_type: Option<&Type>,
    effects: &mut Option<
        BTreeMap<(CanonicalBlockId, u32), &'a jarde_jvm::method_ir::CanonicalInstructionEffect>,
    >,
    block: &jarde_jvm::method_ir::SsaBlock,
    store: &SsaInstruction,
    budget: &mut Budget,
) -> Result<Option<ArrayExprUpdate>, StopReason> {
    let store_bci = store.bci();
    let Some(element) = ArrayCompoundElement::from_store_opcode(store.opcode()) else {
        return Ok(None);
    };
    if !element.matches_store_operation(operations.get(store_bci)) {
        return Ok(None);
    }
    let store_operands = stack_operands(store);
    let [(_, array_store), (_, index_store), (_, stored_value)] = store_operands.as_slice() else {
        return Ok(None);
    };
    let (array_store, index_store, stored_value) = (*array_store, *index_store, *stored_value);
    let Some(copy_bci) = definition_in_block(ssa, array_store, block.block()) else {
        return Ok(None);
    };
    if definition_in_block(ssa, index_store, block.block()) != Some(copy_bci) {
        return Ok(None);
    }
    let Some(copy) = instruction_in_block(block, copy_bci) else {
        return Ok(None);
    };
    // Cheap O(1) fast-exit before any extra budget charges: ordinary statement-position `dup2`
    // updates and plain array stores do not feed `array_store` from `dup_x2`/`dup2_x2`.
    if copy.opcode() != element.expr_copy_opcode() {
        return Ok(None);
    }
    let Some(copy_pos) = position_in_block(block, copy_bci) else {
        return Ok(None);
    };
    let Some(store_pos) = position_in_block(block, store_bci) else {
        return Ok(None);
    };
    if copy_pos >= store_pos {
        return Ok(None);
    }
    poll(budget, Some(store_bci))?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        1,
        Some(store_bci),
    )?;
    let copy_inputs = stack_operands(copy);
    let [(_, copy_in_arr), (_, copy_in_idx), (_, copy_in_val)] = copy_inputs.as_slice() else {
        return Ok(None);
    };
    let (copy_in_arr, copy_in_idx, copy_in_val) = (*copy_in_arr, *copy_in_idx, *copy_in_val);
    let Some((saved_value, out_arr, out_idx, out_use)) =
        verify_value_copy(ssa, copy, element, copy_in_arr, copy_in_idx, copy_in_val)
    else {
        return Ok(None);
    };
    if out_arr != array_store
        || out_idx != index_store
        || !single_use_at_with_budget(ssa, out_arr, block.block(), store_bci, budget)?
        || !single_use_at_with_budget(ssa, out_idx, block.block(), store_bci, budget)?
        || !single_use_at_with_budget(ssa, copy_in_arr, block.block(), copy_bci, budget)?
        || !single_use_at_with_budget(ssa, copy_in_idx, block.block(), copy_bci, budget)?
        || !single_use_at_with_budget(ssa, copy_in_val, block.block(), copy_bci, budget)?
    {
        return Ok(None);
    }
    let Some(duplicate_bci) = definition_in_block(ssa, copy_in_arr, block.block()) else {
        return Ok(None);
    };
    if definition_in_block(ssa, copy_in_idx, block.block()) != Some(duplicate_bci) {
        return Ok(None);
    }
    let Some(duplicate) = instruction_in_block(block, duplicate_bci) else {
        return Ok(None);
    };
    let Some((array, index, arr_store_copy, idx_store_copy, arr_read_copy, idx_read_copy)) =
        verify_dup2_copy(ssa, duplicate)
    else {
        return Ok(None);
    };
    if copy_in_arr != arr_store_copy
        || copy_in_idx != idx_store_copy
        || array_of_value(ssa, operations, array, 0) != Some((element.as_type(), 1))
        || !single_use_at_with_budget(ssa, array, block.block(), duplicate_bci, budget)?
        || !single_use_at_with_budget(ssa, index, block.block(), duplicate_bci, budget)?
    {
        return Ok(None);
    }
    let Some(duplicate_pos) = position_in_block(block, duplicate_bci) else {
        return Ok(None);
    };
    let read_pos = duplicate_pos + 1;
    let Some(read) = block.instructions().get(read_pos) else {
        return Ok(None);
    };
    let read_bci = read.bci();
    if read.opcode() != element.load_opcode()
        || !element.matches_load_operation(operations.get(read_bci))
    {
        return Ok(None);
    }
    let read_operands = stack_operands(read);
    let [(_, array_read), (_, index_read)] = read_operands.as_slice() else {
        return Ok(None);
    };
    if *array_read != arr_read_copy
        || *index_read != idx_read_copy
        || !single_use_at_with_budget(ssa, arr_read_copy, block.block(), read_bci, budget)?
        || !single_use_at_with_budget(ssa, idx_read_copy, block.block(), read_bci, budget)?
    {
        return Ok(None);
    }
    let Some((_, old_read)) = one_stack_output(read) else {
        return Ok(None);
    };
    if ssa.value(old_read).ty() != &element.ssa_value_type() {
        return Ok(None);
    }

    let mut postfix_iincs = Vec::new();
    let mut postfix_loads = BTreeSet::new();
    let (kind, op_bci, narrow_bci, rhs_dependencies) = if copy_pos + 1 == store_pos {
        // Pattern 2 (Prefix `++a[i]`/`--a[i]` or expression-position compound `(a[i] op= rhs)`):
        // `dup2; *aload; <rhs>; <op>; [i2b|i2s|i2c]; dup_x2|dup2_x2; *astore`.
        // Narrow types MUST place `i2b`/`i2s`/`i2c` BEFORE `dup_x2` so the returned value is
        // truncated identically to the stored element.
        if stored_value != out_use
            || !single_use_at_with_budget(ssa, out_use, block.block(), store_bci, budget)?
        {
            return Ok(None);
        }
        let (op_result, narrow_bci, op_expected_next_pos) =
            if let Some((narrow_opcode, narrow_target)) = element.narrow_spec() {
                let Some(narrow_bci) = definition_in_block(ssa, copy_in_val, block.block()) else {
                    return Ok(None);
                };
                let Some(narrow_pos) = position_in_block(block, narrow_bci) else {
                    return Ok(None);
                };
                if narrow_pos + 1 != copy_pos {
                    return Ok(None);
                }
                let narrow_inst = &block.instructions()[narrow_pos];
                if narrow_inst.opcode() != narrow_opcode
                    || !matches!(
                        operations.get(narrow_bci),
                        Some(Operation::PrimitiveConversion {
                            source: Type::Int,
                            target,
                        }) if *target == narrow_target
                    )
                {
                    return Ok(None);
                }
                let Some((_, narrow_input)) = single_stack_read(narrow_inst) else {
                    return Ok(None);
                };
                if !single_use_at_with_budget(ssa, narrow_input, block.block(), narrow_bci, budget)?
                {
                    return Ok(None);
                }
                (narrow_input, Some(narrow_bci), narrow_pos)
            } else {
                (copy_in_val, None, copy_pos)
            };
        let Some(op_bci) = definition_in_block(ssa, op_result, block.block()) else {
            return Ok(None);
        };
        let Some(op_pos) = position_in_block(block, op_bci) else {
            return Ok(None);
        };
        if !(read_pos < op_pos && op_pos + 1 == op_expected_next_pos) {
            return Ok(None);
        }
        let op_inst = &block.instructions()[op_pos];
        let Some(op) = element.compound_op(op_inst.opcode(), operations.get(op_bci)) else {
            return Ok(None);
        };
        let Some((old, rhs)) = two_stack_values(op_inst) else {
            return Ok(None);
        };
        if old != old_read
            || ssa.value(rhs).ty() != &element.rhs_ssa_value_type(op)
            || !single_use_at_with_budget(ssa, old, block.block(), op_bci, budget)?
            || !single_use_at_with_budget(ssa, rhs, block.block(), op_bci, budget)?
        {
            return Ok(None);
        }
        let mut rhs_deps = BTreeSet::new();
        let rhs_context = ExpressionBciContext {
            ssa,
            operations,
            fields,
            block,
            start: read_pos + 1,
            end: op_pos,
        };
        if !collect_expression_bcis(
            &rhs_context,
            rhs,
            &mut rhs_deps,
            &mut BTreeSet::new(),
            budget,
            0,
        )? {
            return Ok(None);
        }
        let rhs_postfix = collect_postfix_pairs_in_interval(
            ssa,
            operations,
            block,
            read_pos + 1,
            op_pos,
            op_bci,
            &rhs_deps,
            budget,
        )?;
        let mut rhs_interval = rhs_deps.clone();
        for (load_bci, inc_bci) in &rhs_postfix {
            postfix_loads.insert(*load_bci);
            postfix_iincs.push(*inc_bci);
            rhs_interval.insert(*inc_bci);
        }
        if !dependency_uses_stay_within(ssa, block, &rhs_deps, op_bci, budget)?
            || !interval_is_expression(block, read_pos + 1, op_pos, &rhs_interval, budget)?
        {
            return Ok(None);
        }
        let kind = if rhs_deps.len() == 1
            && rhs_postfix.is_empty()
            && matches!(op, AssignOp::Add | AssignOp::Subtract)
            && rhs_deps
                .iter()
                .next()
                .is_some_and(|bci| element.is_unit_constant(operations.get(*bci)))
        {
            ArrayExprKind::Prefix(if op == AssignOp::Add {
                PostfixDirection::Increment
            } else {
                PostfixDirection::Decrement
            })
        } else {
            ArrayExprKind::Compound { rhs, op }
        };
        (kind, op_bci, narrow_bci, rhs_deps)
    } else {
        // Pattern 1 (Postfix `a[i]++`/`a[i]--`):
        // `dup2; *aload; dup_x2|dup2_x2; <const_1>; *add|*sub; [i2b|i2s|i2c]; *astore`.
        // Narrow types MUST place `dup_x2` BEFORE `i2b`/`i2s`/`i2c` (copying the old element
        // value) and `i2b`/`i2s`/`i2c` immediately before `*astore`.
        if read_pos + 1 != copy_pos || copy_in_val != old_read {
            return Ok(None);
        }
        let (op_result, narrow_bci, op_expected_next_pos) =
            if let Some((narrow_opcode, narrow_target)) = element.narrow_spec() {
                let Some(narrow_bci) = definition_in_block(ssa, stored_value, block.block()) else {
                    return Ok(None);
                };
                let Some(narrow_pos) = position_in_block(block, narrow_bci) else {
                    return Ok(None);
                };
                if narrow_pos + 1 != store_pos {
                    return Ok(None);
                }
                let narrow_inst = &block.instructions()[narrow_pos];
                if narrow_inst.opcode() != narrow_opcode
                    || !matches!(
                        operations.get(narrow_bci),
                        Some(Operation::PrimitiveConversion {
                            source: Type::Int,
                            target,
                        }) if *target == narrow_target
                    )
                    || !single_use_at_with_budget(
                        ssa,
                        stored_value,
                        block.block(),
                        store_bci,
                        budget,
                    )?
                {
                    return Ok(None);
                }
                let Some((_, narrow_input)) = single_stack_read(narrow_inst) else {
                    return Ok(None);
                };
                if !single_use_at_with_budget(ssa, narrow_input, block.block(), narrow_bci, budget)?
                {
                    return Ok(None);
                }
                (narrow_input, Some(narrow_bci), narrow_pos)
            } else {
                if !single_use_at_with_budget(ssa, stored_value, block.block(), store_bci, budget)?
                {
                    return Ok(None);
                }
                (stored_value, None, store_pos)
            };
        let Some(op_bci) = definition_in_block(ssa, op_result, block.block()) else {
            return Ok(None);
        };
        let Some(op_pos) = position_in_block(block, op_bci) else {
            return Ok(None);
        };
        let one_pos = copy_pos + 1;
        if one_pos + 1 != op_pos || op_pos + 1 != op_expected_next_pos {
            return Ok(None);
        }
        let one_inst = &block.instructions()[one_pos];
        let one_bci = one_inst.bci();
        if !element.is_unit_constant(operations.get(one_bci)) {
            return Ok(None);
        }
        let Some((_, one_value)) = one_stack_output(one_inst) else {
            return Ok(None);
        };
        let op_inst = &block.instructions()[op_pos];
        let direction = match element.compound_op(op_inst.opcode(), operations.get(op_bci)) {
            Some(AssignOp::Add) => PostfixDirection::Increment,
            Some(AssignOp::Subtract) => PostfixDirection::Decrement,
            _ => return Ok(None),
        };
        let Some((old_copy, increment)) = two_stack_values(op_inst) else {
            return Ok(None);
        };
        if old_copy != out_use
            || increment != one_value
            || !single_use_at_with_budget(ssa, out_use, block.block(), op_bci, budget)?
            || !single_use_at_with_budget(ssa, one_value, block.block(), op_bci, budget)?
        {
            return Ok(None);
        }
        let mut rhs_deps = BTreeSet::new();
        rhs_deps.insert(one_bci);
        (
            ArrayExprKind::Postfix(direction),
            op_bci,
            narrow_bci,
            rhs_deps,
        )
    };

    // Prove the uninterrupted array/index prefix before `dup2`.
    let mut array_dependencies = BTreeSet::new();
    let mut index_dependencies = BTreeSet::new();
    let lvalue_context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: 0,
        end: duplicate_pos,
    };
    if !collect_expression_bcis(
        &lvalue_context,
        array,
        &mut array_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !collect_expression_bcis(
        &lvalue_context,
        index,
        &mut index_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? {
        return Ok(None);
    }
    let array_postfix = collect_postfix_pairs_in_interval(
        ssa,
        operations,
        block,
        0,
        duplicate_pos,
        duplicate_bci,
        &array_dependencies,
        budget,
    )?;
    let index_postfix = collect_postfix_pairs_in_interval(
        ssa,
        operations,
        block,
        0,
        duplicate_pos,
        duplicate_bci,
        &index_dependencies,
        budget,
    )?;
    let mut array_interval = array_dependencies.clone();
    let mut index_interval = index_dependencies.clone();
    for (load_bci, inc_bci) in array_postfix {
        postfix_loads.insert(load_bci);
        postfix_iincs.push(inc_bci);
        array_interval.insert(inc_bci);
    }
    for (load_bci, inc_bci) in index_postfix {
        postfix_loads.insert(load_bci);
        postfix_iincs.push(inc_bci);
        index_interval.insert(inc_bci);
    }
    if !array_interval.is_disjoint(&index_interval)
        || !dependencies_precede(&array_interval, &index_interval, block)
    {
        return Ok(None);
    }
    let lvalue_dependencies: BTreeSet<u32> = array_dependencies
        .union(&index_dependencies)
        .copied()
        .collect();
    let lvalue_interval: BTreeSet<u32> = array_interval.union(&index_interval).copied().collect();
    if !expression_values_have_single_use(ssa, block, &lvalue_dependencies, duplicate_bci, budget)?
        || !dependency_uses_stay_within(ssa, block, &lvalue_interval, duplicate_bci, budget)?
        || !dependencies_fill_prefix(block, duplicate_pos, &lvalue_interval, budget)?
    {
        return Ok(None);
    }

    // Bounded single-use same-block consumer `C` for `saved_value`.
    let uses = ssa.value(saved_value).uses();
    for usage in uses {
        poll(budget, usage.bci())?;
        charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
    }
    let [consumer_usage] = uses else {
        return Ok(None);
    };
    let Some(consumer_bci) = consumer_usage.bci() else {
        return Ok(None);
    };
    if consumer_usage.block() != block.block() {
        return Ok(None);
    }
    let Some(consumer_pos) = position_in_block(block, consumer_bci) else {
        return Ok(None);
    };
    if consumer_pos <= store_pos {
        return Ok(None);
    }
    let consumer_inst = &block.instructions()[consumer_pos];
    if !consumer_inst.copies().is_empty() {
        return Ok(None);
    }
    let admitted_consumer = match operations.get(consumer_bci) {
        Some(Operation::Return) => {
            consumer_pos == store_pos + 1
                && return_type.is_some_and(|rt| element.return_compatible(rt))
                && stack_operands(consumer_inst).len() == 1
        }
        Some(
            Operation::Store { .. }
            | Operation::Invoke(_)
            | Operation::Arithmetic { .. }
            | Operation::Shift { .. }
            | Operation::Bitwise { .. }
            | Operation::Negate
            | Operation::Comparison { .. }
            | Operation::NumericComparison { .. }
            | Operation::ArrayStore { .. }
            | Operation::ArrayLoad
            | Operation::ArrayElementLoad { .. },
        ) => true,
        Some(Operation::Field {
            access: FieldAccess::Write,
            ..
        }) => fields
            .claim(consumer_bci)
            .is_some_and(|(_, shape)| shape.writes()),
        _ => false,
    };
    if !admitted_consumer {
        return Ok(None);
    }

    // Strict direct evaluation-order gate: no independent effect or local/array write may run
    // between `xastore` and `C`.
    for mid in &block.instructions()[store_pos + 1..consumer_pos] {
        poll(budget, Some(mid.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(mid.bci()),
        )?;
        if !is_pure_between_store_and_consumer(operations, mid.bci()) {
            return Ok(None);
        }
    }

    // Handler-boundary match: moving the array update into `C`'s expression cannot cross any
    // try/catch exception-table boundary.
    if effects.is_none() {
        *effects = Some(index_postfix_effects(ssa, budget)?);
    }
    let effect_map = effects.as_ref().expect("effects index built");
    let Some(consumer_effect) = effect_map.get(&(block.block().clone(), consumer_bci)) else {
        return Ok(None);
    };
    let expected_handlers = consumer_effect.handlers();
    let mut all_checked = BTreeSet::new();
    all_checked.extend(lvalue_interval.iter().copied());
    all_checked.extend(rhs_dependencies.iter().copied());
    all_checked.extend(postfix_iincs.iter().copied());
    all_checked.extend([duplicate_bci, read_bci, op_bci, copy_bci, store_bci]);
    if let Some(narrow) = narrow_bci {
        all_checked.insert(narrow);
    }
    for bci in &all_checked {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(*bci))?;
        let Some(effect) = effect_map.get(&(block.block().clone(), *bci)) else {
            return Ok(None);
        };
        if effect.handlers() != expected_handlers {
            return Ok(None);
        }
    }

    // Owned BCIs suppressed from standalone statement emission and deferred binding.
    // Deliberately exclude postfix `(iload, iinc)` pairs so `prove_local_snapshots` absorbs them.
    let mut owned_bcis = BTreeSet::new();
    for bci in lvalue_dependencies
        .iter()
        .chain(rhs_dependencies.iter())
        .copied()
    {
        if !postfix_loads.contains(&bci) {
            owned_bcis.insert(bci);
        }
    }
    owned_bcis.extend([duplicate_bci, read_bci, op_bci, copy_bci, store_bci]);
    if let Some(narrow) = narrow_bci {
        owned_bcis.insert(narrow);
    }
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        u64::try_from(owned_bcis.len()).unwrap_or(u64::MAX),
        Some(store_bci),
    )?;
    Ok(Some(ArrayExprUpdate {
        saved_value,
        array,
        index,
        element,
        kind,
        duplicate: duplicate_bci,
        read: read_bci,
        op_bci,
        narrow: narrow_bci,
        value_copy: copy_bci,
        store: store_bci,
        consumer: consumer_bci,
        block: block.block().clone(),
        lvalue_dependencies,
        rhs_dependencies,
        postfix_iincs,
        owned_bcis,
    }))
}

pub(crate) type ProvedArrayUpdate = (CompoundUpdate, BTreeSet<u32>, Vec<u32>);

pub(crate) fn prove_array_update(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    block: &jarde_jvm::method_ir::SsaBlock,
    store: &SsaInstruction,
    budget: &mut Budget,
) -> Result<Option<ProvedArrayUpdate>, StopReason> {
    let at = store.bci();
    let Some(element) = ArrayCompoundElement::from_store_opcode(store.opcode()) else {
        return Ok(None);
    };
    if !element.matches_store_operation(operations.get(at)) {
        return Ok(None);
    }
    let store_operands = stack_operands(store);
    let [(_, array_store), (_, index_store), (_, stored_value)] = store_operands.as_slice() else {
        return Ok(None);
    };
    let (array_store, index_store, stored_value) = (*array_store, *index_store, *stored_value);
    // Narrow primitive elements (`byte`, `short`, `char`) require the exact matching narrowing
    // conversion (`i2b`, `i2s`, `i2c`) between the int-category operator and the array store.
    let (op_result, narrow_bci) =
        if let Some((narrow_opcode, narrow_target)) = element.narrow_spec() {
            let Some(narrow_bci) = definition_in_block(ssa, stored_value, block.block()) else {
                return Ok(None);
            };
            let Some(narrow_inst) = instruction_in_block(block, narrow_bci) else {
                return Ok(None);
            };
            if narrow_inst.opcode() != narrow_opcode
                || !matches!(
                    operations.get(narrow_bci),
                    Some(Operation::PrimitiveConversion {
                        source: Type::Int,
                        target,
                    }) if *target == narrow_target
                )
                || !single_use_at(ssa, stored_value, block.block(), at)
            {
                return Ok(None);
            }
            let Some((_, narrow_input)) = single_stack_read(narrow_inst) else {
                return Ok(None);
            };
            if !single_use_at(ssa, narrow_input, block.block(), narrow_bci) {
                return Ok(None);
            }
            (narrow_input, Some(narrow_bci))
        } else {
            (stored_value, None)
        };
    // The dup2 store-copy is not a type source: aaload leaves its row reference Unknown in the
    // verifier frame, and the copied ValueId keeps that conservative type. Prove the exact array
    // element type from the original array value below; array_of_value follows the aaload source
    // and lowers nested ranks by one. The four exact dup2 outputs and their unique read/store
    // consumers still close identity.
    let Some(op_bci) = definition_in_block(ssa, op_result, block.block()) else {
        return Ok(None);
    };
    let Some(op_inst) = instruction_in_block(block, op_bci) else {
        return Ok(None);
    };
    let Some(op) = element.compound_op(op_inst.opcode(), operations.get(op_bci)) else {
        return Ok(None);
    };
    let Some((old, rhs)) = two_stack_values(op_inst) else {
        return Ok(None);
    };
    if ssa.value(old).ty() != &element.ssa_value_type()
        || ssa.value(rhs).ty() != &element.rhs_ssa_value_type(op)
    {
        return Ok(None);
    }
    let Some(read_bci) = definition_in_block(ssa, old, block.block()) else {
        return Ok(None);
    };
    let Some(read) = instruction_in_block(block, read_bci) else {
        return Ok(None);
    };
    if read.opcode() != element.load_opcode()
        || !element.matches_load_operation(operations.get(read_bci))
    {
        return Ok(None);
    }
    let read_operands = stack_operands(read);
    let [(_, array_read), (_, index_read)] = read_operands.as_slice() else {
        return Ok(None);
    };
    let (array_read, index_read) = (*array_read, *index_read);
    let Some(duplicate_bci) = definition_in_block(ssa, array_read, block.block()) else {
        return Ok(None);
    };
    if definition_in_block(ssa, index_read, block.block()) != Some(duplicate_bci) {
        return Ok(None);
    }
    let Some(duplicate) = instruction_in_block(block, duplicate_bci) else {
        return Ok(None);
    };
    let Some((array, index, arr_store_copy, idx_store_copy, arr_read_copy, idx_read_copy)) =
        verify_dup2_copy(ssa, duplicate)
    else {
        return Ok(None);
    };
    if array_of_value(ssa, operations, array, 0) != Some((element.as_type(), 1))
        || array_read != arr_read_copy
        || index_read != idx_read_copy
    {
        return Ok(None);
    }
    let Some((_, old_read)) = one_stack_output(read) else {
        return Ok(None);
    };
    if old_read != old
        || !single_use_at(ssa, array, block.block(), duplicate_bci)
        || !single_use_at(ssa, index, block.block(), duplicate_bci)
        || !single_use_at(ssa, arr_read_copy, block.block(), read_bci)
        || !single_use_at(ssa, idx_read_copy, block.block(), read_bci)
        || !single_use_at(ssa, old, block.block(), op_bci)
        || !single_use_at(ssa, rhs, block.block(), op_bci)
        || definition_in_block(ssa, array_store, block.block()) != Some(duplicate_bci)
        || definition_in_block(ssa, index_store, block.block()) != Some(duplicate_bci)
        || array_store != arr_store_copy
        || index_store != idx_store_copy
        || !single_use_at(ssa, arr_store_copy, block.block(), at)
        || !single_use_at(ssa, idx_store_copy, block.block(), at)
        || (narrow_bci.is_none() && !single_use_at(ssa, op_result, block.block(), at))
    {
        return Ok(None);
    }
    let Some(duplicate_pos) = position_in_block(block, duplicate_bci) else {
        return Ok(None);
    };
    let Some(read_pos) = position_in_block(block, read_bci) else {
        return Ok(None);
    };
    let Some(op_pos) = position_in_block(block, op_bci) else {
        return Ok(None);
    };
    let Some(store_pos) = position_in_block(block, at) else {
        return Ok(None);
    };
    if read_pos != duplicate_pos + 1 || !(read_pos < op_pos) {
        return Ok(None);
    }
    if let Some(narrow_bci) = narrow_bci {
        let Some(narrow_pos) = position_in_block(block, narrow_bci) else {
            return Ok(None);
        };
        if op_pos + 1 != narrow_pos || narrow_pos + 1 != store_pos {
            return Ok(None);
        }
    } else if op_pos + 1 != store_pos {
        return Ok(None);
    }
    let mut array_dependencies = BTreeSet::new();
    let mut index_dependencies = BTreeSet::new();
    let lvalue_context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: 0,
        end: duplicate_pos,
    };
    if !collect_expression_bcis(
        &lvalue_context,
        array,
        &mut array_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !collect_expression_bcis(
        &lvalue_context,
        index,
        &mut index_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? {
        return Ok(None);
    }
    let mut postfix_iincs = Vec::new();
    let array_postfix = collect_postfix_pairs_in_interval(
        ssa,
        operations,
        block,
        0,
        duplicate_pos,
        duplicate_bci,
        &array_dependencies,
        budget,
    )?;
    let index_postfix = collect_postfix_pairs_in_interval(
        ssa,
        operations,
        block,
        0,
        duplicate_pos,
        duplicate_bci,
        &index_dependencies,
        budget,
    )?;
    for (_, inc_bci) in array_postfix {
        array_dependencies.insert(inc_bci);
        postfix_iincs.push(inc_bci);
    }
    for (_, inc_bci) in index_postfix {
        index_dependencies.insert(inc_bci);
        postfix_iincs.push(inc_bci);
    }
    if array_dependencies
        .iter()
        .any(|bci| index_dependencies.contains(bci))
        || !dependencies_precede(&array_dependencies, &index_dependencies, block)
        || !dependency_uses_stay_within(ssa, block, &array_dependencies, duplicate_bci, budget)?
        || !dependency_uses_stay_within(ssa, block, &index_dependencies, duplicate_bci, budget)?
        || !dependencies_fill_prefix(
            block,
            duplicate_pos,
            &array_dependencies
                .union(&index_dependencies)
                .copied()
                .collect(),
            budget,
        )?
    {
        return Ok(None);
    }
    let mut rhs_dependencies = BTreeSet::new();
    let rhs_context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: read_pos + 1,
        end: op_pos,
    };
    if !collect_expression_bcis(
        &rhs_context,
        rhs,
        &mut rhs_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? {
        return Ok(None);
    }
    let mut rhs_postfix_loads = BTreeSet::new();
    let mut rhs_interval_bcis = rhs_dependencies.clone();
    let rhs_postfix = collect_postfix_pairs_in_interval(
        ssa,
        operations,
        block,
        read_pos + 1,
        op_pos,
        op_bci,
        &rhs_dependencies,
        budget,
    )?;
    for (load_bci, inc_bci) in rhs_postfix {
        rhs_postfix_loads.insert(load_bci);
        rhs_interval_bcis.insert(inc_bci);
        postfix_iincs.push(inc_bci);
    }
    if !dependency_uses_stay_within(ssa, block, &rhs_dependencies, op_bci, budget)?
        || !interval_is_expression(block, read_pos + 1, op_pos, &rhs_interval_bcis, budget)?
    {
        return Ok(None);
    }
    // Exclude RHS postfix `(iload, iinc)` pairs from `inline_values` so `snapshot_forbidden`
    // allows `prove_local_snapshots` to absorb them into `self.postfix`. Include `op_bci` and any
    // narrowing conversion so `prepare_deferred_bindings` never attempts to materialize `idiv`/
    // `irem`/`ldiv`/`lrem`/`fdiv`/`frem`/`ddiv`/`drem` or `i2b`/`i2s`/`i2c` as standalone locals.
    let mut dependencies: BTreeSet<u32> = rhs_dependencies
        .into_iter()
        .filter(|bci| !rhs_postfix_loads.contains(bci))
        .collect();
    dependencies.insert(op_bci);
    if let Some(narrow_bci) = narrow_bci {
        dependencies.insert(narrow_bci);
    }
    Ok(Some((
        CompoundUpdate::Array {
            array,
            index,
            rhs,
            duplicate: duplicate_bci,
            read: read_bci,
            op_bci,
            narrow: narrow_bci,
            element,
            op,
        },
        dependencies,
        postfix_iincs,
    )))
}

/// `dup; getfield; dup_x1; iconst_1; iadd; putfield; ireturn` is a postfix only when
/// each of the three `dup_x1` outputs has its exact, different consumer. In particular the
/// return must take the bottom copy of the read value while the store takes the sum.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_postfix_field(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    class_fields: Option<&[jarde_reader::classfile::MemberHeader]>,
    declaring_class: Option<&str>,
    block: &jarde_jvm::method_ir::SsaBlock,
    window: &[SsaInstruction],
    budget: &mut Budget,
) -> Result<Option<PostfixUpdate>, StopReason> {
    let [dup, read, copy, one, add, store, returns] = window else {
        return Ok(None);
    };
    if dup.opcode() != OPCODE_DUP
        || read.opcode() != 0xb4
        || copy.opcode() != OPCODE_DUP_X1
        || one.opcode() != 0x04
        || add.opcode() != 0x60
        || store.opcode() != 0xb5
        || !matches!(
            operations.get(one.bci()),
            Some(Operation::Push(ConstantValue::Int(1)))
        )
        || !matches!(
            operations.get(add.bci()),
            Some(Operation::Arithmetic {
                op: ArithmeticOp::Add
            })
        )
        || !matches!(operations.get(returns.bci()), Some(Operation::Return))
    {
        return Ok(None);
    }
    let (Some((read_field, read_shape)), Some((write_field, write_shape))) =
        (fields.claim(read.bci()), fields.claim(store.bci()))
    else {
        return Ok(None);
    };
    if read_field.access != FieldAccess::Read
        || write_field.access != FieldAccess::Write
        || read_field.is_static
        || write_field.is_static
        || read_field.descriptor.0.as_slice() != b"I"
        || read_field.owner != write_field.owner
        || read_field.name != write_field.name
        || read_field.descriptor != write_field.descriptor
        || read_shape.writes()
        || !write_shape.writes()
    {
        return Ok(None);
    }
    // The suffix value chain's fidelity gate: a `volatile` field's old-value snapshot spells the
    // field a second time, and a concurrent write lands between the two reads; a `final` field
    // takes no second assignment in any legal Java program. The window keeps the refusal it had.
    if declared_field_flags(
        class_fields,
        declaring_class,
        &write_field.owner,
        &write_field.name,
        write_field.is_static,
    )
    .is_some_and(|flags| flags & (ACC_VOLATILE_FIELD | ACC_FINAL_FIELD) != 0)
    {
        return Ok(None);
    }
    let Some((_, receiver)) = single_stack_read(dup) else {
        return Ok(None);
    };
    let receiver_copies = stack_outputs(dup);
    let read_old = one_stack_output(read).map(|(_, value)| value);
    let copy_reads = dup_x1_operands(copy);
    let copy_outputs = stack_outputs(copy);
    let one_value = one_stack_output(one).map(|(_, value)| value);
    let sum = one_stack_output(add).map(|(_, value)| value);
    let returned = single_stack_read(returns).map(|(_, value)| value);
    let (Some(old), Some((top, below)), Some(one_value), Some(sum), Some(returned)) =
        (read_old, copy_reads, one_value, sum, returned)
    else {
        return Ok(None);
    };
    if receiver_copies.len() != 2
        || copy_outputs.len() != 3
        || receiver_copies[0].1 == receiver_copies[1].1
        || copy_outputs
            .iter()
            .map(|(_, value)| value)
            .collect::<BTreeSet<_>>()
            .len()
            != 3
        || read_shape.receiver != Some(receiver_copies[1].1)
        || write_shape.receiver != Some(copy_outputs[1].1)
        || write_shape.value != Some(sum)
        || below != receiver_copies[0].1
        || top != old
        || returned != copy_outputs[0].1
        || !matches!(two_stack_values(add), Some((old_copy, increment)) if old_copy == copy_outputs[2].1 && increment == one_value)
        || !single_use_at(ssa, receiver, block.block(), dup.bci())
        || !single_use_at(ssa, receiver_copies[0].1, block.block(), copy.bci())
        || !single_use_at(ssa, receiver_copies[1].1, block.block(), read.bci())
        || !single_use_at(ssa, old, block.block(), copy.bci())
        || !single_use_at(ssa, copy_outputs[0].1, block.block(), returns.bci())
        || !single_use_at(ssa, copy_outputs[1].1, block.block(), store.bci())
        || !single_use_at(ssa, copy_outputs[2].1, block.block(), add.bci())
        || !single_use_at(ssa, one_value, block.block(), add.bci())
        || !single_use_at(ssa, sum, block.block(), store.bci())
    {
        return Ok(None);
    }
    let Some(dup_pos) = position_in_block(block, dup.bci()) else {
        return Ok(None);
    };
    let mut dependencies = BTreeSet::new();
    let context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: 0,
        end: dup_pos,
    };
    if !collect_expression_bcis(
        &context,
        receiver,
        &mut dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !expression_values_have_single_use(ssa, block, &dependencies, dup.bci(), budget)?
        || !dependency_uses_stay_within(ssa, block, &dependencies, dup.bci(), budget)?
        || !dependencies_fill_prefix(block, dup_pos, &dependencies, budget)?
    {
        return Ok(None);
    }
    let mut anchors: Vec<u32> = dependencies.into_iter().collect();
    anchors.extend([dup.bci(), read.bci(), copy.bci(), one.bci(), add.bci()]);
    Ok(Some(PostfixUpdate {
        target: PostfixTarget::Field {
            receiver,
            name: read_field.spelled_name(),
        },
        read: read.bci(),
        store: store.bci(),
        returns: returns.bci(),
        anchors,
    }))
}

pub(crate) fn definition_in_block(
    ssa: &SsaTable,
    value: ValueId,
    block: &CanonicalBlockId,
) -> Option<u32> {
    match ssa.value(value).def() {
        Definition::Instruction {
            block: definition_block,
            bci,
        } if definition_block == block => Some(*bci),
        _ => None,
    }
}

pub(crate) fn instruction_in_block(
    block: &jarde_jvm::method_ir::SsaBlock,
    bci: u32,
) -> Option<&SsaInstruction> {
    block
        .instructions()
        .iter()
        .find(|instruction| instruction.bci() == bci)
}

pub(crate) fn position_in_block(block: &jarde_jvm::method_ir::SsaBlock, bci: u32) -> Option<usize> {
    block
        .instructions()
        .iter()
        .position(|instruction| instruction.bci() == bci)
}

pub(crate) fn stack_outputs(instruction: &SsaInstruction) -> Vec<(u32, ValueId)> {
    let mut outputs: Vec<(u32, ValueId)> = instruction
        .writes()
        .iter()
        .filter_map(|(slot, value)| match slot {
            Slot::Stack(depth) => Some((*depth, *value)),
            Slot::Local(_) => None,
        })
        .collect();
    outputs.sort_unstable_by_key(|(depth, _)| *depth);
    outputs
}

pub(crate) fn two_stack_values(instruction: &SsaInstruction) -> Option<(ValueId, ValueId)> {
    match stack_operands(instruction).as_slice() {
        [(_, first), (_, second)] => Some((*first, *second)),
        _ => None,
    }
}

pub(crate) fn one_stack_output(instruction: &SsaInstruction) -> Option<(u32, ValueId)> {
    match stack_outputs(instruction).as_slice() {
        [output] => Some(*output),
        _ => None,
    }
}

pub(crate) fn single_use_at(
    ssa: &SsaTable,
    value: ValueId,
    block: &CanonicalBlockId,
    at: u32,
) -> bool {
    matches!(
        ssa.value(value).uses(),
        [usage] if usage.block() == block && usage.bci() == Some(at)
    )
}

pub(crate) struct ExpressionBciContext<'a> {
    pub(crate) ssa: &'a SsaTable,
    pub(crate) operations: &'a Operations,
    pub(crate) fields: &'a field::Plan,
    pub(crate) block: &'a jarde_jvm::method_ir::SsaBlock,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

pub(crate) fn collect_expression_bcis(
    context: &ExpressionBciContext<'_>,
    value: ValueId,
    bcis: &mut BTreeSet<u32>,
    seen: &mut BTreeSet<ValueId>,
    budget: &mut Budget,
    depth: usize,
) -> Result<bool, StopReason> {
    if depth > MAX_VALUE_DEPTH {
        return Ok(false);
    }
    if !seen.insert(value) {
        return Ok(true);
    }
    poll(budget, None)?;
    charge(budget, CountedBudgetDimension::IrItems, 1, None)?;
    match context.ssa.value(value).def() {
        Definition::Entry { .. } => Ok(true),
        Definition::Instruction {
            block: definition_block,
            bci,
        } if definition_block == context.block.block() => {
            let Some(position) = position_in_block(context.block, *bci) else {
                return Ok(false);
            };
            if position < context.start || position >= context.end {
                return Ok(false);
            }
            let Some(instruction) = instruction_in_block(context.block, *bci) else {
                return Ok(false);
            };
            let expression = match context.operations.get(*bci) {
                Some(
                    Operation::Push(_)
                    | Operation::Load { .. }
                    | Operation::Arithmetic { .. }
                    | Operation::Shift { .. }
                    | Operation::Bitwise { .. }
                    | Operation::Negate
                    | Operation::PrimitiveConversion { .. }
                    | Operation::Invoke(_)
                    | Operation::InvokeDynamic(_)
                    | Operation::ArrayLoad
                    | Operation::ArrayElementLoad { .. }
                    | Operation::ArrayLength
                    | Operation::NewArray { .. }
                    | Operation::CheckCast { .. }
                    | Operation::InstanceOf { .. },
                ) => true,
                Some(Operation::Field {
                    access: FieldAccess::Read,
                    ..
                }) => context.fields.claim(*bci).is_some_and(|(evidence, shape)| {
                    evidence.access == FieldAccess::Read && !shape.writes()
                }),
                _ => false,
            };
            if !expression {
                return Ok(false);
            }
            bcis.insert(*bci);
            for (_, operand) in stack_operands(instruction) {
                if !collect_expression_bcis(context, operand, bcis, seen, budget, depth + 1)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

pub(crate) fn dependency_uses_stay_within(
    ssa: &SsaTable,
    block: &jarde_jvm::method_ir::SsaBlock,
    dependencies: &BTreeSet<u32>,
    terminal: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    for bci in dependencies {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
        let Some(instruction) = instruction_in_block(block, *bci) else {
            return Ok(false);
        };
        for (_, value) in stack_outputs(instruction) {
            for usage in ssa.value(value).uses() {
                poll(budget, usage.bci())?;
                charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
                if usage.block() != block.block()
                    || !usage
                        .bci()
                        .is_some_and(|at| at == terminal || dependencies.contains(&at))
                {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Candidate-only counterpart: charge the instruction lookup and each real SSA use while
/// checking the newly composed construction atom. Existing array-initializer callers retain the
/// historical budget profile through `dependency_uses_stay_within` above.
pub(crate) fn dependency_uses_stay_within_metered(
    ssa: &SsaTable,
    block: &jarde_jvm::method_ir::SsaBlock,
    dependencies: &BTreeSet<u32>,
    terminal: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    for bci in dependencies {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
        let mut found = None;
        for instruction in block.instructions() {
            poll(budget, Some(instruction.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(instruction.bci()),
            )?;
            if instruction.bci() == *bci {
                found = Some(instruction);
                break;
            }
        }
        let Some(instruction) = found else {
            return Ok(false);
        };
        for (_, value) in stack_outputs(instruction) {
            let uses = ssa.value(value).uses();
            for usage in uses {
                poll(budget, usage.bci())?;
                charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
                if usage.block() != block.block()
                    || !usage
                        .bci()
                        .is_some_and(|at| at == terminal || dependencies.contains(&at))
                {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Rendering an expression DAG recursively writes each child where it occurs in the text. A
/// producer with two SSA readers would therefore be evaluated twice even if both readers belong to
/// this one element expression. Refuse that shape instead of asking deferred binding to hoist the
/// producer out of the allocation/initializer evaluation unit.
pub(crate) fn expression_values_have_single_use(
    ssa: &SsaTable,
    block: &jarde_jvm::method_ir::SsaBlock,
    dependencies: &BTreeSet<u32>,
    terminal: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    for bci in dependencies {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
        let Some(instruction) = instruction_in_block(block, *bci) else {
            return Ok(false);
        };
        for (_, value) in stack_outputs(instruction) {
            poll(budget, Some(*bci))?;
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
            let uses = ssa.value(value).uses();
            for usage in uses {
                poll(budget, usage.bci())?;
                charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
            }
            if uses.len() != 1 {
                return Ok(false);
            }
        }
    }
    poll(budget, Some(terminal))?;
    charge(budget, CountedBudgetDimension::IrItems, 1, Some(terminal))?;
    Ok(true)
}

pub(crate) fn expression_values_have_single_use_except(
    ssa: &SsaTable,
    block: &jarde_jvm::method_ir::SsaBlock,
    dependencies: &BTreeSet<u32>,
    certified_atoms: &BTreeSet<u32>,
    terminal: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    for bci in dependencies {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
        let mut found = None;
        for instruction in block.instructions() {
            poll(budget, Some(instruction.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(instruction.bci()),
            )?;
            if instruction.bci() == *bci {
                found = Some(instruction);
                break;
            }
        }
        let Some(instruction) = found else {
            return Ok(false);
        };
        if certified_atoms.contains(bci) {
            continue;
        }
        for (_, value) in stack_outputs(instruction) {
            poll(budget, Some(*bci))?;
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
            let uses = ssa.value(value).uses();
            for usage in uses {
                poll(budget, usage.bci())?;
                charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
            }
            if uses.len() != 1 {
                return Ok(false);
            }
        }
    }
    // The companion containment proof names the expected terminal store. Charging it here makes
    // this check's anchor explicit even when an expression source has no stack output.
    poll(budget, Some(terminal))?;
    charge(budget, CountedBudgetDimension::IrItems, 1, Some(terminal))?;
    Ok(true)
}

pub(crate) fn dependencies_precede(
    first: &BTreeSet<u32>,
    second: &BTreeSet<u32>,
    block: &jarde_jvm::method_ir::SsaBlock,
) -> bool {
    let first_last = first
        .iter()
        .filter_map(|bci| position_in_block(block, *bci))
        .max();
    let second_first = second
        .iter()
        .filter_map(|bci| position_in_block(block, *bci))
        .min();
    match (first_last, second_first) {
        (Some(first), Some(second)) => first < second,
        _ => true,
    }
}

pub(crate) fn interval_is_expression(
    block: &jarde_jvm::method_ir::SsaBlock,
    start: usize,
    end: usize,
    dependencies: &BTreeSet<u32>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    for instruction in block.instructions().get(start..end).unwrap_or_default() {
        poll(budget, Some(instruction.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(instruction.bci()),
        )?;
        if !dependencies.contains(&instruction.bci()) {
            return Ok(false);
        }
    }
    Ok(dependencies.iter().all(|bci| {
        position_in_block(block, *bci).is_some_and(|position| position >= start && position < end)
    }))
}

/// The expression held on the operand stack must be the entire uninterrupted prefix ending at its
/// duplication point. Otherwise presenting it inside the final assignment could move its effects
/// across an instruction that ran while the value was retained on the stack.
pub(crate) fn dependencies_fill_prefix(
    block: &jarde_jvm::method_ir::SsaBlock,
    end: usize,
    dependencies: &BTreeSet<u32>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(start) = dependencies
        .iter()
        .filter_map(|bci| position_in_block(block, *bci))
        .min()
    else {
        return Ok(false);
    };
    interval_is_expression(block, start, end, dependencies, budget)
}

pub(crate) fn compound_origin(store: u32, duplicate: u32, read: u32, add: u32) -> OriginSet {
    [duplicate, read, add]
        .into_iter()
        .fold(OriginSet::new(Origin::direct(store)), |origin, bci| {
            origin.plus_derived(Origin::derived(bci))
        })
}
