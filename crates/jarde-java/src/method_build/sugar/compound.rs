//! Bounded field and array compound assignment and postfix update proofs.

use super::super::*;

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
        add: u32,
        op: ArithmeticOp,
    },
}

/// Only the verified copy instruction is hidden until the final store writes its complete update.
#[derive(Default)]
pub(crate) struct CompoundAssignments {
    pub(crate) updates: BTreeMap<u32, CompoundUpdate>,
    pub(crate) copies: BTreeSet<u32>,
    pub(crate) reads: BTreeSet<u32>,
    pub(crate) inline_values: BTreeSet<u32>,
    pub(crate) returned: BTreeMap<u32, ReturnedArrayUpdate>,
    pub(crate) returned_owned: BTreeSet<u32>,
}

/// One array `+=` whose `dup_x2` stores the result and leaves its only other copy for `ireturn`.
#[derive(Clone)]
pub(crate) struct ReturnedArrayUpdate {
    pub(crate) array: ValueId,
    pub(crate) index: ValueId,
    pub(crate) rhs: ValueId,
    pub(crate) duplicate: u32,
    pub(crate) read: u32,
    pub(crate) add: u32,
    pub(crate) returned_duplicate: u32,
    pub(crate) store: u32,
    pub(crate) returns: u32,
    pub(crate) dependencies: BTreeSet<u32>,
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
        for block in ssa.blocks() {
            let instructions = block.instructions();
            for (position, instruction) in instructions.iter().enumerate() {
                let at = instruction.bci();
                poll(budget, Some(at))?;
                charge(budget, CountedBudgetDimension::IrItems, 1, Some(at))?;
                if return_type == Some(&Type::Int)
                    && instruction.opcode() == 0xac
                    && matches!(operations.get(at), Some(Operation::Return))
                    && let Some(start) = position.checked_sub(3)
                    && let [add, duplicate, store] = &instructions[start..position]
                    && add.opcode() == 0x60
                    && duplicate.opcode() == 0x5b
                    && store.opcode() == 0x4f
                    && let Some((
                        CompoundUpdate::Array {
                            array,
                            index,
                            rhs,
                            duplicate: source_duplicate,
                            read,
                            add: add_bci,
                            op: _,
                        },
                        rhs_dependencies,
                    )) =
                        prove_array_update(ssa, operations, fields, block, store, Some(at), budget)?
                    && let Some(returned_duplicate) = stack_operands(store)
                        .first()
                        .and_then(|(_, value)| definition_in_block(ssa, *value, block.block()))
                {
                    charge(
                        budget,
                        CountedBudgetDimension::IrItems,
                        u64::try_from(rhs_dependencies.len().saturating_mul(2).saturating_add(5))
                            .unwrap_or(u64::MAX),
                        Some(at),
                    )?;
                    let update = ReturnedArrayUpdate {
                        array,
                        index,
                        rhs,
                        duplicate: source_duplicate,
                        read,
                        add: add_bci,
                        returned_duplicate,
                        store: store.bci(),
                        returns: at,
                        dependencies: rhs_dependencies.clone(),
                    };
                    plan.returned_owned.extend(rhs_dependencies);
                    plan.returned_owned.extend([
                        source_duplicate,
                        read,
                        add_bci,
                        returned_duplicate,
                        store.bci(),
                    ]);
                    plan.returned.insert(at, update);
                }
                let update = match operations.get(at) {
                    Some(Operation::Field {
                        access: FieldAccess::Write,
                        ..
                    }) => prove_field_update(ssa, operations, fields, block, instruction, budget)?,
                    Some(Operation::ArrayStore { .. }) if instruction.opcode() == 0x4f => {
                        prove_array_update(
                            ssa,
                            operations,
                            fields,
                            block,
                            instruction,
                            None,
                            budget,
                        )?
                    }
                    _ => None,
                };
                if let Some((update, rhs_dependencies)) = update {
                    let duplicate = match update {
                        CompoundUpdate::Field { duplicate, .. }
                        | CompoundUpdate::Array { duplicate, .. } => duplicate,
                    };
                    if plan.copies.insert(duplicate) {
                        let (read, _) = match update {
                            CompoundUpdate::Field { read, add, .. }
                            | CompoundUpdate::Array { read, add, .. } => (read, add),
                        };
                        plan.reads.insert(read);
                        plan.inline_values.extend(rhs_dependencies);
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

pub(crate) fn prove_array_update(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    block: &jarde_jvm::method_ir::SsaBlock,
    store: &SsaInstruction,
    return_bci: Option<u32>,
    budget: &mut Budget,
) -> Result<Option<(CompoundUpdate, BTreeSet<u32>)>, StopReason> {
    let at = store.bci();
    if !matches!(
        operations.get(at),
        Some(Operation::ArrayStore {
            element: Some(Type::Int)
        })
    ) {
        return Ok(None);
    }
    let store_operands = stack_operands(store);
    let [(_, array_store), (_, index_store), (_, sum)] = store_operands.as_slice() else {
        return Ok(None);
    };
    let (array_store, index_store, stored_sum) = (*array_store, *index_store, *sum);
    let mut sum = stored_sum;
    let returned_duplicate_bci = if return_bci.is_some() {
        let Some(duplicate_bci) = definition_in_block(ssa, array_store, block.block()) else {
            return Ok(None);
        };
        let Some(duplicate) = instruction_in_block(block, duplicate_bci) else {
            return Ok(None);
        };
        let duplicate_inputs = stack_operands(duplicate);
        let [(_, _), (_, _), (_, sum_input)] = duplicate_inputs.as_slice() else {
            return Ok(None);
        };
        if duplicate.opcode() != 0x5b {
            return Ok(None);
        }
        sum = *sum_input;
        Some(duplicate_bci)
    } else {
        None
    };
    // The dup2 store-copy is not a type source: aaload leaves its row reference Unknown in the
    // verifier frame, and the copied ValueId keeps that conservative type. Prove int[] from the
    // original array value below; array_of_value follows the aaload source and lowers [[I by one
    // rank. The four exact dup2 outputs and their unique read/store consumers still close identity.
    let Some(add_bci) = definition_in_block(ssa, sum, block.block()) else {
        return Ok(None);
    };
    let Some(add) = instruction_in_block(block, add_bci) else {
        return Ok(None);
    };
    let op = match (add.opcode(), operations.get(add_bci)) {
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
        ) if return_bci.is_none() => ArithmeticOp::Subtract,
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
    if read.opcode() != 0x2e || !matches!(operations.get(read_bci), Some(Operation::ArrayLoad)) {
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
    if duplicate.opcode() != 0x5c {
        return Ok(None);
    }
    let duplicate_operands = stack_operands(duplicate);
    let [(_, array), (_, index)] = duplicate_operands.as_slice() else {
        return Ok(None);
    };
    let (array, index) = (*array, *index);
    if array_of_value(ssa, operations, array, 0) != Some((Type::Int, 1)) {
        return Ok(None);
    }
    let copies = stack_outputs(duplicate);
    if copies.len() != 4
        || copies
            .iter()
            .enumerate()
            .any(|(depth, (actual, _))| *actual != depth as u32)
        || copies[0].1 == copies[1].1
        || copies[0].1 == copies[2].1
        || copies[0].1 == copies[3].1
        || copies[1].1 == copies[2].1
        || copies[1].1 == copies[3].1
        || copies[2].1 == copies[3].1
        || array_read != copies[2].1
        || index_read != copies[3].1
    {
        return Ok(None);
    }
    let Some((_, old_read)) = one_stack_output(read) else {
        return Ok(None);
    };
    if old_read != old
        || !compound_single_use(
            ssa,
            array,
            block.block(),
            duplicate_bci,
            return_bci.is_some(),
            budget,
        )?
        || !compound_single_use(
            ssa,
            index,
            block.block(),
            duplicate_bci,
            return_bci.is_some(),
            budget,
        )?
        || !compound_single_use(
            ssa,
            copies[2].1,
            block.block(),
            read_bci,
            return_bci.is_some(),
            budget,
        )?
        || !compound_single_use(
            ssa,
            copies[3].1,
            block.block(),
            read_bci,
            return_bci.is_some(),
            budget,
        )?
        || !compound_single_use(
            ssa,
            old,
            block.block(),
            add_bci,
            return_bci.is_some(),
            budget,
        )?
        || !compound_single_use(
            ssa,
            rhs,
            block.block(),
            add_bci,
            return_bci.is_some(),
            budget,
        )?
    {
        return Ok(None);
    }
    let returned_duplicate = if let Some(return_bci) = return_bci {
        let Some(duplicate_bci) = definition_in_block(ssa, array_store, block.block()) else {
            return Ok(None);
        };
        if Some(duplicate_bci) != returned_duplicate_bci
            || definition_in_block(ssa, index_store, block.block()) != Some(duplicate_bci)
        {
            return Ok(None);
        }
        let Some(duplicate) = instruction_in_block(block, duplicate_bci) else {
            return Ok(None);
        };
        if duplicate.opcode() != 0x5b {
            return Ok(None);
        }
        let duplicate_inputs = stack_operands(duplicate);
        let [(_, row_copy), (_, index_copy), (_, sum_input)] = duplicate_inputs.as_slice() else {
            return Ok(None);
        };
        let duplicate_outputs = stack_outputs(duplicate);
        if duplicate.opcode() != 0x5b
            || duplicate_outputs.len() != 4
            || duplicate_outputs
                .iter()
                .enumerate()
                .any(|(depth, (actual, _))| *actual != depth as u32)
            || duplicate_outputs.iter().enumerate().any(|(i, output)| {
                duplicate_outputs[i + 1..]
                    .iter()
                    .any(|other| output.1 == other.1)
            })
            || *row_copy != copies[0].1
            || *index_copy != copies[1].1
            || *sum_input != sum
            || array_store != duplicate_outputs[1].1
            || index_store != duplicate_outputs[2].1
            || stored_sum != duplicate_outputs[3].1
        {
            return Ok(None);
        }
        let Some(return_instruction) = instruction_in_block(block, return_bci) else {
            return Ok(None);
        };
        let return_value = duplicate_outputs[0].1;
        if return_instruction.opcode() != 0xac
            || !matches!(operations.get(return_bci), Some(Operation::Return))
            || stack_operands(return_instruction).as_slice() != [(Slot::Stack(0), return_value)]
            || !compound_single_use(ssa, copies[0].1, block.block(), duplicate_bci, true, budget)?
            || !compound_single_use(ssa, copies[1].1, block.block(), duplicate_bci, true, budget)?
            || !compound_single_use(
                ssa,
                duplicate_outputs[0].1,
                block.block(),
                return_bci,
                true,
                budget,
            )?
            || !compound_single_use(ssa, duplicate_outputs[1].1, block.block(), at, true, budget)?
            || !compound_single_use(ssa, duplicate_outputs[2].1, block.block(), at, true, budget)?
            || !compound_single_use(ssa, duplicate_outputs[3].1, block.block(), at, true, budget)?
            || !compound_single_use(ssa, sum, block.block(), duplicate_bci, true, budget)?
            || !matches!(ssa.value(array).ty(), Value::Ref(_))
            || ssa.value(index).ty() != &Value::Int
            || ssa.value(*sum_input).ty() != &Value::Int
        {
            return Ok(None);
        }
        Some(duplicate_bci)
    } else {
        if definition_in_block(ssa, array_store, block.block()) != Some(duplicate_bci)
            || definition_in_block(ssa, index_store, block.block()) != Some(duplicate_bci)
            || array_store != copies[0].1
            || index_store != copies[1].1
            || !compound_single_use(
                ssa,
                copies[0].1,
                block.block(),
                at,
                return_bci.is_some(),
                budget,
            )?
            || !compound_single_use(
                ssa,
                copies[1].1,
                block.block(),
                at,
                return_bci.is_some(),
                budget,
            )?
            || !compound_single_use(ssa, sum, block.block(), at, return_bci.is_some(), budget)?
        {
            return Ok(None);
        }
        None
    };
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
    if read_pos != duplicate_pos + 1 || !(read_pos < add_pos) {
        return Ok(None);
    }
    if let Some(returned_duplicate) = returned_duplicate {
        let Some(returned_pos) = position_in_block(block, returned_duplicate) else {
            return Ok(None);
        };
        let Some(return_pos) = position_in_block(block, return_bci.expect("returned shape")) else {
            return Ok(None);
        };
        if add_pos + 1 != returned_pos
            || returned_pos + 1 != store_pos
            || store_pos + 1 != return_pos
        {
            return Ok(None);
        }
    } else if add_pos + 1 != store_pos {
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
    )? || array_dependencies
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
    let mut dependencies = rhs_dependencies;
    if return_bci.is_some() {
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            u64::try_from(
                array_dependencies
                    .len()
                    .saturating_add(index_dependencies.len()),
            )
            .unwrap_or(u64::MAX),
            Some(at),
        )?;
        dependencies.extend(array_dependencies);
        dependencies.extend(index_dependencies);
    }
    Ok(Some((
        CompoundUpdate::Array {
            array,
            index,
            rhs,
            duplicate: duplicate_bci,
            read: read_bci,
            add: add_bci,
            op,
        },
        dependencies,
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

/// The array counterpart uses the four distinct `dup_x2` outputs: old value for return,
/// array and index for the write, and old value for the addition.
pub(crate) fn prove_postfix_array(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    block: &jarde_jvm::method_ir::SsaBlock,
    window: &[SsaInstruction],
    budget: &mut Budget,
) -> Result<Option<PostfixUpdate>, StopReason> {
    let [dup, read, copy, one, add, store, returns] = window else {
        return Ok(None);
    };
    if dup.opcode() != 0x5c
        || read.opcode() != 0x2e
        || copy.opcode() != 0x5b
        || one.opcode() != 0x04
        || add.opcode() != 0x60
        || store.opcode() != 0x4f
        || !matches!(operations.get(read.bci()), Some(Operation::ArrayLoad))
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
        || !matches!(
            operations.get(store.bci()),
            Some(Operation::ArrayStore {
                element: Some(Type::Int)
            })
        )
        || !matches!(operations.get(returns.bci()), Some(Operation::Return))
    {
        return Ok(None);
    }
    let Some((array, index)) = two_stack_values(dup) else {
        return Ok(None);
    };
    if array_of_value(ssa, operations, array, 0) != Some((Type::Int, 1)) {
        return Ok(None);
    }
    let dup_outputs = stack_outputs(dup);
    let read_inputs = two_stack_values(read);
    let read_old = one_stack_output(read).map(|(_, value)| value);
    let copy_inputs = stack_operands(copy);
    let copy_outputs = stack_outputs(copy);
    let one_value = one_stack_output(one).map(|(_, value)| value);
    let sum = one_stack_output(add).map(|(_, value)| value);
    let store_inputs = stack_operands(store);
    let returned = single_stack_read(returns).map(|(_, value)| value);
    let (Some((read_array, read_index)), Some(old), Some(one_value), Some(sum), Some(returned)) =
        (read_inputs, read_old, one_value, sum, returned)
    else {
        return Ok(None);
    };
    if dup_outputs.len() != 4
        || copy_outputs.len() != 4
        || dup_outputs
            .iter()
            .map(|(_, value)| value)
            .collect::<BTreeSet<_>>()
            .len()
            != 4
        || copy_outputs
            .iter()
            .map(|(_, value)| value)
            .collect::<BTreeSet<_>>()
            .len()
            != 4
        || read_array != dup_outputs[2].1
        || read_index != dup_outputs[3].1
        || copy_inputs.len() != 3
        || copy_inputs[0].1 != dup_outputs[0].1
        || copy_inputs[1].1 != dup_outputs[1].1
        || copy_inputs[2].1 != old
        || store_inputs.len() != 3
        || store_inputs[0].1 != copy_outputs[1].1
        || store_inputs[1].1 != copy_outputs[2].1
        || store_inputs[2].1 != sum
        || returned != copy_outputs[0].1
        || !matches!(two_stack_values(add), Some((old_copy, increment)) if old_copy == copy_outputs[3].1 && increment == one_value)
        || !single_use_at(ssa, array, block.block(), dup.bci())
        || !single_use_at(ssa, index, block.block(), dup.bci())
        || !single_use_at(ssa, dup_outputs[0].1, block.block(), copy.bci())
        || !single_use_at(ssa, dup_outputs[1].1, block.block(), copy.bci())
        || !single_use_at(ssa, dup_outputs[2].1, block.block(), read.bci())
        || !single_use_at(ssa, dup_outputs[3].1, block.block(), read.bci())
        || !single_use_at(ssa, old, block.block(), copy.bci())
        || !single_use_at(ssa, copy_outputs[0].1, block.block(), returns.bci())
        || !single_use_at(ssa, copy_outputs[1].1, block.block(), store.bci())
        || !single_use_at(ssa, copy_outputs[2].1, block.block(), store.bci())
        || !single_use_at(ssa, copy_outputs[3].1, block.block(), add.bci())
        || !single_use_at(ssa, one_value, block.block(), add.bci())
        || !single_use_at(ssa, sum, block.block(), store.bci())
    {
        return Ok(None);
    }
    let Some(dup_pos) = position_in_block(block, dup.bci()) else {
        return Ok(None);
    };
    let mut array_dependencies = BTreeSet::new();
    let mut index_dependencies = BTreeSet::new();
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
        array,
        &mut array_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !collect_expression_bcis(
        &context,
        index,
        &mut index_dependencies,
        &mut BTreeSet::new(),
        budget,
        0,
    )? || !array_dependencies.is_disjoint(&index_dependencies)
        || !dependencies_precede(&array_dependencies, &index_dependencies, block)
    {
        return Ok(None);
    }
    let dependencies: BTreeSet<u32> = array_dependencies
        .union(&index_dependencies)
        .copied()
        .collect();
    if !expression_values_have_single_use(ssa, block, &dependencies, dup.bci(), budget)?
        || !dependency_uses_stay_within(ssa, block, &dependencies, dup.bci(), budget)?
        || !dependencies_fill_prefix(block, dup_pos, &dependencies, budget)?
    {
        return Ok(None);
    }
    let mut anchors: Vec<u32> = dependencies.into_iter().collect();
    anchors.extend([dup.bci(), read.bci(), copy.bci(), one.bci(), add.bci()]);
    Ok(Some(PostfixUpdate {
        target: PostfixTarget::Array { array, index },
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

pub(crate) fn compound_single_use(
    ssa: &SsaTable,
    value: ValueId,
    block: &CanonicalBlockId,
    consumer: u32,
    meter: bool,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    if meter {
        single_use_at_with_budget(ssa, value, block, consumer, budget)
    } else {
        Ok(single_use_at(ssa, value, block, consumer))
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
