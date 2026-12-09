//! Field-copy chains, postfix snapshots, unit field updates, static prefix returns, and iterator proofs.

use super::super::*;

/// The copies of one body whose consumers are **field instructions**
/// (`recover-chained-field-assignment`).
///
/// This is the copy family's third shape, and the one the local chain's own rule never reached: the
/// `dup` a chained field assignment leaves across its stores. `a = b = c = 5` compiles to
/// `iconst_5; dup; putstatic c; dup; putstatic b; putstatic a` — the value is evaluated **once**,
/// and one copy per extra store hands each store its own copy — so the text is one assignment per
/// store, in bytecode order (which is the source's own right-to-left order), every one of them
/// writing the one expression the copy duplicated. `this.flags |= 1 << bit` is the same copy seen
/// from the other side: `aload_0; dup; getfield; …; ior; putfield` — one copy of the receiver is the
/// read's and the other is the write's, and the read's own value is what the write's value is
/// computed from.
///
/// Both shapes are proved here, before any statement of the body exists, because two other rules
/// read the verdict: the concatenation rule admits the instance a `dup_x1` carries through its chain
/// (the field's own `+=` shape), and the construction rule skips an allocation a chain owns. The
/// builder writes the copies' text where their consumers read them
/// ([`Builder::duplicate_expression`]).
#[derive(Default)]
pub(crate) struct FieldCopies {
    pub(crate) copies: BTreeMap<u32, FieldCopy>,
    /// Every store a proved chain writes. A second candidate whose stores are already here is the
    /// first chain's own tail, not a shape of its own.
    pub(crate) stores: BTreeSet<u32>,
    /// The conditional cuts a proved receiver copy's value crosses, by the block the copy's own read
    /// stands in (`recover-conditional-rhs-field-compound`).
    pub(crate) cuts: BTreeMap<CanonicalBlockId, FieldCopyCut>,
}

/// The proved conditional materialisation one receiver copy's value crosses
/// (`recover-conditional-rhs-field-compound`).
///
/// The branch ends the block the copy's own read stands in, its two arms push the two constants the
/// join's stack Phi merges, and the compound assignment's write stands in the join. Nothing else
/// runs in those blocks, which is what makes the cut transparent for the order of the value the
/// read took — the same fact the concatenation rule's own cut states for its chain
/// (`crate::concat::Cut`).
#[derive(Clone, Debug)]
pub(crate) struct FieldCopyCut {
    /// The block the copy's read stands in, whose last instruction is the branch.
    pub(crate) head_block: CanonicalBlockId,
    /// The comparison whose two arms materialize the write's other operand.
    pub(crate) branch_bci: u32,
    /// The join both arms meet at, where the compound assignment's write stands. A value crossing
    /// the cut is read in this block, so the declaration its producer writes still stands where the
    /// reader is.
    pub(crate) join_block: CanonicalBlockId,
    /// Every instruction of the head block between the read and the branch: the expression the
    /// branch's own test is written as, which is the whole run the cut makes transparent.
    pub(crate) owned: BTreeSet<u32>,
}

/// One proved copy whose consumers are proved field operations, with an optional direct test read
/// represented by the saved single-store chain carrier.
#[derive(Clone, Debug)]
pub(crate) struct FieldCopy {
    /// The BCI of the copy itself: a `dup` or a `dup_x1`.
    pub(crate) duplicate: u32,
    /// The value the copy **duplicated**: what each of its own copies is written as.
    pub(crate) source: ValueId,
    /// The value a `dup_x1` left **under** the duplicate — the copy it also writes, which is the
    /// value that stood below the top of the stack and not the value it duplicated. `None` for a
    /// `dup`, whose two writes are both the duplicated value.
    pub(crate) pass_through: Option<ValueId>,
    /// The receiver one instance chain's copy **moved**, and the value it moved it from
    /// (`recover-instance-field-assignment-chains`): the `dup_x1` inserts its copy *under* the
    /// receiver that stood below the duplicated value, so that receiver ends up in the slot the
    /// value was read from and is what the store this copy feeds is called on. The pair is the
    /// value the copy wrote there and the value it read below the top — which is the text that
    /// receiver is written as. `None` for every other copy.
    pub(crate) moved: Option<(ValueId, ValueId)>,
    /// What the copy's consumers are.
    pub(crate) shape: FieldCopyShape,
}

/// What the consumers of one proved field copy are.
#[derive(Clone, Debug)]
pub(crate) enum FieldCopyShape {
    /// `dup; putfield; [dup; putfield]*; putfield`: one once-evaluated value the chain's stores
    /// share, written as one assignment per store in bytecode order. The proved saved single-store
    /// `dup_x1` test-copy form uses the same carrier with one additional, directly verified compare
    /// consumer; `stores` continues to list only field writes.
    Chain {
        /// Every store of the chain, in bytecode order: the copy's own consumers, one per copy.
        stores: Vec<u32>,
        /// Whether this copy is the chain's **lead** — the one the source's own evaluation stands
        /// at, and the one that writes the saved local when the source may not be written once per
        /// store.
        lead: bool,
        /// Whether the source may not be written once per store (`a = b = f()`), so the lead writes
        /// it into a local first and every store reads that local.
        saved: bool,
    },
    /// `dup`/`dup_x1; getfield; …; putfield`: the receiver of one member's read and its write, the
    /// shape an instance compound assignment is made of. The read's value is what the write's value
    /// is computed from; the proof is that the two receivers are the copy's own two copies.
    Receiver {
        /// The BCI of the field read one copy is the receiver of.
        read: u32,
        /// The BCI of the field write the other copy is the receiver of.
        store: u32,
    },
}

impl FieldCopies {
    /// Whether one BCI is a copy this plan proved: it writes no statement of its own.
    pub(crate) fn owns(&self, bci: u32) -> bool {
        self.copies.contains_key(&bci)
    }

    /// The proved copy at one BCI, when this plan proved one there.
    pub(crate) fn copy_at(&self, bci: u32) -> Option<&FieldCopy> {
        self.copies.get(&bci)
    }

    /// Every copy this plan proved, in BCI order.
    pub(crate) fn values(&self) -> impl Iterator<Item = &FieldCopy> + '_ {
        self.copies.values()
    }

    /// The proved **receiver** copy at one BCI, when the copy is the receiver of one member's read
    /// and write: the fact the concatenation rule admits a carried instance by.
    pub(crate) fn receiver_copy_at(&self, bci: u32) -> Option<&FieldCopy> {
        self.copies
            .get(&bci)
            .filter(|copy| matches!(copy.shape, FieldCopyShape::Receiver { .. }))
    }

    /// The conditional cut one block's own read stands at, when a proved receiver copy crosses one
    /// (`recover-conditional-rhs-field-compound`): the fact the deferred-binding plan reads a value
    /// produced before the branch by.
    pub(crate) fn conditional_cut_of(&self, block: &CanonicalBlockId) -> Option<&FieldCopyCut> {
        self.cuts.get(block)
    }

    /// Reads every field copy of one body: chained field assignments, receiver copies of compound
    /// assignments whose operator the update rule does not present, and saved copies with one
    /// directly proved comparison consumer.
    ///
    /// Every condition is an identity the bytecode states: which instruction each copy's values
    /// are consumed by, which value a store takes, where the source was produced, and (for the saved
    /// test-copy form) the exact comparison consumer. Nothing is inferred from an opcode sequence
    /// alone — the run is checked against the values those instructions really carry.
    pub(crate) fn prove(
        ssa: &SsaTable,
        canonical: &CanonicalCfg,
        operations: &Operations,
        fields: &field::Plan,
        has_receiver: bool,
        budget: &mut Budget,
    ) -> Result<Self, StopReason> {
        let mut plan = Self::default();
        for block in ssa.blocks() {
            for (index, instruction) in block.instructions().iter().enumerate() {
                poll(budget, Some(instruction.bci()))?;
                charge(
                    budget,
                    CountedBudgetDimension::IrItems,
                    1,
                    Some(instruction.bci()),
                )?;
                let copies = match instruction.opcode() {
                    OPCODE_DUP => {
                        match field_chain_at(ssa, operations, fields, block, index, budget)? {
                            Some(copies) => Some(copies),
                            None => {
                                match receiver_copy_at(
                                    ssa, operations, fields, block, index, budget,
                                )? {
                                    Some(copy) => Some(vec![copy]),
                                    // The same copy whose value crosses one proved conditional
                                    // materialisation: the read stands here and the write in the
                                    // block the branch's arms hand their value to
                                    // (`recover-conditional-rhs-field-compound`).
                                    None => conditional_receiver_copy_at(
                                        ssa, canonical, operations, fields, block, index, budget,
                                    )?
                                    .map(|(copy, cut)| {
                                        plan.cuts.insert(cut.head_block.clone(), cut);
                                        vec![copy]
                                    }),
                                }
                            }
                        }
                    }
                    OPCODE_DUP_X1 => {
                        match receiver_copy_at(ssa, operations, fields, block, index, budget)? {
                            Some(copy) => Some(vec![copy]),
                            None => {
                                match conditional_receiver_copy_at(
                                    ssa, canonical, operations, fields, block, index, budget,
                                )? {
                                    Some((copy, cut)) => {
                                        plan.cuts.insert(cut.head_block.clone(), cut);
                                        Some(vec![copy])
                                    }
                                    // The copy whose value survives across the receivers of an
                                    // instance chain's stores: `this.a = this.b = this.c = 5`
                                    // writes one `dup_x1` per extra store, each inserting its copy
                                    // *under* the receiver it also moves
                                    // (`recover-instance-field-assignment-chains`).
                                    None => match instance_chain_at(
                                        ssa,
                                        operations,
                                        fields,
                                        has_receiver,
                                        block,
                                        index,
                                        budget,
                                    )? {
                                        Some(copies) => Some(copies),
                                        None => field_test_copy_at(
                                            ssa,
                                            operations,
                                            fields,
                                            has_receiver,
                                            block,
                                            index,
                                            budget,
                                        )?
                                        .map(|copy| vec![copy]),
                                    },
                                }
                            }
                        }
                    }
                    _ => None,
                };
                let Some(copies) = copies else {
                    continue;
                };
                // A chain whose stores another proved chain already owns is that chain's own tail:
                // `a = b = c = 5` writes one `dup` per extra store, and the second `dup` reads the
                // first one's copy. The lead's chain states the source once for all of them, so a
                // chain read from a later copy of it is no second shape — its own copies are the
                // lead's, and the text writes one assignment per store either way.
                if copies.iter().any(|copy| match &copy.shape {
                    FieldCopyShape::Chain { stores, .. } => {
                        stores.iter().any(|store| plan.stores.contains(store))
                    }
                    FieldCopyShape::Receiver { .. } => false,
                }) {
                    continue;
                }
                for copy in copies {
                    if let FieldCopyShape::Chain { stores, .. } = &copy.shape {
                        plan.stores.extend(stores.iter().copied());
                    }
                    plan.copies.entry(copy.duplicate).or_insert(copy);
                }
            }
        }
        Ok(plan)
    }
}

/// Whether the value one copy duplicated may be written once per position its text lands in.
///
/// A `dup`'s text is written at every consumer of every copy it produced, so a source whose
/// evaluation is observable — a call, an allocation, a field or array read, a store — would run
/// that many times. What may be written more than once is exactly what the bytecode's own frames
/// make a **value of the frame**: a constant, a local read, and the pure operations on them. The
/// operations that can throw are admitted with the rest: `a = b = 1 / 0` throws where the first
/// store's text is evaluated, which is where the bytecode threw too, and nothing between the two
/// ran either way.
pub(crate) fn field_copy_source_is_reusable(
    ssa: &SsaTable,
    operations: &Operations,
    block: &jarde_jvm::method_ir::SsaBlock,
    source: ValueId,
    before: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let mut pending = vec![source];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        if !seen.insert(value) {
            continue;
        }
        poll(budget, Some(before))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(before))?;
        match ssa.value(value).def() {
            // A parameter's own entry value is a name the signature declares: writing it twice is
            // writing a name twice.
            Definition::Entry { .. } => {}
            Definition::Instruction {
                block: definition_block,
                bci,
            } => {
                if *definition_block != *block.block() || *bci >= before {
                    return Ok(false);
                }
                if !matches!(
                    operations.get(*bci),
                    Some(
                        Operation::Push(_)
                            | Operation::Load { .. }
                            | Operation::Arithmetic { .. }
                            | Operation::Shift { .. }
                            | Operation::Bitwise { .. }
                            | Operation::Negate
                            | Operation::PrimitiveConversion { .. },
                    )
                ) {
                    return Ok(false);
                }
                let Some(instruction) = instruction_in_block(block, *bci) else {
                    return Ok(false);
                };
                for (slot, operand) in instruction.reads() {
                    if matches!(slot, Slot::Stack(_)) {
                        pending.push(*operand);
                    }
                }
            }
            Definition::Phi { .. } | Definition::Caught { .. } => return Ok(false),
        }
    }
    Ok(true)
}

/// The value one claimed field **write** takes off the stack, when the write is one.
pub(crate) fn field_write_value(
    operations: &Operations,
    fields: &field::Plan,
    instruction: &SsaInstruction,
) -> Option<ValueId> {
    if !matches!(
        operations.get(instruction.bci()),
        Some(Operation::Field { .. })
    ) {
        return None;
    }
    let (_, shape) = fields.claim(instruction.bci())?;
    shape.writes().then_some(shape.value)?
}

/// The chain one `dup` leads, when the run of instructions after it is one.
///
/// The shape is the one javac writes for `a = b = c = value`: the value is evaluated once, and one
/// `dup` per extra store hands each store its own copy. So the run is
/// `dup; putfield; [dup; putfield]*; putfield`, every instruction of it consecutive in one block,
/// and every value identity of it is checked here: each copy's top write is the value the store
/// immediately after it takes, each copy's lower write is what the next copy reads or what the
/// chain's last store takes, and the source is what the first copy read. A copy with any other
/// consumer is no part of a chain — that is the whole difference between `a = b = 5` and
/// `a = (b = 5) + 1`, whose `iadd` reads the second copy.
pub(crate) fn field_chain_at(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    block: &jarde_jvm::method_ir::SsaBlock,
    index: usize,
    budget: &mut Budget,
) -> Result<Option<Vec<FieldCopy>>, StopReason> {
    let instructions = block.instructions();
    let Some(lead) = instructions.get(index) else {
        return Ok(None);
    };
    let Some((_, source)) = single_stack_read(lead) else {
        return Ok(None);
    };
    let mut duplicates: Vec<u32> = Vec::new();
    let mut stores: Vec<u32> = Vec::new();
    let mut position = index;
    loop {
        let Some(duplicate) = instructions.get(position) else {
            return Ok(None);
        };
        let copies = stack_outputs(duplicate);
        let [(_, lower), (_, upper)] = copies.as_slice() else {
            return Ok(None);
        };
        let (lower, upper) = (*lower, *upper);
        if lower == upper {
            return Ok(None);
        }
        let Some(store) = instructions.get(position + 1) else {
            return Ok(None);
        };
        if field_write_value(operations, fields, store) != Some(upper)
            || !single_use_at(ssa, upper, block.block(), store.bci())
        {
            return Ok(None);
        }
        duplicates.push(duplicate.bci());
        stores.push(store.bci());
        match instructions.get(position + 2) {
            Some(next) if next.opcode() == OPCODE_DUP => {
                if single_stack_read(next).map(|(_, read)| read) != Some(lower)
                    || !single_use_at(ssa, lower, block.block(), next.bci())
                {
                    return Ok(None);
                }
                position += 2;
            }
            Some(next) => {
                if field_write_value(operations, fields, next) != Some(lower)
                    || !single_use_at(ssa, lower, block.block(), next.bci())
                {
                    return Ok(None);
                }
                stores.push(next.bci());
                break;
            }
            None => return Ok(None),
        }
    }
    // The source is produced in this block before the copy that reads it, and nothing else reads
    // it: the chain is the one place the bytecode evaluates it.
    let Some(source_bci) = definition_in_block(ssa, source, block.block()) else {
        return Ok(None);
    };
    if position_in_block(block, source_bci).is_none_or(|source_pos| source_pos >= index)
        || !single_use_at(ssa, source, block.block(), lead.bci())
    {
        return Ok(None);
    }
    let Some(last) = stores.last().copied() else {
        return Ok(None);
    };
    // Nothing in the run may enter a handler: the stores are one statement group, and a protected
    // range would make a store a different statement on the exception path.
    if ssa.effects().instructions().iter().any(|effect| {
        effect.block() == block.block()
            && lead.bci() <= effect.bci()
            && effect.bci() <= last
            && !effect.handlers().is_empty()
    }) {
        return Ok(None);
    }
    let saved = !field_copy_source_is_reusable(ssa, operations, block, source, lead.bci(), budget)?;
    // Every copy of the chain is one shape's copy: they all write the one value the source
    // evaluated, and only the first of them stands where that evaluation is written.
    Ok(Some(
        duplicates
            .into_iter()
            .enumerate()
            .map(|(ordinal, duplicate)| FieldCopy {
                duplicate,
                source,
                pass_through: None,
                moved: None,
                shape: FieldCopyShape::Chain {
                    stores: stores.clone(),
                    lead: ordinal == 0,
                    saved,
                },
            })
            .collect(),
    ))
}

/// The saved `dup_x1; putfield; int-constant; if_icmp*` value copy, when all three outputs
/// have exactly the consumers this presentation writes. The copied source is evaluated once into
/// the existing chain binding: the upper copy feeds the field value, the moved middle value is the
/// `this` receiver, and the lower copy feeds the direct comparison. No field read is synthesized.
pub(crate) fn field_test_copy_at(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    has_receiver: bool,
    block: &jarde_jvm::method_ir::SsaBlock,
    index: usize,
    budget: &mut Budget,
) -> Result<Option<FieldCopy>, StopReason> {
    if !has_receiver {
        return Ok(None);
    }
    let instructions = block.instructions();
    let Some(copy) = instructions.get(index) else {
        return Ok(None);
    };
    // Cheap shape gate before expression/effect/SSA scans. These are the only intervening
    // instructions: the instance write, one int constant, and the block's direct comparison.
    let (Some(store), Some(constant), Some(compare)) = (
        instructions.get(index + 1),
        instructions.get(index + 2),
        instructions.get(index + 3),
    ) else {
        return Ok(None);
    };
    if copy.opcode() != OPCODE_DUP_X1
        || !matches!(operations.get(copy.bci()), Some(Operation::Other))
        || !matches!(
            operations.get(constant.bci()),
            Some(Operation::Push(ConstantValue::Int(_)))
        )
        || instructions.last().map(SsaInstruction::bci) != Some(compare.bci())
        || !matches!(compare.opcode(), 0x9f..=0xa4)
        || !matches!(
            operations.get(compare.bci()),
            Some(Operation::Comparison { op, .. }) if op.reads_two()
        )
    {
        return Ok(None);
    }
    let Some((evidence, store_shape)) = fields.claim(store.bci()) else {
        return Ok(None);
    };
    if store.opcode() != 0xb5
        || evidence.access != FieldAccess::Write
        || evidence.is_static
        || evidence.descriptor.0.as_slice() != b"I"
        || !store_shape.writes()
    {
        return Ok(None);
    }
    let (Some((source, below)), Some(receiver), Some(store_value)) = (
        dup_x1_operands(copy),
        store_shape.receiver,
        store_shape.value,
    ) else {
        return Ok(None);
    };
    let Some((below_copy, moved_receiver, copied_store_value)) = dup_x1_writes(copy, below, source)
    else {
        return Ok(None);
    };
    if moved_receiver != receiver
        || copied_store_value != store_value
        || below_copy == moved_receiver
        || below_copy == copied_store_value
        || moved_receiver == copied_store_value
        || ssa.value(source).ty() != &Value::Int
    {
        return Ok(None);
    }
    let Some(source_bci) = definition_in_block(ssa, source, block.block()) else {
        return Ok(None);
    };
    let mut source_pos = None;
    for (position, instruction) in instructions.iter().enumerate() {
        poll(budget, Some(instruction.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(instruction.bci()),
        )?;
        if instruction.bci() == source_bci {
            source_pos = Some(position);
            break;
        }
    }
    let Some(source_pos) = source_pos else {
        return Ok(None);
    };
    if source_pos >= index || source_pos + 1 != index {
        return Ok(None);
    }
    let output_is = |value: ValueId, expected_bci: u32| {
        let facts = ssa.value(value);
        facts.replaced_by().is_none()
            && matches!(
                facts.def(),
                Definition::Instruction {
                    block: definition_block,
                    bci,
                } if definition_block == block.block() && *bci == expected_bci
            )
    };
    if !output_is(source, source_bci)
        || !output_is(below_copy, copy.bci())
        || !output_is(moved_receiver, copy.bci())
        || !output_is(copied_store_value, copy.bci())
    {
        return Ok(None);
    }
    // The moved receiver must be one actual `aload_0` output, not a same-typed alias. Meter this
    // lookup because it scans the block and is additional work on the candidate path.
    let Definition::Instruction {
        block: receiver_block,
        bci: receiver_bci,
    } = ssa.value(below).def()
    else {
        return Ok(None);
    };
    if receiver_block != block.block()
        || !matches!(
            operations.get(*receiver_bci),
            Some(Operation::Load { slot: 0 })
        )
        || ssa.value(below).replaced_by().is_some()
    {
        return Ok(None);
    }
    let mut receiver_load = None;
    for instruction in instructions {
        poll(budget, Some(instruction.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(instruction.bci()),
        )?;
        if instruction.bci() == *receiver_bci {
            receiver_load = Some(instruction);
            break;
        }
    }
    let Some(receiver_load) = receiver_load else {
        return Ok(None);
    };
    let Some(local_zero) = local_read(receiver_load, 0) else {
        return Ok(None);
    };
    if !matches!(
        ssa.value(local_zero).def(),
        Definition::Entry {
            slot: Slot::Local(0),
            ..
        }
    ) {
        return Ok(None);
    }
    let Some(constant_value) = one_stack_output(constant) else {
        return Ok(None);
    };
    if ssa.value(constant_value.1).ty() != &Value::Int
        || !output_is(constant_value.1, constant.bci())
    {
        return Ok(None);
    }
    let compare_operands = stack_operands(compare);
    if compare_operands.len() != 2
        || !compare_operands
            .iter()
            .any(|(_, value)| *value == below_copy)
        || !compare_operands
            .iter()
            .any(|(_, value)| *value == constant_value.1)
    {
        return Ok(None);
    }
    for (value, consumer) in [
        (source, copy.bci()),
        (below, copy.bci()),
        (below_copy, compare.bci()),
        (moved_receiver, store.bci()),
        (copied_store_value, store.bci()),
        (constant_value.1, compare.bci()),
    ] {
        if !single_use_at_with_budget(ssa, value, block.block(), consumer, budget)? {
            return Ok(None);
        }
    }
    // Close the entire right-hand-side expression as an uninterrupted same-block prefix. This
    // makes moving its one evaluation to the saved declaration at `dup_x1` preserve source order,
    // while its SSA outputs can only feed that expression and the copy itself.
    let source_context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: 0,
        end: source_pos + 1,
    };
    // The expression walker uses the existing position/instruction lookup helpers, each linear in
    // the block. At most three stack outputs per block instruction can enter the value walk, and
    // each instruction node performs at most two such lookups; precharge that actual block bound
    // without changing the existing helper's budget contract for its other callers.
    let block_items = instructions.len() as u64;
    let expression_lookup_bound = block_items.saturating_mul(block_items).saturating_mul(6);
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        expression_lookup_bound,
        Some(copy.bci()),
    )?;
    let mut source_bcis = BTreeSet::new();
    if !collect_expression_bcis(
        &source_context,
        source,
        &mut source_bcis,
        &mut BTreeSet::new(),
        budget,
        0,
    )? {
        return Ok(None);
    }
    source_bcis.insert(*receiver_bci);
    let dependency_lookup_bound = block_items.saturating_mul(source_bcis.len() as u64);
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        dependency_lookup_bound,
        Some(copy.bci()),
    )?;
    if !dependencies_fill_prefix(block, source_pos + 1, &source_bcis, budget)?
        || !dependency_uses_stay_within(ssa, block, &source_bcis, copy.bci(), budget)?
    {
        return Ok(None);
    }
    // Effects facts have one row per physical instruction. Charge the real table scan and reject
    // any handler coverage from the start of the RHS through the compare, including nested RHS
    // operations; handler identity is never inferred from a block interval.
    let Some(first_source_bci) = source_bcis.first().copied() else {
        return Ok(None);
    };
    for effect in ssa.effects().instructions() {
        poll(budget, Some(effect.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(effect.bci()),
        )?;
        if effect.block() == block.block()
            && first_source_bci <= effect.bci()
            && effect.bci() <= compare.bci()
            && !effect.handlers().is_empty()
        {
            return Ok(None);
        }
    }
    Ok(Some(FieldCopy {
        duplicate: copy.bci(),
        source,
        pass_through: None,
        moved: Some((moved_receiver, below)),
        shape: FieldCopyShape::Chain {
            stores: vec![store.bci()],
            lead: true,
            saved: true,
        },
    }))
}

/// The **instance** chain one `dup_x1` leads, when the run of instructions after it is one
/// (`recover-instance-field-assignment-chains`).
///
/// `this.a = this.b = this.c = value` evaluates the value once and writes it to every field, and
/// javac compiles it to the same run of copies the static chain is made of — with the receivers
/// **already on the stack** under the value:
/// `aload_0; aload_0; aload_0; value; dup_x1; putfield c; dup_x1; putfield b; putfield a`. Each
/// `dup_x1` reads the value copy it duplicates and the receiver that stands below it, and inserts
/// its copy *under* that receiver — so the copy left below is the value the next copy reads, the
/// receiver it moved is what the store right after it is called on, and the copy it leaves on top
/// is that store's value. The last store has no copy in front of it: it takes the surviving value
/// copy and the receiver that never left the bottom of the stack.
///
/// Every condition is an identity the bytecode states, read from the values the instructions
/// really carry ([`dup_x1_writes`]): which value each copy read and where each of the three values
/// it wrote lands, that the store right after a copy is an instance write taking the copy's moved
/// receiver and its top value, and that the value copy the copy left below is read by the next
/// copy of the run or by the chain's last store — and by nothing else. The chain is proved once,
/// from its first copy: a run whose later copy is reached first is refused because its source is
/// itself a copy ([`field_copy_source_is_reusable`]), so the one proof that can be admitted is the
/// one that states the whole run.
///
/// The receivers are the identity this form adds to the static one: every store is called on the
/// **same `this`**, read from slot 0 as the entry state's own value ([`reads_this`]). That is what
/// keeps a cross-object chain (`o1.a = o2.b = 5`, whose two receivers are two different values)
/// and a receiver a call produced (`h().a = h().b = 5`) refused — the text writes one assignment
/// per store, and writing any other receiver once per store would evaluate it more often than the
/// bytecode did.
///
/// The source is written once per store, so it is admitted only when its re-evaluation is not
/// observable ([`field_copy_source_is_reusable`]): the instance form writes no saved local of its
/// own, and a source that would have to be saved (`this.a = this.b = this.c = f()`) keeps the
/// refusal it had.
pub(crate) fn instance_chain_at(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    has_receiver: bool,
    block: &jarde_jvm::method_ir::SsaBlock,
    index: usize,
    budget: &mut Budget,
) -> Result<Option<Vec<FieldCopy>>, StopReason> {
    // Slot 0 holds `this` exactly when the member takes a receiver: a body without one has no
    // instance for the stores to be called on, and the shape is not this one.
    if !has_receiver {
        return Ok(None);
    }
    let instructions = block.instructions();
    let Some(lead) = instructions.get(index) else {
        return Ok(None);
    };
    let Some((source, _)) = dup_x1_operands(lead) else {
        return Ok(None);
    };
    // The source is produced in this block before the copy that reads it, and nothing else reads
    // it: the chain is the one place the bytecode evaluates it.
    let Some(source_bci) = definition_in_block(ssa, source, block.block()) else {
        return Ok(None);
    };
    if position_in_block(block, source_bci).is_none_or(|source_pos| source_pos >= index)
        || !single_use_at(ssa, source, block.block(), lead.bci())
    {
        return Ok(None);
    }
    if !field_copy_source_is_reusable(ssa, operations, block, source, lead.bci(), budget)? {
        return Ok(None);
    }
    let mut duplicates: Vec<u32> = Vec::new();
    let mut stores: Vec<u32> = Vec::new();
    let mut moved: Vec<(ValueId, ValueId)> = Vec::new();
    let mut position = index;
    let mut surviving = source;
    loop {
        let Some(copy) = instructions.get(position) else {
            return Ok(None);
        };
        poll(budget, Some(copy.bci()))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(copy.bci()))?;
        if copy.opcode() != OPCODE_DUP_X1 {
            return Ok(None);
        }
        let Some((top, below)) = dup_x1_operands(copy) else {
            return Ok(None);
        };
        // The value the copy duplicates is the chain's own once-evaluated value: the source the
        // lead read, or the value copy the copy before this one left below its receiver.
        if top != surviving {
            return Ok(None);
        }
        let Some((below_copy, moved_value, store_value)) = dup_x1_writes(copy, below, top) else {
            return Ok(None);
        };
        // The store this copy feeds: the instruction right after it, an instance write called on
        // the receiver the copy moved and taking the copy it left on top.
        let Some(store) = instructions.get(position + 1) else {
            return Ok(None);
        };
        let Some((store_field, store_shape)) = fields.claim(store.bci()) else {
            return Ok(None);
        };
        if store_field.is_static
            || !store_shape.writes()
            || store_shape.receiver != Some(moved_value)
            || store_shape.value != Some(store_value)
        {
            return Ok(None);
        }
        // Both of the copy's consumers are that one store: the receiver by its objectref and the
        // copy on top by its value, and nothing else reads either of them.
        if !single_use_at(ssa, moved_value, block.block(), store.bci())
            || !single_use_at(ssa, store_value, block.block(), store.bci())
        {
            return Ok(None);
        }
        duplicates.push(copy.bci());
        stores.push(store.bci());
        moved.push((moved_value, below));
        match instructions.get(position + 2) {
            // The run goes on: the value copy this one left below the receiver is what the next
            // copy reads, and it reads nothing else.
            Some(next) if next.opcode() == OPCODE_DUP_X1 => {
                if !single_use_at(ssa, below_copy, block.block(), next.bci()) {
                    return Ok(None);
                }
                surviving = below_copy;
                position += 2;
            }
            // The chain's last store: it takes the surviving value copy and the receiver that
            // never left the bottom of the stack.
            Some(last) => {
                let Some((last_field, last_shape)) = fields.claim(last.bci()) else {
                    return Ok(None);
                };
                let (Some(receiver), Some(value)) = (last_shape.receiver, last_shape.value) else {
                    return Ok(None);
                };
                if last_field.is_static || !last_shape.writes() || value != below_copy {
                    return Ok(None);
                }
                if !single_use_at(ssa, below_copy, block.block(), last.bci())
                    || !single_use_at(ssa, receiver, block.block(), last.bci())
                {
                    return Ok(None);
                }
                if !reads_this(ssa, operations, block, receiver) {
                    return Ok(None);
                }
                stores.push(last.bci());
                break;
            }
            None => return Ok(None),
        }
    }
    // Every store is called on the same `this`: the receiver each copy moved — the value that
    // stood below the one it duplicated — is the method's own receiver read from slot 0.
    for (_, below) in &moved {
        if !reads_this(ssa, operations, block, *below) {
            return Ok(None);
        }
    }
    let Some(last) = stores.last().copied() else {
        return Ok(None);
    };
    // Nothing in the run may enter a handler: the stores are one statement group, and a protected
    // range would make a store a different statement on the exception path.
    if ssa.effects().instructions().iter().any(|effect| {
        effect.block() == block.block()
            && lead.bci() <= effect.bci()
            && effect.bci() <= last
            && !effect.handlers().is_empty()
    }) {
        return Ok(None);
    }
    // Every copy of the chain is one shape's copy: they all write the one value the source
    // evaluated, and only the first of them stands where that evaluation is written. Each one also
    // carries the receiver it moved, which is what its store's target is written as.
    Ok(Some(
        duplicates
            .into_iter()
            .enumerate()
            .map(|(ordinal, duplicate)| FieldCopy {
                duplicate,
                source,
                pass_through: None,
                moved: moved.get(ordinal).copied(),
                shape: FieldCopyShape::Chain {
                    stores: stores.clone(),
                    lead: ordinal == 0,
                    saved: false,
                },
            })
            .collect(),
    ))
}

/// The receiver copy of one member's read and write, when the copy at one position is one.
///
/// `this.flags |= 1 << bit` is `aload_0; dup; getfield; …; ior; putfield`: the copy leaves the
/// receiver on the stack twice, one copy for the read and one for the write, so both field
/// instructions are called on the instance the copy duplicated and on no other. `this.field +=
/// "[" + x + "]"` is the same shape written with `dup_x1` (the receiver is copied *under* the
/// string builder the concatenation is built in, which is why the copy is a `dup_x1`), and the
/// value it also writes — the pass-through of the builder below it — is the value that stood under
/// the top of the stack.
///
/// The proof pins the identity of the two copies, the member the two accesses name, and that the
/// write's value is computed **after** the read in the same block: those three facts are what make
/// the text `receiver.field = receiver.field <op> value` the bytecode's own program. A copy whose
/// consumers are anything else, a read and a write of different members, and a read the write's
/// value does not use all keep the refusal they have.
pub(crate) fn receiver_copy_at(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    block: &jarde_jvm::method_ir::SsaBlock,
    index: usize,
    budget: &mut Budget,
) -> Result<Option<FieldCopy>, StopReason> {
    let instructions = block.instructions();
    let Some(copy) = instructions.get(index) else {
        return Ok(None);
    };
    let (source, pass_through) = match copy.opcode() {
        OPCODE_DUP => match single_stack_read(copy) {
            Some((_, source)) => (source, None),
            None => return Ok(None),
        },
        OPCODE_DUP_X1 => match dup_x1_operands(copy) {
            Some((top, _)) => (top, pass_through_value(copy, top)),
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let duplicate_bci = copy.bci();
    // The copies' own consumers: the values this copy wrote that a later instruction of the block
    // reads, in the order the block lists them.
    let mut consumers: Vec<(u32, ValueId)> = Vec::new();
    for other in instructions.iter().skip(index + 1) {
        poll(budget, Some(other.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(other.bci()),
        )?;
        for (slot, read) in other.reads() {
            if matches!(slot, Slot::Stack(_)) && comes_from(ssa, *read, duplicate_bci) {
                consumers.push((other.bci(), *read));
            }
        }
    }
    let mut read: Option<(u32, ValueId)> = None;
    let mut store: Option<(u32, ValueId)> = None;
    for (consumer_bci, value) in consumers {
        // A pass-through is not one of the copies the copy duplicated: it is the value that stood
        // below the top of the stack, and its consumers say nothing about the receiver.
        if pass_through == Some(value) {
            continue;
        }
        let Some((evidence, shape)) = fields.claim(consumer_bci) else {
            return Ok(None);
        };
        if shape.receiver != Some(value) || evidence.is_static {
            return Ok(None);
        }
        if evidence.access == crate::facts::FieldAccess::Read && !shape.writes() {
            if read.is_some() {
                return Ok(None);
            }
            read = Some((consumer_bci, value));
        } else if shape.writes() {
            if store.is_some() {
                return Ok(None);
            }
            store = Some((consumer_bci, value));
        } else {
            return Ok(None);
        }
    }
    let (Some((read_bci, read_receiver)), Some((store_bci, store_receiver))) = (read, store) else {
        return Ok(None);
    };
    if read_receiver == store_receiver {
        return Ok(None);
    }
    let (Some((read_field, _)), Some((store_field, store_shape))) =
        (fields.claim(read_bci), fields.claim(store_bci))
    else {
        return Ok(None);
    };
    if read_field.owner != store_field.owner
        || read_field.name != store_field.name
        || read_field.descriptor != store_field.descriptor
    {
        return Ok(None);
    }
    // The read is the copy's own next instruction, and the write's value is produced after the read
    // and before the write: the value the text writes is computed from the value the read took, in
    // that order.
    let (Some(read_pos), Some(store_pos)) = (
        position_in_block(block, read_bci),
        position_in_block(block, store_bci),
    ) else {
        return Ok(None);
    };
    if read_pos != index + 1 || store_pos <= read_pos {
        return Ok(None);
    }
    let Some(store_value) = store_shape.value else {
        return Ok(None);
    };
    let Some(value_bci) = definition_in_block(ssa, store_value, block.block()) else {
        return Ok(None);
    };
    let Some(value_pos) = position_in_block(block, value_bci) else {
        return Ok(None);
    };
    if value_pos <= read_pos || value_pos >= store_pos {
        return Ok(None);
    }
    // The read's value is what the write's value is computed from, and nothing between the two
    // produces a statement of its own: every instruction of the interval is part of the expression
    // the write's value is written as.
    let mut span = BTreeSet::new();
    if !field_copy_expression_span(
        ssa,
        operations,
        block,
        store_value,
        store_pos,
        &CrossBlockLeaves::default(),
        &mut span,
        &mut BTreeSet::new(),
        budget,
    )? {
        return Ok(None);
    }
    if !span.contains(&read_bci) {
        return Ok(None);
    }
    for position in read_pos..store_pos {
        let Some(instruction) = instructions.get(position) else {
            return Ok(None);
        };
        if !span.contains(&instruction.bci()) {
            return Ok(None);
        }
    }
    // The receiver itself is a value the text writes twice — once as the assignment's target and
    // once inside the expression the read is written in — so it may only be a source whose
    // re-evaluation is not observable.
    if !field_copy_source_is_reusable(ssa, operations, block, source, copy.bci(), budget)? {
        return Ok(None);
    }
    if ssa.effects().instructions().iter().any(|effect| {
        effect.block() == block.block()
            && copy.bci() <= effect.bci()
            && effect.bci() <= store_bci
            && !effect.handlers().is_empty()
    }) {
        return Ok(None);
    }
    Ok(Some(FieldCopy {
        duplicate: duplicate_bci,
        source,
        pass_through,
        moved: None,
        shape: FieldCopyShape::Receiver {
            read: read_bci,
            store: store_bci,
        },
    }))
}

/// The receiver copy of one member's read and write whose value crosses one **proved conditional
/// materialisation** (`recover-conditional-rhs-field-compound`).
///
/// `this.ok &= x > 0` lowers the comparison to a branch whose two arms push the `0`/`1` the join's
/// stack Phi merges, so the read stands in the copy's own block and the write in the block the
/// arms hand their value to:
/// `aload_0; dup; getfield ok; iload x; ifle L; iconst_1; goto M; L: iconst_0; M: iand; putfield ok`.
/// The copy is still the receiver of one member's read and its write, and the read is still the
/// copy's own next instruction — but the ordinary proof above reads the copy's consumers in **one**
/// block and therefore refuses the write that stands beyond the branch.
///
/// This certificate replaces that refusal for exactly this shape, and for nothing else. The
/// materialisation is [`prove_conditional_value`]'s proof — the one `recover-conditional-values`
/// established — read here as a sub-proof: the certificate states the region the branch and its
/// successors form and hands it to that proof, which re-validates every edge, arm entry, Phi input
/// and consumer against the canonical CFG. Nothing about the arms is assumed from the shape that
/// named them. What the certificate adds on top is what the receiver copy needs and that proof does
/// not state: each arm holds **nothing but** the constant it pushes and (for the arm that does not
/// fall through) the transfer to the join, the constants are `0` and `1`, the join's Phi is an
/// operand of the value the write takes and the read's own value is the other, and the whole
/// interval between the read and the write is those very instructions — the read's own text lands
/// at the store, so nothing may run between them that the text does not write at its own position.
pub(crate) fn conditional_receiver_copy_at(
    ssa: &SsaTable,
    canonical: &CanonicalCfg,
    operations: &Operations,
    fields: &field::Plan,
    block: &jarde_jvm::method_ir::SsaBlock,
    index: usize,
    budget: &mut Budget,
) -> Result<Option<(FieldCopy, FieldCopyCut)>, StopReason> {
    let instructions = block.instructions();
    let Some(copy) = instructions.get(index) else {
        return Ok(None);
    };
    let (source, pass_through) = match copy.opcode() {
        OPCODE_DUP => match single_stack_read(copy) {
            Some((_, source)) => (source, None),
            None => return Ok(None),
        },
        OPCODE_DUP_X1 => match dup_x1_operands(copy) {
            Some((top, _)) => (top, pass_through_value(copy, top)),
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let duplicate_bci = copy.bci();
    // The read: the copy's own next instruction, a claimed field read called on one of the copy's
    // two values.
    let Some(read) = instructions.get(index + 1) else {
        return Ok(None);
    };
    let read_bci = read.bci();
    let Some((read_field, read_shape)) = fields.claim(read_bci) else {
        return Ok(None);
    };
    if read_field.access != crate::facts::FieldAccess::Read
        || read_field.is_static
        || read_shape.writes()
    {
        return Ok(None);
    }
    let Some(read_receiver) = read_shape.receiver else {
        return Ok(None);
    };
    if !comes_from(ssa, read_receiver, duplicate_bci) || pass_through == Some(read_receiver) {
        return Ok(None);
    }
    // The write's receiver: the copy's **other** copy of the duplicated value — the value the
    // read's receiver is not. A `dup` writes it twice; a `dup_x1` writes it at the two depths the
    // pass-through stands between.
    let mut others: Vec<ValueId> = stack_outputs(copy)
        .into_iter()
        .map(|(_, value)| value)
        .filter(|value| *value != read_receiver && Some(*value) != pass_through)
        .collect();
    others.dedup();
    let [store_receiver] = others.as_slice() else {
        return Ok(None);
    };
    let store_receiver = *store_receiver;
    // The block the read stands in ends in the branch that cuts it: the arms are the branch's own
    // two normal successors and the write stands in the block they hand their value to.
    let Some(branch) = instructions.last() else {
        return Ok(None);
    };
    let branch_bci = branch.bci();
    let Some(branch_pos) = position_in_block(block, branch_bci) else {
        return Ok(None);
    };
    if branch_pos <= index + 1
        || !matches!(
            operations.get(branch_bci),
            Some(Operation::Comparison { .. })
        )
    {
        return Ok(None);
    }
    let mut successors = Vec::new();
    for edge in canonical.edges() {
        if edge.from() != block.block() {
            continue;
        }
        if edge.kind() != CanonicalEdgeKind::Normal {
            return Ok(None);
        }
        successors.push(edge.to().clone());
    }
    let Some(Operation::Comparison { target, .. }) = operations.get(branch_bci) else {
        return Ok(None);
    };
    let taken: Vec<&CanonicalBlockId> = successors
        .iter()
        .filter(|successor| successor.bci() == *target)
        .collect();
    if successors.len() != 2 || taken.len() != 1 {
        return Ok(None);
    }
    let else_entry = taken[0].clone();
    let then_entry = successors
        .iter()
        .find(|successor| **successor != else_entry)
        .cloned()
        .expect("one of the two successors is not the taken target");
    let (Some(then_block), Some(else_block)) = (ssa.block(&then_entry), ssa.block(&else_entry))
    else {
        return Ok(None);
    };
    // Each arm holds the constant it pushes and, where it does not fall through into the join, the
    // transfer that carries it there. Nothing else runs in an arm: that is the "no other side
    // effects" the shape is admitted with, and it is what makes the cut transparent for the read
    // whose text lands at the store.
    for arm in [then_block, else_block] {
        let Some((constant, rest)) = arm.instructions().split_first() else {
            return Ok(None);
        };
        if !matches!(
            operations.get(constant.bci()),
            Some(Operation::Push(ConstantValue::Int(0 | 1)))
        ) {
            return Ok(None);
        }
        match rest {
            [] => {}
            [transfer] if operations.get(transfer.bci()) == Some(&Operation::Transfer) => {}
            _ => return Ok(None),
        }
    }
    // The join: the one block both arms hand their value to.
    let mut arm_successors = Vec::new();
    for arm in [then_block, else_block] {
        let mut exits = Vec::new();
        for edge in canonical.edges() {
            if edge.from() != arm.block() {
                continue;
            }
            if edge.kind() != CanonicalEdgeKind::Normal {
                return Ok(None);
            }
            exits.push(edge.to().clone());
        }
        if exits.len() != 1 {
            return Ok(None);
        }
        arm_successors.push(exits[0].clone());
    }
    if arm_successors[0] != arm_successors[1] {
        return Ok(None);
    }
    let join = arm_successors[0].clone();
    // The two-arm proof itself, read-only: the region this certificate states is re-validated
    // against the canonical CFG by the proof that owns it.
    let region = Region::If {
        prefix: Vec::new(),
        branch: block.block().clone(),
        branch_bci,
        then_arm: Box::new(Region::Straight {
            blocks: vec![then_entry.clone()],
        }),
        else_arm: Box::new(Region::Straight {
            blocks: vec![else_entry.clone()],
        }),
        join: Some(join.clone()),
    };
    let ConditionalValueAttempt::Proved(proof) =
        prove_conditional_value(&region, canonical, ssa, operations, budget)?
    else {
        return Ok(None);
    };
    if proof.branch_bci != branch_bci || proof.join != join {
        return Ok(None);
    }
    // The read's block: everything between the read and the branch is the expression the branch's
    // own test is written as, and nothing else. The read's text lands at the store, so an
    // instruction between the two that the text does not write there would run before the read
    // where the bytecode ran it after.
    let mut test_dependencies = BTreeSet::new();
    let test_context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: index + 2,
        end: branch_pos,
    };
    for (_, operand) in stack_operands(branch) {
        if !collect_expression_bcis(
            &test_context,
            operand,
            &mut test_dependencies,
            &mut BTreeSet::new(),
            budget,
            0,
        )? {
            return Ok(None);
        }
    }
    if !interval_is_expression(block, index + 2, branch_pos, &test_dependencies, budget)? {
        return Ok(None);
    }
    // The write: the one instruction of the join the copy's other value is read by, and the member
    // it writes is the member the read read.
    let Some(join_block) = ssa.block(&join) else {
        return Ok(None);
    };
    let mut store: Option<u32> = None;
    for other in join_block.instructions() {
        poll(budget, Some(other.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(other.bci()),
        )?;
        for (slot, read_value) in other.reads() {
            if matches!(slot, Slot::Stack(_)) && *read_value == store_receiver {
                if store.is_some() {
                    return Ok(None);
                }
                store = Some(other.bci());
            }
        }
    }
    let Some(store_bci) = store else {
        return Ok(None);
    };
    let Some((store_field, store_shape)) = fields.claim(store_bci) else {
        return Ok(None);
    };
    if !store_shape.writes()
        || store_shape.receiver != Some(store_receiver)
        || store_field.is_static
    {
        return Ok(None);
    }
    if read_field.owner != store_field.owner
        || read_field.name != store_field.name
        || read_field.descriptor != store_field.descriptor
    {
        return Ok(None);
    }
    // The receiver copy is the write's own receiver and nothing else: the value crossed the join's
    // edge (the entry Phi's input) and is read by the store there.
    if !used_only_at(ssa, store_receiver, &join, store_bci) {
        return Ok(None);
    }
    // The value the write takes is computed in the join by the Phi's own consumer, and the read's
    // value is the other operand it is computed from.
    let Some(store_value) = store_shape.value else {
        return Ok(None);
    };
    let Some(value_bci) = definition_in_block(ssa, store_value, &join) else {
        return Ok(None);
    };
    if value_bci != proof.consumer_bci {
        return Ok(None);
    }
    let (Some(store_pos), Some(value_pos)) = (
        position_in_block(join_block, store_bci),
        position_in_block(join_block, value_bci),
    ) else {
        return Ok(None);
    };
    if value_pos >= store_pos {
        return Ok(None);
    }
    let Some((_, read_value)) = one_stack_output(read) else {
        return Ok(None);
    };
    if !used_only_at(ssa, read_value, &join, value_bci) {
        return Ok(None);
    }
    // The join's own run, from its first instruction to the store, is the expression the write's
    // value is written as: the read and the proved Phi are the only leaves outside it.
    let leaves = CrossBlockLeaves {
        read_bci: Some(read_bci),
        phi: Some(proof.phi),
    };
    let mut span = BTreeSet::new();
    if !field_copy_expression_span(
        ssa,
        operations,
        join_block,
        store_value,
        store_pos,
        &leaves,
        &mut span,
        &mut BTreeSet::new(),
        budget,
    )? {
        return Ok(None);
    }
    if !span.contains(&read_bci) {
        return Ok(None);
    }
    for position in 0..store_pos {
        let Some(instruction) = join_block.instructions().get(position) else {
            return Ok(None);
        };
        if !span.contains(&instruction.bci()) {
            return Ok(None);
        }
    }
    // Nothing in the interval may enter a handler: the branch, the arms and the join's run are one
    // statement's expression, and a protected range would make one of its instructions a different
    // statement on the exception path.
    let covered = [
        block.block().clone(),
        then_entry.clone(),
        else_entry.clone(),
        join.clone(),
    ];
    if ssa.effects().instructions().iter().any(|effect| {
        covered.contains(effect.block())
            && duplicate_bci <= effect.bci()
            && effect.bci() <= store_bci
            && !effect.handlers().is_empty()
    }) {
        return Ok(None);
    }
    // The receiver itself is a value the text writes twice — once as the assignment's target and
    // once inside the expression the read is written in — so it may only be a source whose
    // re-evaluation is not observable.
    if !field_copy_source_is_reusable(ssa, operations, block, source, copy.bci(), budget)? {
        return Ok(None);
    }
    Ok(Some((
        FieldCopy {
            duplicate: duplicate_bci,
            source,
            pass_through,
            moved: None,
            shape: FieldCopyShape::Receiver {
                read: read_bci,
                store: store_bci,
            },
        },
        FieldCopyCut {
            head_block: block.block().clone(),
            branch_bci,
            join_block: join.clone(),
            owned: test_dependencies,
        },
    )))
}

/// Whether every use of one value is the read at one BCI of one block, beside the entry Phi inputs
/// that carried it across that block's own edge.
///
/// A value that crosses an edge reaches the block as an input of the block's own entry Phi, and the
/// use records name that Phi and not an instruction. So "read only there" is: exactly one
/// instruction read, and every other use is a Phi input of that very block.
pub(crate) fn used_only_at(
    ssa: &SsaTable,
    value: ValueId,
    block: &CanonicalBlockId,
    at: u32,
) -> bool {
    let mut reads = 0;
    for use_ in ssa.value(value).uses() {
        match use_.bci() {
            Some(bci) if bci == at => reads += 1,
            None if use_.block() == block => {}
            _ => return false,
        }
    }
    reads == 1
}

/// The value one `dup_x1` **passes through** rather than duplicates.
///
/// `dup_x1` copies the top of the stack and puts the copy *under* the value below it:
/// `[…, B, T]` becomes `[…, T, B, T]`. The value that stood below the top therefore ends up in the
/// slot the top itself was read from, and the frame states that write with the copy's own
/// instruction. That slot is what identifies it here: the value the instruction wrote where the
/// duplicated value used to be is the value it moved, and the two values it wrote above and below
/// that slot are its copies. The `+=` shape is the case this exists for — the builder the
/// concatenation is built in is the pass-through, and the first `append` reads it where it now
/// stands.
pub(crate) fn pass_through_value(copy: &SsaInstruction, top: ValueId) -> Option<ValueId> {
    let slot = stack_operands(copy)
        .into_iter()
        .find(|(_, value)| *value == top)
        .map(|(slot, _)| slot)?;
    let mut written = stack_outputs(copy)
        .into_iter()
        .filter(|(depth, _)| Slot::Stack(*depth) == slot);
    written.next().map(|(_, value)| value)
}

/// The three values one `dup_x1` writes, in the slots the instruction's own reads identify
/// (`recover-instance-field-assignment-chains`).
///
/// `dup_x1` reads the top of the stack `T` and the value below it `B` — `[…, B, T]` — and writes
/// three values: a copy of `T` **in the slot `B` was read from**, `B` itself moved into the slot
/// `T` was read from, and a second copy of `T` above both — `[…, T, B, T]`. So the write that
/// lands where `B` stood is the copy that **stays under** the receiver this instruction hands the
/// store after it, the write that lands where `T` stood is the receiver it **moved** (what a
/// `dup_x1` passes through, [`pass_through_value`]), and the write above both is the store's own
/// value.
///
/// The three are identified by those slots and not by their order in the write list: the two reads
/// must be the stack's top two slots of one block, and the writes must land exactly where the reads
/// were. The instance chain is the shape this exists for — its stores' receivers stand below the
/// value the copies carry, so every copy of the run interleaves with them.
pub(crate) fn dup_x1_writes(
    copy: &SsaInstruction,
    below: ValueId,
    top: ValueId,
) -> Option<(ValueId, ValueId, ValueId)> {
    let operands = stack_operands(copy);
    let [
        (Slot::Stack(below_depth), read_below),
        (Slot::Stack(top_depth), read_top),
    ] = operands.as_slice()
    else {
        return None;
    };
    if *read_below != below || *read_top != top || *top_depth != *below_depth + 1 {
        return None;
    }
    let outputs = stack_outputs(copy);
    let [
        (copy_depth, below_copy),
        (moved_depth, moved),
        (value_depth, value),
    ] = outputs.as_slice()
    else {
        return None;
    };
    if *copy_depth != *below_depth || *moved_depth != *top_depth || *value_depth != top_depth + 1 {
        return None;
    }
    Some((*below_copy, *moved, *value))
}

/// Whether one value is the method's own receiver, read from the slot `this` stands in.
///
/// An instance method's `this` is the entry state's value of local 0, and every `aload_0` of a
/// body reads that one value — which is what makes the identity of several `aload_0`s one value
/// even though each load writes a stack value of its own. A value that is anything else — another
/// slot's read, a field or call result, a value the body wrote — is not this receiver, and the
/// instance chain's identity check refuses it.
pub(crate) fn reads_this(
    ssa: &SsaTable,
    operations: &Operations,
    block: &jarde_jvm::method_ir::SsaBlock,
    value: ValueId,
) -> bool {
    let Definition::Instruction { bci, .. } = ssa.value(value).def() else {
        return false;
    };
    if !matches!(operations.get(*bci), Some(Operation::Load { slot: 0 })) {
        return false;
    }
    let Some(instruction) = instruction_in_block(block, *bci) else {
        return false;
    };
    let Some(read) = local_read(instruction, 0) else {
        return false;
    };
    matches!(
        ssa.value(read).def(),
        Definition::Entry {
            slot: Slot::Local(0),
            ..
        }
    )
}

/// The two leaves one receiver copy's expression walk admits **outside** the block it walks
/// (`recover-conditional-rhs-field-compound`): the read the copy is the receiver of, whose text the
/// field rule writes where the store stands, and the Phi of one proved conditional materialisation,
/// whose text is the comparison the branch states. Both are `None` for the ordinary same-block
/// proof's walk, which admits no cross-block leaf at all.
#[derive(Default)]
pub(crate) struct CrossBlockLeaves {
    /// The BCI of the read the copy is the receiver of, when the read stands in another block.
    pub(crate) read_bci: Option<u32>,
    /// The Phi one proved conditional materialisation merges, when the value is one.
    pub(crate) phi: Option<ValueId>,
}

/// Every BCI the expression one value is written as spans, following a copy through to what it
/// duplicated.
///
/// This is [`collect_expression_bcis`]'s walk over the same facts, with the two differences the
/// receiver copy needs: a copy's own instruction is part of the expression (its text is the
/// receiver the read is called on), and the values it reads are followed — so the read's value is
/// reached through the copy that carried the receiver. The two leaves `leaves` names are the only
/// values the walk may stop at **outside** its own block: the read a cross-block receiver copy is
/// the receiver of, and the Phi a proved conditional materialisation merges — both values whose
/// text is written by a rule of its own, at the position the store stands.
#[allow(clippy::too_many_arguments)]
pub(crate) fn field_copy_expression_span(
    ssa: &SsaTable,
    operations: &Operations,
    block: &jarde_jvm::method_ir::SsaBlock,
    value: ValueId,
    end: usize,
    leaves: &CrossBlockLeaves,
    bcis: &mut BTreeSet<u32>,
    seen: &mut BTreeSet<ValueId>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    if !seen.insert(value) {
        return Ok(true);
    }
    poll(budget, Some(block.block().bci()))?;
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        1,
        Some(block.block().bci()),
    )?;
    match ssa.value(value).def() {
        Definition::Entry { .. } => Ok(true),
        // The read the copy is the receiver of: its text is the field read the assignment writes on
        // both sides, so the walk stops at it and records its BCI as part of the expression.
        Definition::Instruction { bci, .. } if leaves.read_bci == Some(*bci) => {
            bcis.insert(*bci);
            Ok(true)
        }
        // The Phi one proved conditional materialisation merges: its text is the comparison the
        // branch states, which the conditional-value proof this certificate reads owns.
        Definition::Phi { .. } if leaves.phi == Some(value) => Ok(true),
        Definition::Instruction {
            block: definition_block,
            bci,
        } if *definition_block == *block.block() => {
            let Some(position) = position_in_block(block, *bci) else {
                return Ok(false);
            };
            if position >= end {
                return Ok(false);
            }
            let Some(instruction) = instruction_in_block(block, *bci) else {
                return Ok(false);
            };
            let expression = match operations.get(*bci) {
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
                // The copy itself, and the allocation and constructor a pass-through carries: their
                // text is the receiver expression the copy's consumers are written with, so the
                // walk follows them to the values they read instead of stopping on the opcode.
                Some(
                    Operation::Duplicate
                    | Operation::Other
                    | Operation::Field { .. }
                    | Operation::Allocate { .. },
                ) => true,
                _ => false,
            };
            if !expression {
                return Ok(false);
            }
            bcis.insert(*bci);
            for (slot, operand) in instruction.reads() {
                if matches!(slot, Slot::Stack(_))
                    && !field_copy_expression_span(
                        ssa, operations, block, *operand, end, leaves, bcis, seen, budget,
                    )?
                {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// A postfix expression is published only at its immediate `ireturn`. The owned instructions
/// include its complete left-hand evaluation so a call cannot also become an earlier statement.
#[derive(Default)]
pub(crate) struct PostfixUpdates {
    pub(crate) returns: BTreeMap<u32, PostfixUpdate>,
    pub(crate) refusals: BTreeMap<u32, Vec<u32>>,
    pub(crate) owned: BTreeSet<u32>,
    /// The postfix values whose consumer is **not** a return (`recover-postfix-old-value-snapshot`):
    /// the pre-update value an increment's own read took, read once after the update. Keyed by the
    /// old value itself, because the consumer's position is a value position — a store's right
    /// side, an array's index, an argument — and never a statement of its own.
    pub(crate) snapshots: BTreeMap<ValueId, SnapshotValue>,
}

/// One proved old-value snapshot: the value an increment's own read took *before* the update,
/// consumed exactly once after it. Its consumer writes the postfix expression `x++`, and the
/// update instruction itself writes no statement of its own.
#[derive(Clone)]
pub(crate) struct SnapshotValue {
    pub(crate) target: SnapshotTarget,
    pub(crate) direction: PostfixDirection,
    /// The instruction that writes the updated value: the `iinc`, or the field's own write. It is
    /// the expression's primary anchor, the position whose update the consumer's text performs.
    pub(crate) update: u32,
    /// The instruction that reads the old value: the consumer whose position the `x++` is written
    /// at. The slot-name rule reads it for the increment this expression absorbs.
    pub(crate) consumer: u32,
    /// Every instruction the expression absorbs, for provenance and for the quote of a refusal.
    pub(crate) anchors: Vec<u32>,
}

/// What one snapshot's `x++` is written on: the same three targets the return-position postfix
/// states, with the name or receiver already resolved at the proof's own position.
#[derive(Clone)]
pub(crate) enum SnapshotTarget {
    /// A local: the name the load's own variable states, presented as its decided type, and the
    /// slot and pre-update value the absorbed `iinc` writes.
    Local {
        name: String,
        ty: Type,
        load: u32,
        slot: u16,
        old: ValueId,
    },
    /// An instance field read through a receiver that is evaluated at the consumer's position.
    Field {
        receiver: ValueId,
        name: String,
        read: u32,
    },
    /// A static field: the receiver is the owner type's own path.
    Static {
        owner: String,
        name: String,
        read: u32,
    },
}

#[derive(Clone)]
pub(crate) struct PostfixUpdate {
    pub(crate) target: PostfixTarget,
    pub(crate) read: u32,
    pub(crate) store: u32,
    pub(crate) returns: u32,
    /// Every instruction absorbed by the expression, excluding its store and return.
    pub(crate) anchors: Vec<u32>,
}

/// One complete static-int prefix return. No ownership escapes until all six instructions,
/// both copied values and the source-level field target have been proved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StaticPrefixReturn {
    pub(crate) owner_path: String,
    pub(crate) name: String,
    pub(crate) chain: [u32; 6],
}

impl StaticPrefixReturn {
    pub(crate) fn owns(&self, at: u32) -> bool {
        self.chain[..5].contains(&at)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prove(
        canonical: &CanonicalCfg,
        ssa: &SsaTable,
        operations: &Operations,
        code: &MethodCodeFacts,
        fields: &field::Plan,
        class_fields: Option<&[jarde_reader::classfile::MemberHeader]>,
        declaring_class: Option<&str>,
        direct_super_class: Option<&jarde_reader::model::JvmBytes>,
        direct_interfaces: &[jarde_reader::model::JvmString],
        source_names: crate::names::SourceClassNames<'_>,
        class_attributes: Option<&[jarde_reader::classfile::AttributeShell]>,
        class_methods: Option<&[jarde_reader::classfile::MemberHeader]>,
        physical_method: Option<&jarde_reader::model::PhysicalMethodId>,
        return_type: Option<&Type>,
        budget: &mut Budget,
    ) -> Result<Option<Self>, StopReason> {
        // Fixed-width eligibility is a dispatch predicate, like unit_static_candidate. Do not
        // start a metered SSA proof for an unrelated six-instruction int method: its old billing
        // and all other recovery rules remain unchanged. A real candidate still pays every
        // instruction, declaration, use and effect check below before any ownership is created.
        let [read, one, add, copy, store, returns] = code.instructions.as_slice() else {
            return Ok(None);
        };
        if [
            read.opcode,
            one.opcode,
            add.opcode,
            copy.opcode,
            store.opcode,
            returns.opcode,
        ] != [0xb2, 0x04, 0x60, 0x59, 0xb3, 0xac]
        {
            return Ok(None);
        }
        if return_type != Some(&Type::Int)
            || code.stopped_at.is_some()
            || code.exception_handler_count != 0
            || !code.exception_handlers.is_empty()
            || !canonical.completeness().is_complete()
            || !canonical.unreachable().is_empty()
            || canonical.blocks().len() != 1
            || !canonical.edges().is_empty()
            || canonical.blocks()[0].id().is_clone()
            || ssa.blocks().len() != 1
        {
            return Ok(None);
        }
        let block = &ssa.blocks()[0];
        let instructions = block.instructions();
        if instructions.len() != 6 || block.block() != canonical.blocks()[0].id() {
            return Ok(None);
        }
        for ((raw, instruction), opcode) in code
            .instructions
            .iter()
            .zip(instructions)
            .zip([0xb2, 0x04, 0x60, 0x59, 0xb3, 0xac])
        {
            poll(budget, Some(instruction.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(instruction.bci()),
            )?;
            if raw.bci != instruction.bci()
                || raw.opcode != opcode
                || instruction.opcode() != opcode
                || instruction
                    .reads()
                    .iter()
                    .any(|(slot, _)| matches!(slot, Slot::Local(_)))
                || instruction
                    .writes()
                    .iter()
                    .any(|(slot, _)| matches!(slot, Slot::Local(_)))
            {
                return Ok(None);
            }
        }
        let [read, one, add, copy, store, returns] = instructions else {
            return Ok(None);
        };
        if !matches!(
            operations.get(one.bci()),
            Some(Operation::Push(ConstantValue::Int(1)))
        ) || !matches!(
            operations.get(add.bci()),
            Some(Operation::Arithmetic {
                op: ArithmeticOp::Add
            })
        ) || !matches!(operations.get(copy.bci()), Some(Operation::Duplicate))
            || !matches!(operations.get(returns.bci()), Some(Operation::Return))
        {
            return Ok(None);
        }
        let (Some(owner), Some(class_fields)) = (declaring_class, class_fields) else {
            return Ok(None);
        };
        // Unknown inherited names cannot establish that a qualified expression denotes this
        // type. This leaf uses only the already-carried, closed Object/no-interface header.
        if direct_super_class.map(|name| name.0.as_slice()) != Some(b"java/lang/Object")
            || !direct_interfaces.is_empty()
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
            || !read_field.is_static
            || !write_field.is_static
            || read_field.owner != JvmBytes::from_unicode(owner)
            || write_field.owner != JvmBytes::from_unicode(owner)
            || read_field.name != write_field.name
            || read_field.descriptor.0.as_slice() != b"I"
            || write_field.descriptor.0.as_slice() != b"I"
            || read_shape.writes()
            || !write_shape.writes()
            || read_shape.receiver.is_some()
            || write_shape.receiver.is_some()
        {
            return Ok(None);
        }
        // This projection has no source binder/member-type table. An actual header with no
        // Signature/InnerClasses/EnclosingMethod establishes their absence without decoding a
        // second set of facts. Headers that need those facts keep the ordinary refusal.
        let (Some(class_attributes), Some(class_methods), Some(method)) =
            (class_attributes, class_methods, physical_method)
        else {
            return Ok(None);
        };
        for attribute in class_attributes {
            poll(budget, Some(read.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(read.bci()),
            )?;
            if matches!(
                attribute.name.raw().0.as_slice(),
                b"Signature" | b"InnerClasses" | b"EnclosingMethod"
            ) {
                return Ok(None);
            }
        }
        let mut method_header = None;
        for candidate in class_methods {
            poll(budget, Some(read.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(read.bci()),
            )?;
            if candidate.name.raw() == &method.name
                && candidate.descriptor.raw() == &method.descriptor
            {
                if method_header.is_some() {
                    return Ok(None);
                }
                method_header = Some(candidate);
            }
        }
        let Some(method_header) = method_header else {
            return Ok(None);
        };
        for attribute in &method_header.attributes {
            poll(budget, Some(read.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(read.bci()),
            )?;
            if attribute.name.raw().0 == b"Signature" {
                return Ok(None);
            }
        }
        let Some(owner_path) = spell_reference(owner) else {
            return Ok(None);
        };
        if !owner_path.split('.').all(is_java_identifier)
            || !read_field
                .name
                .to_unicode()
                .is_some_and(|name| is_java_identifier(&name))
            || current_class_simple_name(owner).is_none()
            || class_literal_path_is_shadowed(&owner_path, Some(owner))
        {
            return Ok(None);
        }
        let root = owner_path.split('.').next().unwrap_or("");
        let mut declaration = None;
        for candidate in class_fields {
            poll(budget, Some(read.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(read.bci()),
            )?;
            if candidate.name.raw().0 == root.as_bytes() {
                return Ok(None);
            }
            if candidate.name.raw().0 == read_field.name.0.as_slice() {
                if declaration.is_some() {
                    return Ok(None);
                }
                declaration = Some(candidate);
            }
        }
        let Some(declaration) = declaration else {
            return Ok(None);
        };
        if declaration.descriptor.raw().0 != b"I"
            || declaration.access_flags & crate::facts::ACC_STATIC == 0
            || declaration.access_flags & (ACC_VOLATILE_FIELD | ACC_FINAL_FIELD) != 0
        {
            return Ok(None);
        }
        let member_name = jarde_reader::model::JvmBytes::from_unicode(
            &format!("{owner}${root}").replace('.', "/"),
        );
        for member in source_names.inner_classes {
            poll(budget, Some(read.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(read.bci()),
            )?;
            if member.class == member_name.0 {
                return Ok(None);
            }
        }
        let (Some((_, old)), Some((_, increment)), Some((_, sum))) = (
            one_stack_output(read),
            one_stack_output(one),
            one_stack_output(add),
        ) else {
            return Ok(None);
        };
        let copies = stack_outputs(copy);
        if copies.len() != 2
            || copies[0].1 == copies[1].1
            || read.writes().len() != 1
            || one.writes().len() != 1
            || add.writes().len() != 1
            || copy.writes().len() != 2
            || !store.writes().is_empty()
            || !returns.writes().is_empty()
            || two_stack_values(add) != Some((old, increment))
            || single_stack_read(copy).map(|(_, value)| value) != Some(sum)
            || write_shape.value != Some(copies[1].1)
            || single_stack_read(store).map(|(_, value)| value) != Some(copies[1].1)
            || single_stack_read(returns).map(|(_, value)| value) != Some(copies[0].1)
        {
            return Ok(None);
        }
        for (value, producer, consumer) in [
            (old, read.bci(), add.bci()),
            (increment, one.bci(), add.bci()),
            (sum, add.bci(), copy.bci()),
            (copies[1].1, copy.bci(), store.bci()),
            (copies[0].1, copy.bci(), returns.bci()),
        ] {
            poll(budget, Some(consumer))?;
            if ssa.value(value).ty() != &Value::Int
                || !matches!(ssa.value(value).def(), Definition::Instruction { block: source, bci }
                    if source == block.block() && *bci == producer)
                || !single_use_at_with_budget(ssa, value, block.block(), consumer, budget)?
            {
                return Ok(None);
            }
        }
        let effects = index_postfix_effects(ssa, budget)?;
        if !unit_handlers_are_empty(&effects, block.block(), instructions) {
            return Ok(None);
        }
        // Poll once more before committing: cancellation after the final accepted charge must
        // not publish an ownership certificate.
        poll(budget, Some(returns.bci()))?;
        Ok(Some(Self {
            owner_path,
            name: read_field.spelled_name(),
            chain: [
                read.bci(),
                one.bci(),
                add.bci(),
                copy.bci(),
                store.bci(),
                returns.bci(),
            ],
        }))
    }
}

/// A statement-only, same-class `int` field update ending immediately before a void return.
#[derive(Default)]
pub(crate) struct UnitFieldUpdates {
    pub(crate) statements: BTreeMap<u32, UnitFieldUpdate>,
    pub(crate) owned: BTreeSet<u32>,
}

#[derive(Clone)]
pub(crate) struct UnitFieldUpdate {
    pub(crate) owner: String,
    pub(crate) name: String,
    pub(crate) static_field: bool,
    pub(crate) direction: PostfixDirection,
    pub(crate) load: Option<u32>,
    pub(crate) read: u32,
    pub(crate) store: u32,
    pub(crate) anchors: Vec<u32>,
}

/// The one javac `return this.longField = parameter` path this slice can emit without evaluating
/// the category-2 parameter twice. The copy at `dup2_x1` is owned by the field write and return
/// together; it is never presented as a general stack operation.
#[derive(Clone)]
pub(crate) struct LongAssignmentResult {
    pub(crate) receiver_source: ValueId,
    pub(crate) parameter_source: ValueId,
    pub(crate) receiver_copy: ValueId,
    pub(crate) field_copy: ValueId,
    pub(crate) store_bci: u32,
    pub(crate) return_bci: u32,
    pub(crate) anchors: [u32; 3],
}

#[derive(Clone, Copy)]
pub(crate) struct LongAssignmentMethodInfo<'a> {
    pub(crate) class_fields: Option<&'a [jarde_reader::classfile::MemberHeader]>,
    pub(crate) declaring_class: Option<&'a str>,
    pub(crate) has_receiver: bool,
    pub(crate) parameters: u16,
    pub(crate) parameter_types: &'a BTreeMap<u16, Type>,
    pub(crate) return_type: Option<&'a Type>,
}

impl LongAssignmentResult {
    pub(crate) fn prove(
        canonical: &CanonicalCfg,
        ssa: &SsaTable,
        operations: &Operations,
        code: &MethodCodeFacts,
        fields: &field::Plan,
        method: LongAssignmentMethodInfo<'_>,
        budget: &mut Budget,
    ) -> Result<Option<Self>, StopReason> {
        let LongAssignmentMethodInfo {
            class_fields,
            declaring_class,
            has_receiver,
            parameters,
            parameter_types,
            return_type,
        } = method;
        const LOAD_THIS: u32 = 0;
        const LOAD_PARAMETER: u32 = 1;
        const DUPLICATE: u32 = 2;
        const STORE: u32 = 3;
        const RETURN: u32 = 6;
        const OPCODE_ALOAD_0: u8 = 0x2a;
        const OPCODE_LLOAD_1: u8 = 0x1f;
        const OPCODE_DUP2_X1: u8 = 0x5d;
        const OPCODE_PUTFIELD: u8 = 0xb5;
        const OPCODE_LRETURN: u8 = 0xad;
        const ACC_STATIC: u16 = 0x0008;

        let duplicate_count = code
            .instructions
            .iter()
            .filter(|instruction| instruction.opcode == OPCODE_DUP2_X1)
            .count();
        if duplicate_count == 0 {
            return Ok(None);
        }
        poll(budget, Some(DUPLICATE))?;
        if duplicate_count != 1 {
            return Ok(None);
        }
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(DUPLICATE))?;

        let bcis: Vec<_> = code
            .instructions
            .iter()
            .map(|instruction| instruction.bci)
            .collect();
        if bcis != [LOAD_THIS, LOAD_PARAMETER, DUPLICATE, STORE, RETURN]
            || !code.exception_handlers.is_empty()
            || !has_receiver
            || parameters != 3
            || parameter_types.len() != 1
            || parameter_types.get(&1) != Some(&Type::Long)
            || return_type != Some(&Type::Long)
            || code.max_locals < 3
            || code.max_stack < 4
            || !canonical.completeness().is_complete()
            || !canonical.unreachable().is_empty()
            || canonical.blocks().len() != 1
            || !canonical.edges().is_empty()
            || canonical.blocks().iter().any(|block| block.id().is_clone())
            || ssa.blocks().len() != 1
        {
            return Ok(None);
        }
        let instructions = &ssa.blocks()[0].instructions();
        if instructions.len() != code.instructions.len() {
            return Ok(None);
        }
        let [load_this, load_parameter, duplicate, store, returns] = instructions else {
            return Ok(None);
        };
        if load_this.opcode() != OPCODE_ALOAD_0
            || load_parameter.opcode() != OPCODE_LLOAD_1
            || duplicate.opcode() != OPCODE_DUP2_X1
            || store.opcode() != OPCODE_PUTFIELD
            || returns.opcode() != OPCODE_LRETURN
            || !matches!(operations.get(LOAD_THIS), Some(Operation::Load { slot: 0 }))
            || !matches!(
                operations.get(LOAD_PARAMETER),
                Some(Operation::Load { slot: 1 })
            )
            || !matches!(operations.get(DUPLICATE), Some(Operation::Other))
            || !matches!(
                operations.get(STORE),
                Some(Operation::Field {
                    access: FieldAccess::Write,
                    is_static: false,
                    ..
                })
            )
            || !matches!(operations.get(RETURN), Some(Operation::Return))
        {
            return Ok(None);
        }
        let Some(owner) = declaring_class else {
            return Ok(None);
        };
        let Some((field, shape)) = fields.claim(STORE) else {
            return Ok(None);
        };
        if field.access != FieldAccess::Write
            || field.is_static
            || field.owner != JvmBytes::from_unicode(owner)
            || field.descriptor.0.as_slice() != b"J"
        {
            return Ok(None);
        }
        let Some(class_fields) = class_fields else {
            return Ok(None);
        };
        let same_name: Vec<_> = class_fields
            .iter()
            .filter(|candidate| candidate.name.raw().0 == field.name.0.as_slice())
            .collect();
        if same_name.len() != 1
            || same_name[0].descriptor.raw().0 != b"J"
            || same_name[0].access_flags & ACC_STATIC != 0
        {
            return Ok(None);
        }
        let Some(receiver_copy) = shape.receiver else {
            return Ok(None);
        };
        let Some(field_copy) = shape.value else {
            return Ok(None);
        };
        let duplicate_inputs = stack_operands(duplicate);
        let [(_, receiver_source), (_, parameter_source)] = duplicate_inputs.as_slice() else {
            return Ok(None);
        };
        let Some((_, receiver_load_value)) = stack_writes(load_this).as_slice().first().copied()
        else {
            return Ok(None);
        };
        let Some((_, parameter_load_value)) =
            stack_writes(load_parameter).as_slice().first().copied()
        else {
            return Ok(None);
        };
        let Some((_, return_copy)) = stack_operands(returns).as_slice().first().copied() else {
            return Ok(None);
        };
        let duplicate_outputs = stack_writes(duplicate);
        let duplicate_output_ids: BTreeSet<_> =
            duplicate_outputs.iter().map(|(_, value)| *value).collect();
        if duplicate_outputs.len() != 3
            || duplicate_output_ids.len() != 3
            || duplicate
                .reads()
                .iter()
                .any(|(slot, _)| matches!(slot, Slot::Local(_)))
            || *receiver_source != receiver_load_value
            || *parameter_source != parameter_load_value
            || ssa.value(parameter_load_value).ty() != &Value::Long
            || !matches!(ssa.value(receiver_load_value).ty(), Value::Ref(RefType::Named { name, .. }) if name.as_slice() == owner.as_bytes())
            || !matches!(ssa.value(receiver_copy).ty(), Value::Ref(RefType::Named { name, .. }) if name.as_slice() == owner.as_bytes())
            || ssa.value(field_copy).ty() != &Value::Long
            || ssa.value(return_copy).ty() != &Value::Long
            || receiver_copy == field_copy
            || receiver_copy == return_copy
            || field_copy == return_copy
            || !duplicate_output_ids.contains(&receiver_copy)
            || !duplicate_output_ids.contains(&field_copy)
            || !duplicate_output_ids.contains(&return_copy)
            || !comes_from(ssa, receiver_copy, DUPLICATE)
            || !comes_from(ssa, field_copy, DUPLICATE)
            || !comes_from(ssa, return_copy, DUPLICATE)
            || !only_use_at(ssa, receiver_load_value, DUPLICATE)
            || !only_use_at(ssa, parameter_load_value, DUPLICATE)
            || !only_use_at(ssa, receiver_copy, STORE)
            || !only_use_at(ssa, field_copy, STORE)
            || !only_use_at(ssa, return_copy, RETURN)
            || shape.receiver != Some(receiver_copy)
            || shape.value != Some(field_copy)
        {
            return Ok(None);
        }
        Ok(Some(Self {
            receiver_source: receiver_load_value,
            parameter_source: parameter_load_value,
            receiver_copy,
            field_copy,
            store_bci: STORE,
            return_bci: RETURN,
            anchors: [LOAD_THIS, LOAD_PARAMETER, DUPLICATE],
        }))
    }

    pub(crate) fn owns(&self, bci: u32) -> bool {
        bci == self.store_bci || bci == self.return_bci || self.anchors.contains(&bci)
    }
}

/// The frame-model shape of one write-accessor value: what [`Value`] the loaded value and both of
/// its copies carry. `boolean` is one [`AccessorSlotKind::Int`]: the frames state a single shape
/// for a `Z` and an `I` slot, exactly as for the boolean first slice this table generalizes.
#[derive(Clone, Copy)]
pub(crate) enum AccessorSlotKind {
    Int,
    Float,
    Long,
    Double,
    Reference,
}

/// One field type's physical facts for the value-returning write accessor body. Every opcode here
/// is a repository fact, not a remembered one: the loads sit in `jarde-jvm`'s own decode table
/// (`frame.rs` — `0x1a..=0x1d` iload_0..3, `0x1e..=0x21` lload_0..3, `0x22..=0x25` fload_0..3,
/// `0x26..=0x29` dload_0..3, `0x2a..=0x2d` aload_0..3, and `0xac`..=`0xb0` one row per typed
/// return), the copies are the existing `OPCODE_DUP_X1` and `OPCODE_DUP2_X1` constants, and the
/// stack/locals lower bounds are the javap-measured per-type maxima of the frozen patrol fixture
/// (`value-returning-write-accessor-patrol/results3/WA-javap-code.txt`). The set is closed by
/// design: a descriptor outside it stays refused, and a new one enters only through measured
/// evidence.
pub(crate) struct WriteAccessorShape {
    /// The value's own load (`iload_1`, `lload_1`, `fload_1`, `dload_1` or `aload_1`).
    pub(crate) load_value: u8,
    /// The stack copy the field write and the return share (`dup_x1`, or `dup2_x1` when the value
    /// occupies two slots).
    pub(crate) copy: u8,
    /// The typed return of the written value.
    pub(crate) ret: u8,
    /// What the frames must state for the loaded value and both of its copies.
    pub(crate) value: AccessorSlotKind,
    /// The local slots the value itself occupies (1, or 2 for one category-2 value).
    pub(crate) slots: u16,
    /// The smallest `max_stack`/`max_locals` the body can spell the shape with.
    pub(crate) min_stack: u16,
    pub(crate) min_locals: u16,
}

/// The closed set of field types a value-returning write accessor is proved for, keyed by the
/// field's own descriptor — which the accessor also spells as its parameter and return descriptor.
pub(crate) fn write_accessor_shape(descriptor: &[u8]) -> Option<WriteAccessorShape> {
    const OPCODE_ILOAD_1: u8 = 0x1b;
    const OPCODE_LLOAD_1: u8 = 0x1f;
    const OPCODE_FLOAD_1: u8 = 0x23;
    const OPCODE_DLOAD_1: u8 = 0x27;
    const OPCODE_ALOAD_1: u8 = 0x2b;
    const OPCODE_DUP2_X1: u8 = 0x5d;
    const OPCODE_IRETURN: u8 = 0xac;
    const OPCODE_LRETURN: u8 = 0xad;
    const OPCODE_FRETURN: u8 = 0xae;
    const OPCODE_DRETURN: u8 = 0xaf;
    const OPCODE_ARETURN: u8 = 0xb0;
    let single_slot = |load_value: u8, ret: u8, value: AccessorSlotKind| {
        Some(WriteAccessorShape {
            load_value,
            copy: OPCODE_DUP_X1,
            ret,
            value,
            slots: 1,
            min_stack: 3,
            min_locals: 2,
        })
    };
    let two_slot = |load_value: u8, ret: u8, value: AccessorSlotKind| {
        Some(WriteAccessorShape {
            load_value,
            copy: OPCODE_DUP2_X1,
            ret,
            value,
            slots: 2,
            min_stack: 5,
            min_locals: 3,
        })
    };
    match descriptor {
        b"Z" | b"I" | b"B" | b"S" | b"C" => {
            single_slot(OPCODE_ILOAD_1, OPCODE_IRETURN, AccessorSlotKind::Int)
        }
        b"F" => single_slot(OPCODE_FLOAD_1, OPCODE_FRETURN, AccessorSlotKind::Float),
        b"J" => two_slot(OPCODE_LLOAD_1, OPCODE_LRETURN, AccessorSlotKind::Long),
        b"D" => two_slot(OPCODE_DLOAD_1, OPCODE_DRETURN, AccessorSlotKind::Double),
        value if value.starts_with(b"L") || value.starts_with(b"[") => {
            single_slot(OPCODE_ALOAD_1, OPCODE_ARETURN, AccessorSlotKind::Reference)
        }
        _ => None,
    }
}

/// The accessor's one field type: the descriptor its parameter and its return spell, which the
/// field it writes states again. The method is exactly `(L{owner};T)T`; the descriptor reader
/// supplies each original component span, and `T` must remain in the closed type set.
pub(crate) fn write_accessor_key(owner: &[u8], descriptor: &[u8]) -> Option<JvmBytes> {
    let facts = descriptor_facts(descriptor, DescriptorKind::Method).ok()?;
    let [receiver, value] = facts.parameters() else {
        return None;
    };
    if receiver.is_array() || receiver.object_name()?.0.as_slice() != owner {
        return None;
    }
    let value = value.bytes(descriptor)?;
    if facts.result()?.bytes(descriptor)? != value {
        return None;
    }
    write_accessor_shape(value)?;
    Some(JvmBytes(value.to_vec()))
}

/// The Java 8 private-setter helper's complete physical body: the value-returning write accessor
/// javac emits when a nested class writes an outer class's private field. Its stack copy has
/// exactly three consumers: the receiver and value of one `putfield`, and the returned copy of
/// that value. The type facts are one closed per-descriptor table (`write_accessor_shape`); every
/// structural requirement below is the one the boolean first slice proved, unchanged. The two
/// source statements are committed together only after this closed proof succeeds.
#[derive(Clone)]
pub(crate) struct WriteAccessorAssignment {
    pub(crate) assignment: LongAssignmentResult,
    /// The accessor's field descriptor — the table key the proof matched — restated where the
    /// emitted statements re-check their field evidence.
    pub(crate) expected_descriptor: JvmBytes,
}

impl WriteAccessorAssignment {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prove(
        canonical: &CanonicalCfg,
        ssa: &SsaTable,
        operations: &Operations,
        code: &MethodCodeFacts,
        fields: &field::Plan,
        class_fields: Option<&[jarde_reader::classfile::MemberHeader]>,
        declaring_class: Option<&[u8]>,
        method: Option<&jarde_reader::model::PhysicalMethodId>,
        flags: Option<u16>,
        has_receiver: bool,
        parameters: u16,
        parameter_types: &BTreeMap<u16, Type>,
        return_type: Option<&Type>,
        budget: &mut Budget,
    ) -> Result<Option<Self>, StopReason> {
        let Some(owner) = declaring_class else {
            return Ok(None);
        };
        let Some(method) = method else {
            return Ok(None);
        };
        if !method.name.0.starts_with(b"access$")
            || !flags.is_some_and(|flags| flags & (0x1000 | 0x0008) == (0x1000 | 0x0008))
            || has_receiver
        {
            return Ok(None);
        }
        let Some(key) = write_accessor_key(owner, &method.descriptor.0) else {
            return Ok(None);
        };
        let Some(table) = write_accessor_shape(&key.0) else {
            return Ok(None);
        };
        let Some(owner_type) =
            crate::names::source_class_name(&JvmBytes(owner.to_vec())).map(Type::Reference)
        else {
            return Ok(None);
        };
        // The accessor's parameters are the receiver slot plus the value's own slots — one
        // more slot per category-2 field type, the width the table row carries.
        if parameters != 1 + table.slots
            || parameter_types.len() != 2
            || parameter_types.get(&0) != Some(&owner_type)
            || !canonical.completeness().is_complete()
            || !canonical.unreachable().is_empty()
            || canonical.blocks().len() != 1
            || !canonical.edges().is_empty()
            || canonical.blocks().iter().any(|block| block.id().is_clone())
            || ssa.blocks().len() != 1
            || !code.exception_handlers.is_empty()
        {
            return Ok(None);
        };
        // The parsed parameter and return types state the same field type the descriptor spelled:
        // one more copy of the fact, checked the way the boolean slice checked it.
        let Some(expected_type) = descriptor_type_bytes(&key.0) else {
            return Ok(None);
        };
        if parameter_types.get(&1) != Some(&expected_type)
            || return_type != Some(&expected_type)
            || code.max_locals < table.min_locals
            || code.max_stack < table.min_stack
        {
            return Ok(None);
        }
        let [load_receiver, load_value, duplicate, store, returns] = code.instructions.as_slice()
        else {
            return Ok(None);
        };
        if [
            load_receiver.bci,
            load_value.bci,
            duplicate.bci,
            store.bci,
            returns.bci,
        ] != [0, 1, 2, 3, 6]
            || [
                load_receiver.opcode,
                load_value.opcode,
                duplicate.opcode,
                store.opcode,
                returns.opcode,
            ] != [0x2a, table.load_value, table.copy, 0xb5, table.ret]
            || !matches!(operations.get(0), Some(Operation::Load { slot: 0 }))
            || !matches!(operations.get(1), Some(Operation::Load { slot: 1 }))
            || !matches!(operations.get(2), Some(Operation::Other))
            || !matches!(
                operations.get(3),
                Some(Operation::Field {
                    access: FieldAccess::Write,
                    is_static: false,
                    ..
                })
            )
            || !matches!(operations.get(6), Some(Operation::Return))
        {
            return Ok(None);
        }
        let [receiver_load, value_load, duplicate, _store, returns] =
            ssa.blocks()[0].instructions()
        else {
            return Ok(None);
        };
        if duplicate.opcode() != table.copy {
            return Ok(None);
        }
        poll(budget, Some(2))?;
        charge(budget, CountedBudgetDimension::IrItems, 5, Some(2))?;
        let Some((field, shape)) = fields.claim(3) else {
            return Ok(None);
        };
        if field.owner.0.as_slice() != owner
            || field.descriptor != key
            || field.access != FieldAccess::Write
            || field.is_static
        {
            return Ok(None);
        }
        let Some(class_fields) = class_fields else {
            return Ok(None);
        };
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            u64::try_from(class_fields.len()).unwrap_or(u64::MAX),
            Some(3),
        )?;
        let matching: Vec<_> = class_fields
            .iter()
            .filter(|candidate| candidate.name.raw().0 == field.name.0.as_slice())
            .collect();
        if matching.len() != 1
            || matching[0].descriptor.raw().0 != key.0.as_slice()
            || matching[0].access_flags & (0x0002 | 0x0008) != 0x0002
        {
            return Ok(None);
        }
        let duplicate_inputs = stack_operands(duplicate);
        let [(_, receiver_source), (_, value_source)] = duplicate_inputs.as_slice() else {
            return Ok(None);
        };
        let (Some((_, receiver_loaded)), Some((_, value_loaded)), Some((_, return_copy))) = (
            stack_writes(receiver_load).first().copied(),
            stack_writes(value_load).first().copied(),
            stack_operands(returns).first().copied(),
        ) else {
            return Ok(None);
        };
        let (Some(receiver_copy), Some(field_copy)) = (shape.receiver, shape.value) else {
            return Ok(None);
        };
        // What the frames must state for the loaded value and both of its copies: one slot kind
        // per table row, the way the boolean slice stated `Value::Int` outright.
        let value_type_matches = |actual: &Value| match table.value {
            AccessorSlotKind::Int => matches!(actual, Value::Int),
            AccessorSlotKind::Float => matches!(actual, Value::Float),
            AccessorSlotKind::Long => matches!(actual, Value::Long),
            AccessorSlotKind::Double => matches!(actual, Value::Double),
            // A reference slot is named with the component's own descriptor spelling — the table
            // key itself, `L…;` and `[…` alike (`frame.rs`'s `component_frame_type`).
            AccessorSlotKind::Reference => {
                matches!(actual, Value::Ref(RefType::Named { name, .. }) if name.as_slice() == key.0.as_slice())
            }
        };
        let outputs = stack_writes(duplicate);
        if outputs.len() != 3
            || receiver_source != &receiver_loaded
            || value_source != &value_loaded
            || !value_type_matches(ssa.value(value_loaded).ty())
            || !value_type_matches(ssa.value(field_copy).ty())
            || !value_type_matches(ssa.value(return_copy).ty())
            || duplicate
                .reads()
                .iter()
                .any(|(slot, _)| matches!(slot, Slot::Local(_)))
            || [receiver_copy, field_copy, return_copy]
                .iter()
                .collect::<BTreeSet<_>>()
                .len()
                != 3
            || ![receiver_copy, field_copy, return_copy]
                .iter()
                .all(|id| outputs.iter().any(|(_, output)| output == id) && comes_from(ssa, *id, 2))
            || !only_use_at(ssa, receiver_loaded, 2)
            || !only_use_at(ssa, value_loaded, 2)
            || !only_use_at(ssa, receiver_copy, 3)
            || !only_use_at(ssa, field_copy, 3)
            || !only_use_at(ssa, return_copy, 6)
        {
            return Ok(None);
        }
        Ok(Some(Self {
            assignment: LongAssignmentResult {
                receiver_source: receiver_loaded,
                parameter_source: value_loaded,
                receiver_copy,
                field_copy,
                store_bci: 3,
                return_bci: 6,
                anchors: [0, 1, 2],
            },
            expected_descriptor: key,
        }))
    }
}

pub(crate) fn stack_writes(instruction: &SsaInstruction) -> Vec<(Slot, ValueId)> {
    let mut writes: Vec<_> = instruction
        .writes()
        .iter()
        .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
        .copied()
        .collect();
    writes.sort_by_key(|(slot, _)| match slot {
        Slot::Stack(depth) => *depth,
        Slot::Local(slot) => u32::from(*slot),
    });
    writes
}

pub(crate) fn only_use_at(ssa: &SsaTable, value: ValueId, bci: u32) -> bool {
    matches!(ssa.value(value).uses(), [usage] if usage.bci() == Some(bci))
}

#[derive(Clone)]
pub(crate) enum PostfixTarget {
    Field { receiver: ValueId, name: String },
}

impl PostfixUpdates {
    pub(crate) fn owns(&self, bci: u32) -> bool {
        self.owned.contains(&bci)
    }

    pub(crate) fn at_return(&self, bci: u32) -> Option<&PostfixUpdate> {
        self.returns.get(&bci)
    }

    pub(crate) fn refusal_at(&self, bci: u32) -> Option<&[u32]> {
        self.refusals.get(&bci).map(Vec::as_slice)
    }

    /// The snapshot one value is, when a proved increment's pre-update value is that value.
    pub(crate) fn snapshot_at(&self, value: ValueId) -> Option<&SnapshotValue> {
        self.snapshots.get(&value)
    }

    /// Whether the instruction at `bci` is an `iinc` this plan absorbed into the postfix expression
    /// that reads `denotes` from local `slot`, evaluated where `at` is.
    ///
    /// The text performs that increment inside the consumer's own statement, so a read the text
    /// evaluates *before* it — every read of the pre-update value whose own instruction precedes the
    /// increment — still sees the value the bytecode's slot held there. Only such a read is
    /// answered by this: the increment's own written value stays invisible, and a later statement's
    /// read of it keeps its refusal.
    pub(crate) fn absorbs_increment(&self, slot: u16, denotes: ValueId, bci: u32, at: u32) -> bool {
        self.snapshots.values().any(|snapshot| {
            snapshot.update == bci
                && snapshot.consumer <= at
                && matches!(
                    &snapshot.target,
                    SnapshotTarget::Local { slot: absorbed, old, .. }
                        if *absorbed == slot && *old == denotes
                )
        })
    }

    /// The return-position plan and the consumer-position snapshots as one plan. The two owned sets
    /// are disjoint by construction: a snapshot whose instructions the return proof owns is never
    /// claimed, and the snapshot proof runs after it.
    pub(crate) fn absorb(&mut self, other: PostfixUpdates) {
        self.owned.extend(other.owned);
        self.returns.extend(other.returns);
        self.refusals.extend(other.refusals);
        self.snapshots.extend(other.snapshots);
    }

    pub(crate) fn prove(
        ssa: &SsaTable,
        operations: &Operations,
        fields: &field::Plan,
        compounds: &CompoundAssignments,
        scope: PostfixProveScope<'_>,
        budget: &mut Budget,
    ) -> Result<Self, StopReason> {
        let PostfixProveScope {
            class_fields,
            declaring_class,
            legacy_returns,
        } = scope;
        let mut plan = Self::default();
        let mut effects = None;
        for block in ssa.blocks() {
            for (position, returns) in block.instructions().iter().enumerate() {
                let at = returns.bci();
                if returns.opcode() != 0xac || legacy_returns.contains(&at) || position < 6 {
                    continue;
                }
                if !block.instructions()[..position]
                    .iter()
                    .any(|instruction| matches!(instruction.opcode(), OPCODE_DUP_X1 | 0x5b))
                {
                    continue;
                }
                poll(budget, Some(at))?;
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
                let window = &block.instructions()[position - 6..=position];
                let proved = prove_postfix_field(
                    ssa,
                    operations,
                    fields,
                    class_fields,
                    declaring_class,
                    block,
                    window,
                    budget,
                )?;
                if let Some(update) = proved {
                    if effects.is_none() {
                        effects = Some(index_postfix_effects(ssa, budget)?);
                    }
                    if postfix_handlers_match(
                        effects
                            .as_ref()
                            .expect("the candidate built an effects index"),
                        block.block(),
                        &update,
                        budget,
                    )? && update
                        .anchors
                        .iter()
                        .chain(std::iter::once(&update.store))
                        .all(|bci| !plan.owned.contains(bci))
                    {
                        plan.owned.extend(update.anchors.iter().copied());
                        plan.owned.insert(update.store);
                        plan.returns.insert(at, update);
                        continue;
                    }
                }
                // An unproved old-value chain is refused as one physical interval. Earlier
                // independent effects stay at their original statement positions; its operand
                // producers are quoted for provenance but are not silently claimed as Java text.
                if let Some(start) =
                    postfix_refusal_candidate(ssa, compounds, block, position, budget)?
                {
                    let mut sources = BTreeSet::new();
                    let context = ExpressionBciContext {
                        ssa,
                        operations,
                        fields,
                        block,
                        start: 0,
                        end: start,
                    };
                    for (_, value) in stack_operands(&block.instructions()[start]) {
                        let mut dependencies = BTreeSet::new();
                        if collect_expression_bcis(
                            &context,
                            value,
                            &mut dependencies,
                            &mut BTreeSet::new(),
                            budget,
                            0,
                        )? {
                            sources.extend(dependencies);
                        }
                    }
                    let mut bcis: Vec<u32> = sources.into_iter().collect();
                    for instruction in &block.instructions()[start..=position] {
                        poll(budget, Some(instruction.bci()))?;
                        charge(
                            budget,
                            CountedBudgetDimension::AnalysisSteps,
                            1,
                            Some(instruction.bci()),
                        )?;
                        bcis.push(instruction.bci());
                        if instruction.bci() != at {
                            plan.owned.insert(instruction.bci());
                        }
                    }
                    plan.refusals.insert(at, bcis);
                }
            }
        }
        Ok(plan)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PostfixProveScope<'a> {
    pub(crate) class_fields: Option<&'a [jarde_reader::classfile::MemberHeader]>,
    pub(crate) declaring_class: Option<&'a str>,
    pub(crate) legacy_returns: &'a BTreeSet<u32>,
}

/// The consumer of one proved snapshot: where the old value is read, in the block that holds it.
pub(crate) struct SnapshotConsumer {
    pub(crate) bci: u32,
}

/// Confirms that the exact physical LocalVariable has only the foreach init and iterator reads.
/// This optional gate runs before publishing the loop; later cleanup relies on its exact relation.
pub(crate) fn iterator_variable_accesses_closed(
    code: &MethodCodeFacts,
    operations: &Operations,
    reuse: &reuse::Plan,
    variable: LocalVariable,
    expected: [u32; 3],
    budget: &mut Budget,
    at: u32,
) -> Result<bool, StopReason> {
    if code.stopped_at.is_some() {
        return Ok(false);
    }
    let operands = code.operands();
    if operands.len() != code.instructions.len() {
        return Ok(false);
    }
    let mut accesses = [0u32; 3];
    let mut store_count = 0usize;
    let mut load_count = 0usize;
    for (instruction, operand) in code.instructions.iter().zip(operands) {
        let bci = instruction.bci;
        poll(budget, Some(at))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        let opcode = operand.effective_opcode;
        let local_opcode = matches!(opcode, 0x15..=0x2d | 0x36..=0x4e | 0x84 | 0xa9);
        let Some(local) = operand.local else {
            if local_opcode {
                return Ok(false);
            }
            continue;
        };
        let slot = local.index;
        if slot != variable.slot() {
            continue;
        }
        let Some(at_variable) = reuse.variable_at(slot, bci) else {
            return Ok(false);
        };
        if at_variable != variable {
            continue;
        }
        let Some(operation) = operations.get(bci) else {
            return Ok(false);
        };
        match (opcode, operation) {
            (
                0x15..=0x2d,
                Operation::Load {
                    slot: operation_slot,
                },
            ) if *operation_slot == slot => {
                load_count += 1;
                if load_count <= 2 {
                    accesses[load_count] = bci;
                }
            }
            (
                0x36..=0x4e,
                Operation::Store {
                    slot: operation_slot,
                },
            ) if *operation_slot == slot => {
                store_count += 1;
                accesses[0] = bci;
            }
            (
                0x84,
                Operation::Increment {
                    slot: operation_slot,
                    ..
                },
            ) if *operation_slot == slot => return Ok(false),
            _ => return Ok(false),
        }
    }
    Ok(store_count == 1 && load_count == 2 && accesses == expected)
}

#[derive(Clone, Copy)]
pub(crate) struct IteratorDeclEnv<'a> {
    pub(crate) declarations: &'a Declarations,
    pub(crate) declared: &'a BTreeSet<LocalVariable>,
    pub(crate) names: &'a NameTable,
    pub(crate) reuse: &'a reuse::Plan,
}

#[derive(Clone, Copy)]
pub(crate) struct IteratorLoopCandidate<'a> {
    pub(crate) statements: &'a [Stmt],
    pub(crate) path: &'a [u32],
    pub(crate) iterator_name: &'a str,
    pub(crate) slot: u16,
    pub(crate) named_catch_slot: bool,
    pub(crate) init_index: usize,
    pub(crate) init_call_bci: u32,
    pub(crate) access_bcis: [u32; 3],
    pub(crate) init_store_bci: u32,
}

/// Finds a removable current-list declaration, or verifies the complete visible owner for an
/// already emitted ancestor declaration. `None` means the facts are incomplete; the inner index
/// names a separate blank row. The boolean marks a declaration absent from this list, whose
/// proved ancestor owner requires the stricter empty-declaration gap rule.
pub(crate) fn iterator_declaration_for_loop(
    env: IteratorDeclEnv<'_>,
    candidate: IteratorLoopCandidate<'_>,
    budget: &mut Budget,
) -> Result<Option<(Option<usize>, bool)>, StopReason> {
    let IteratorDeclEnv {
        declarations,
        declared,
        names,
        reuse,
    } = env;
    let IteratorLoopCandidate {
        statements,
        path,
        iterator_name,
        slot,
        named_catch_slot,
        init_index,
        init_call_bci,
        access_bcis,
        init_store_bci,
    } = candidate;
    let first_at = access_bcis[0];
    poll(budget, Some(first_at))?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        1,
        Some(first_at),
    )?;
    let Some(variable) = reuse.variable_at(slot, first_at) else {
        return Ok(None);
    };
    for at in access_bcis.into_iter().skip(1) {
        poll(budget, Some(at))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        if reuse.variable_at(slot, at) != Some(variable) {
            return Ok(None);
        }
    }
    poll(budget, Some(init_store_bci))?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        1,
        Some(init_store_bci),
    )?;
    if names.text(variable) != Some(iterator_name) || !declared.contains(&variable) {
        return Ok(None);
    }

    poll(budget, Some(init_store_bci))?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        1,
        Some(init_store_bci),
    )?;
    let Some(placement) = declarations.placements.get(&variable) else {
        let mut has_prior_blank = false;
        for statement in &statements[..init_index] {
            let at = statement.origin.primary().bci();
            poll(budget, Some(at))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
            has_prior_blank |= matches!(
                &statement.kind,
                StmtKind::Declare {
                    ty: Type::Reference(ty),
                    name,
                    value: None,
                    ..
                } if name == iterator_name
                    && (ty == "java.util.Iterator" || ty == "Iterator")
                    && reuse.variable_at(slot, at) == Some(variable)
            );
        }
        poll(budget, Some(init_store_bci))?;
        charge(
            budget,
            CountedBudgetDimension::IrItems,
            1,
            Some(init_store_bci),
        )?;
        let exact_init_row = !has_prior_blank
            && statements.get(init_index).is_some_and(|statement| {
                statement.origin.primary().bci() == init_store_bci
                    && matches!(
                        &statement.kind,
                        StmtKind::Declare {
                            ty: Type::Reference(ty),
                            name,
                            value: Some(value),
                            ..
                        } if name == iterator_name
                            && (ty == "java.util.Iterator" || ty == "Iterator")
                            && value.origin.primary().bci() == init_call_bci
                            && matches!(
                                &value.kind,
                                ExprKind::Call {
                                    receiver: Some(receiver),
                                    name,
                                    args,
                                } if name == "iterator"
                                    && args.is_empty()
                                    && matches!(&receiver.kind, ExprKind::Local(_))
                            )
                    )
            });
        if named_catch_slot && exact_init_row {
            // The initialized row is at the enclosing Try owner. Keep the ordinary ancestor-owner
            // check below: it permits only blank declarations in the protected gap, so moving
            // this initializer into the foreach header cannot cross a visible assignment.
            return Ok(Some((None, true)));
        }
        return Ok(None);
    };
    let owner = match placement {
        DeclarationPlacement::Local { owner } | DeclarationPlacement::Elevated { owner } => owner,
        DeclarationPlacement::Incomplete { .. } => return Ok(None),
    };
    poll(budget, Some(init_store_bci))?;
    charge(
        budget,
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(owner.len().saturating_add(1)).unwrap_or(u64::MAX),
        Some(init_store_bci),
    )?;
    if !path.starts_with(owner.as_slice()) {
        return Ok(None);
    }
    let strict_owner = owner.len() < path.len();
    if strict_owner && !matches!(placement, DeclarationPlacement::Elevated { .. }) {
        return Ok(None);
    }

    let mut statement_index = None;
    for (index, statement) in statements[..init_index].iter().enumerate() {
        let at = statement.origin.primary().bci();
        poll(budget, Some(at))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        if matches!(
            &statement.kind,
            StmtKind::Declare {
                ty: Type::Reference(ty),
                name,
                value: None,
                ..
            } if name == iterator_name
                && (ty == "java.util.Iterator" || ty == "Iterator")
                && reuse.variable_at(slot, at) == Some(variable)
        ) && statement_index.replace(index).is_some()
        {
            return Ok(None);
        }
    }

    // If the exact declaration row is absent from the active list, this is a cross-list
    // Elevated owner. It is safe to remove only the init row, and only for a strict ancestor.
    let ancestor_owner = statement_index.is_none();
    if ancestor_owner
        && (!strict_owner || !matches!(placement, DeclarationPlacement::Elevated { .. }))
    {
        return Ok(None);
    }

    if let DeclarationPlacement::Elevated { .. } = placement {
        let Some(owner_declarations) = declarations.at_region.get(owner) else {
            return Ok(None);
        };
        let mut owner_variable_matches = 0usize;
        let mut owner_anchor_matches = 0usize;
        for declaration in owner_declarations {
            poll(budget, Some(declaration.at))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(declaration.at),
            )?;
            if declaration.variable == variable {
                owner_variable_matches += 1;
                if declaration.at == init_store_bci
                    && matches!(&declaration.ty, Type::Reference(ty)
                        if ty == "java.util.Iterator" || ty == "Iterator")
                {
                    owner_anchor_matches += 1;
                }
            }
        }
        if owner_variable_matches != 1 || owner_anchor_matches != 1 {
            return Ok(None);
        }
    } else if statement_index.is_none() {
        return Ok(None);
    }

    Ok(Some((statement_index, ancestor_owner)))
}

/// Checks every use of one iterator value. Phi operands are counted by exact ValueId, while
/// replacement following is used only to prove that each matching historical arm still denotes
/// this iterator. Unrelated Phis in the same block are intentionally outside this proof.
pub(crate) fn iterator_phi_use_ownership(
    ssa: &SsaTable,
    iterator_value: ValueId,
    allowed_loads: [u32; 2],
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    iterator_phi_use_ownership_with_terminal_phi(ssa, iterator_value, allowed_loads, None, budget)
}

pub(crate) fn is_terminal_mixed_iterator_phi(
    slot_matches_iterator: bool,
    replaced_by: Option<ValueId>,
    has_uses: bool,
    has_other_value_input: bool,
) -> bool {
    slot_matches_iterator && replaced_by.is_none() && !has_uses && has_other_value_input
}

/// The ordinary protected foreach can leave one additional SSA use: a local phi at the
/// try/catch continuation that merges the live iterator value with the caught-store value. It is
/// safe to ignore only when that exact local phi is terminal (no SSA consumers) and unresolved
/// (not a replacement alias). Every use of the iterator and every phi operand is still inventoried
/// below; a live handler/catch use remains a rejection.
pub(crate) fn iterator_phi_use_ownership_with_terminal_phi(
    ssa: &SsaTable,
    iterator_value: ValueId,
    allowed_loads: [u32; 2],
    terminal_local_slot: Option<u16>,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    pub(crate) fn resolves_to(
        ssa: &SsaTable,
        mut value: ValueId,
        target: ValueId,
        budget: &mut Budget,
        at: u32,
    ) -> Result<bool, StopReason> {
        for _ in 0..=ssa.phis().len() {
            poll(budget, Some(at))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
            if value == target {
                return Ok(true);
            }
            let Some(replacement) = ssa.value(value).replaced_by() else {
                return Ok(false);
            };
            value = replacement;
        }
        Ok(false)
    }

    let mut none_uses_by_block = BTreeMap::<CanonicalBlockId, usize>::new();
    for use_ in ssa.value(iterator_value).uses() {
        let at = use_.block().bci();
        poll(budget, Some(at))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
        if let Some(bci) = use_.bci() {
            if !allowed_loads.contains(&bci) {
                return Ok(false);
            }
        } else {
            if terminal_local_slot.is_some() {
                let fresh_block = !none_uses_by_block.contains_key(use_.block());
                charge(
                    budget,
                    CountedBudgetDimension::IrItems,
                    u64::try_from(use_.block().path().len())
                        .unwrap_or(u64::MAX)
                        .saturating_add(u64::from(fresh_block)),
                    Some(at),
                )?;
            }
            let count = none_uses_by_block.entry(use_.block().clone()).or_default();
            let Some(next_count) = count.checked_add(1) else {
                return Ok(false);
            };
            *count = next_count;
        }
    }

    for (block, expected_occurrences) in none_uses_by_block {
        let at = block.bci();
        let mut matching_phis = 0usize;
        let mut exact_occurrences = 0usize;
        for phi in ssa.phis() {
            poll(budget, Some(at))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
            if phi.block() != &block {
                continue;
            }
            let mut phi_occurrences = 0usize;
            let mut has_other_value_input = false;
            for input in phi.inputs() {
                poll(budget, Some(at))?;
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
                match input {
                    PhiInput::Value(value) => {
                        if *value == iterator_value {
                            let Some(next_count) = phi_occurrences.checked_add(1) else {
                                return Ok(false);
                            };
                            phi_occurrences = next_count;
                        } else {
                            has_other_value_input = true;
                        }
                    }
                    PhiInput::Itself => {}
                }
            }
            if phi_occurrences == 0 {
                continue;
            }
            let Some(next_matching_phis) = matching_phis.checked_add(1) else {
                return Ok(false);
            };
            matching_phis = next_matching_phis;
            let Some(next_occurrences) = exact_occurrences.checked_add(phi_occurrences) else {
                return Ok(false);
            };
            exact_occurrences = next_occurrences;
            poll(budget, Some(at))?;
            charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
            let phi_value = ssa.value(phi.value());
            let terminal_mixed_phi = is_terminal_mixed_iterator_phi(
                terminal_local_slot.is_some_and(|slot| phi.slot() == Slot::Local(slot)),
                phi_value.replaced_by(),
                !phi_value.uses().is_empty(),
                has_other_value_input,
            );
            let replacement_proves_iterator = if terminal_mixed_phi {
                false
            } else {
                phi_value.replaced_by().is_some()
                    && phi_value.uses().is_empty()
                    && resolves_to(ssa, phi.value(), iterator_value, budget, at)?
            };
            if !terminal_mixed_phi && !replacement_proves_iterator {
                return Ok(false);
            }
            for input in phi.inputs() {
                poll(budget, Some(at))?;
                charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(at))?;
                if !terminal_mixed_phi
                    && let PhiInput::Value(value) = input
                    && !resolves_to(ssa, *value, iterator_value, budget, at)?
                {
                    return Ok(false);
                }
            }
        }
        if matching_phis == 0 || exact_occurrences != expected_occurrences {
            return Ok(false);
        }
    }
    Ok(true)
}

impl UnitFieldUpdates {
    pub(crate) fn prove(
        ssa: &SsaTable,
        operations: &Operations,
        fields: &field::Plan,
        class_fields: Option<&[jarde_reader::classfile::MemberHeader]>,
        declaring_class: Option<&str>,
        has_receiver: bool,
        budget: &mut Budget,
    ) -> Result<Self, StopReason> {
        let mut plan = Self::default();
        let mut effects = None;
        for block in ssa.blocks() {
            for (position, returns) in block.instructions().iter().enumerate() {
                if returns.opcode() != 0xb1
                    || !matches!(operations.get(returns.bci()), Some(Operation::Return))
                    || !stack_operands(returns).is_empty()
                {
                    continue;
                }
                let instructions = block.instructions();
                let mut update = None;
                if position >= 6 {
                    let window = &instructions[position - 6..=position];
                    if unit_instance_candidate(window, operations) {
                        if effects.is_none() {
                            effects = Some(index_postfix_effects(ssa, budget)?);
                        }
                        update = prove_unit_instance_update(
                            UnitFieldUpdateContext {
                                ssa,
                                operations,
                                fields,
                                class_fields,
                                declaring_class,
                                effects: effects.as_ref().expect("candidate initializes effects"),
                            },
                            has_receiver,
                            block,
                            window,
                            budget,
                        )?;
                    }
                }
                if update.is_none() && position >= 4 {
                    let window = &instructions[position - 4..=position];
                    if unit_static_candidate(window, operations) {
                        if effects.is_none() {
                            effects = Some(index_postfix_effects(ssa, budget)?);
                        }
                        update = prove_unit_static_update(
                            UnitFieldUpdateContext {
                                ssa,
                                operations,
                                fields,
                                class_fields,
                                declaring_class,
                                effects: effects.as_ref().expect("candidate initializes effects"),
                            },
                            block,
                            window,
                            budget,
                        )?;
                    }
                }
                if let Some(update) = update {
                    plan.owned.extend(update.anchors.iter().copied());
                    plan.statements.insert(update.store, update);
                }
            }
        }
        Ok(plan)
    }

    pub(crate) fn statement_at(&self, store: u32) -> Option<&UnitFieldUpdate> {
        self.statements.get(&store)
    }

    pub(crate) fn owns(&self, bci: u32) -> bool {
        self.owned.contains(&bci)
    }
}

pub(crate) const ACC_VOLATILE_FIELD: u16 = 0x0040;
pub(crate) const ACC_FINAL_FIELD: u16 = 0x0010;

pub(crate) fn unit_instance_candidate(window: &[SsaInstruction], operations: &Operations) -> bool {
    matches!(window, [load, dup, read, one, add, store, returns]
        if [load.opcode(), dup.opcode(), read.opcode(), one.opcode(), add.opcode(), store.opcode(), returns.opcode()]
            == [0x2a, OPCODE_DUP, 0xb4, 0x04, 0x60, 0xb5, 0xb1]
            && matches!(operations.get(one.bci()), Some(Operation::Push(ConstantValue::Int(1))))
            && matches!(operations.get(add.bci()), Some(Operation::Arithmetic { op: ArithmeticOp::Add }))
            && matches!(operations.get(returns.bci()), Some(Operation::Return)))
}

pub(crate) fn unit_static_candidate(window: &[SsaInstruction], operations: &Operations) -> bool {
    matches!(window, [read, one, sub, store, returns]
        if [read.opcode(), one.opcode(), sub.opcode(), store.opcode(), returns.opcode()]
            == [0xb2, 0x04, 0x64, 0xb3, 0xb1]
            && matches!(operations.get(one.bci()), Some(Operation::Push(ConstantValue::Int(1))))
            && matches!(operations.get(sub.bci()), Some(Operation::Arithmetic { op: ArithmeticOp::Subtract }))
            && matches!(operations.get(returns.bci()), Some(Operation::Return)))
}

pub(crate) fn declared_field_is_updateable_int(
    class_fields: Option<&[jarde_reader::classfile::MemberHeader]>,
    name: &JvmBytes,
    is_static: bool,
) -> bool {
    let Some(class_fields) = class_fields else {
        return false;
    };
    let mut matches = class_fields.iter().filter(|field| {
        field.name.raw().0.as_slice() == name.0.as_slice()
            && field.descriptor.raw().0.as_slice() == b"I"
    });
    let Some(field) = matches.next() else {
        return false;
    };
    matches.next().is_none()
        && (field.access_flags & crate::facts::ACC_STATIC != 0) == is_static
        && field.access_flags & (ACC_VOLATILE_FIELD | ACC_FINAL_FIELD) == 0
}

/// The declared flags of the one matching field of the class this run declares, when the run
/// carries that class's own field table and the updated member is the declaring class's own —
/// the only field table this layer can read. The match is the statement-unit slice's own
/// (`declared_field_is_updateable_int`): the unique `int`-typed field of that name, static or
/// instance as the access states. `None` states "no flag evidence here", which the value-chain
/// fidelity gate reads as "nothing to refuse on": unlike the unit slice — whose own contract
/// requires the declaration proof for the update it spells — the suffix chain's gate only
/// refuses on a flag word it has actually read from the same class header.
pub(crate) fn declared_field_flags(
    class_fields: Option<&[jarde_reader::classfile::MemberHeader]>,
    declaring_class: Option<&str>,
    owner: &JvmBytes,
    name: &JvmBytes,
    is_static: bool,
) -> Option<u16> {
    if *owner != JvmBytes::from_unicode(declaring_class?) {
        return None;
    }
    let mut matches = class_fields?.iter().filter(|field| {
        field.name.raw().0.as_slice() == name.0.as_slice()
            && field.descriptor.raw().0.as_slice() == b"I"
    });
    let field = matches.next()?;
    if matches.next().is_some() || (field.access_flags & crate::facts::ACC_STATIC != 0) != is_static
    {
        return None;
    }
    Some(field.access_flags)
}

pub(crate) fn unit_handlers_are_empty(
    effects: &BTreeMap<(CanonicalBlockId, u32), &jarde_jvm::method_ir::CanonicalInstructionEffect>,
    block: &CanonicalBlockId,
    window: &[SsaInstruction],
) -> bool {
    window.iter().all(|instruction| {
        effects
            .get(&(block.clone(), instruction.bci()))
            .is_some_and(|effect| effect.handlers().is_empty())
    })
}

#[derive(Clone, Copy)]
pub(crate) struct UnitFieldUpdateContext<'a> {
    pub(crate) ssa: &'a SsaTable,
    pub(crate) operations: &'a Operations,
    pub(crate) fields: &'a field::Plan,
    pub(crate) class_fields: Option<&'a [jarde_reader::classfile::MemberHeader]>,
    pub(crate) declaring_class: Option<&'a str>,
    pub(crate) effects:
        &'a BTreeMap<(CanonicalBlockId, u32), &'a jarde_jvm::method_ir::CanonicalInstructionEffect>,
}

pub(crate) fn prove_unit_instance_update(
    ctx: UnitFieldUpdateContext<'_>,
    has_receiver: bool,
    block: &jarde_jvm::method_ir::SsaBlock,
    window: &[SsaInstruction],
    budget: &mut Budget,
) -> Result<Option<UnitFieldUpdate>, StopReason> {
    let UnitFieldUpdateContext {
        ssa,
        operations,
        fields,
        class_fields,
        declaring_class,
        effects,
    } = ctx;
    let [load, dup, read, one, add, store, returns] = window else {
        return Ok(None);
    };
    for instruction in window {
        poll(budget, Some(instruction.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(instruction.bci()),
        )?;
    }
    let Some(declaring_class) = declaring_class else {
        return Ok(None);
    };
    let Some((read_field, read_shape)) = fields.claim(read.bci()) else {
        return Ok(None);
    };
    let Some((write_field, write_shape)) = fields.claim(store.bci()) else {
        return Ok(None);
    };
    if !has_receiver
        || !matches!(
            operations.get(load.bci()),
            Some(Operation::Load { slot: 0 })
        )
        || !matches!(
            operations.get(read.bci()),
            Some(Operation::Field {
                access: FieldAccess::Read,
                ..
            })
        )
        || !matches!(
            operations.get(store.bci()),
            Some(Operation::Field {
                access: FieldAccess::Write,
                ..
            })
        )
        || read_field.access != FieldAccess::Read
        || write_field.access != FieldAccess::Write
        || read_field.is_static
        || write_field.is_static
        || read_field.owner != JvmBytes::from_unicode(declaring_class)
        || write_field.owner != JvmBytes::from_unicode(declaring_class)
        || read_field.owner != write_field.owner
        || read_field.name != write_field.name
        || read_field.descriptor.0.as_slice() != b"I"
        || read_field.descriptor != write_field.descriptor
        || !declared_field_is_updateable_int(class_fields, &read_field.name, false)
        || read_shape.writes()
        || !write_shape.writes()
        || !unit_handlers_are_empty(effects, block.block(), window)
    {
        return Ok(None);
    }
    let Some((_, loaded_receiver)) = one_stack_output(load) else {
        return Ok(None);
    };
    let Some((_, dup_input)) = single_stack_read(dup) else {
        return Ok(None);
    };
    let copies = stack_outputs(dup);
    let Some(read_receiver) = read_shape.receiver else {
        return Ok(None);
    };
    let Some(write_receiver) = write_shape.receiver else {
        return Ok(None);
    };
    let Some((_, old)) = one_stack_output(read) else {
        return Ok(None);
    };
    let Some((_, one_value)) = one_stack_output(one) else {
        return Ok(None);
    };
    let Some(sum) = one_stack_output(add).map(|(_, value)| value) else {
        return Ok(None);
    };
    let Some((left, right)) = two_stack_values(add) else {
        return Ok(None);
    };
    if loaded_receiver != dup_input
        || copies.len() != 2
        || copies[0].1 == copies[1].1
        || read_receiver == write_receiver
        || !copies.iter().any(|(_, value)| *value == read_receiver)
        || !copies.iter().any(|(_, value)| *value == write_receiver)
        || !comes_from(ssa, dup_input, load.bci())
        || !comes_from(ssa, read_receiver, dup.bci())
        || !comes_from(ssa, write_receiver, dup.bci())
        || write_shape.value != Some(sum)
        || !(comes_from(ssa, left, read.bci()) && comes_from(ssa, right, one.bci()))
        || !only_use_at(ssa, loaded_receiver, dup.bci())
        || !only_use_at(ssa, read_receiver, read.bci())
        || !only_use_at(ssa, write_receiver, store.bci())
        || !only_use_at(ssa, old, add.bci())
        || !only_use_at(ssa, one_value, add.bci())
        || !only_use_at(ssa, sum, store.bci())
        || !stack_operands(returns).is_empty()
    {
        return Ok(None);
    }
    Ok(Some(UnitFieldUpdate {
        owner: read_field.owner.to_unicode().expect("claimed scalar owner"),
        name: read_field.spelled_name(),
        static_field: false,
        direction: PostfixDirection::Increment,
        load: Some(load.bci()),
        read: read.bci(),
        store: store.bci(),
        anchors: vec![load.bci(), dup.bci(), read.bci(), one.bci(), add.bci()],
    }))
}

pub(crate) fn prove_unit_static_update(
    ctx: UnitFieldUpdateContext<'_>,
    block: &jarde_jvm::method_ir::SsaBlock,
    window: &[SsaInstruction],
    budget: &mut Budget,
) -> Result<Option<UnitFieldUpdate>, StopReason> {
    let UnitFieldUpdateContext {
        ssa,
        operations,
        fields,
        class_fields,
        declaring_class,
        effects,
    } = ctx;
    let [read, one, sub, store, returns] = window else {
        return Ok(None);
    };
    for instruction in window {
        poll(budget, Some(instruction.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(instruction.bci()),
        )?;
    }
    let Some(declaring_class) = declaring_class else {
        return Ok(None);
    };
    let Some((read_field, read_shape)) = fields.claim(read.bci()) else {
        return Ok(None);
    };
    let Some((write_field, write_shape)) = fields.claim(store.bci()) else {
        return Ok(None);
    };
    if !matches!(
        operations.get(read.bci()),
        Some(Operation::Field {
            access: FieldAccess::Read,
            ..
        })
    ) || !matches!(
        operations.get(store.bci()),
        Some(Operation::Field {
            access: FieldAccess::Write,
            ..
        })
    ) || read_field.access != FieldAccess::Read
        || write_field.access != FieldAccess::Write
        || !read_field.is_static
        || !write_field.is_static
        || read_field.owner != JvmBytes::from_unicode(declaring_class)
        || write_field.owner != JvmBytes::from_unicode(declaring_class)
        || read_field.owner != write_field.owner
        || read_field.name != write_field.name
        || read_field.descriptor.0.as_slice() != b"I"
        || read_field.descriptor != write_field.descriptor
        || !declared_field_is_updateable_int(class_fields, &read_field.name, true)
        || read_shape.receiver.is_some()
        || read_shape.writes()
        || write_shape.receiver.is_some()
        || !write_shape.writes()
        || !unit_handlers_are_empty(effects, block.block(), window)
    {
        return Ok(None);
    }
    let Some((_, old)) = one_stack_output(read) else {
        return Ok(None);
    };
    let Some((_, one_value)) = one_stack_output(one) else {
        return Ok(None);
    };
    let Some(difference) = one_stack_output(sub).map(|(_, value)| value) else {
        return Ok(None);
    };
    let Some((left, right)) = two_stack_values(sub) else {
        return Ok(None);
    };
    if !matches!(
        operations.get(one.bci()),
        Some(Operation::Push(ConstantValue::Int(1)))
    ) || write_shape.value != Some(difference)
        || !(comes_from(ssa, left, read.bci()) && comes_from(ssa, right, one.bci()))
        || !only_use_at(ssa, old, sub.bci())
        || !only_use_at(ssa, one_value, sub.bci())
        || !only_use_at(ssa, difference, store.bci())
        || !stack_operands(returns).is_empty()
    {
        return Ok(None);
    }
    Ok(Some(UnitFieldUpdate {
        owner: read_field.owner.to_unicode().expect("claimed scalar owner"),
        name: read_field.spelled_name(),
        static_field: true,
        direction: PostfixDirection::Decrement,
        load: None,
        read: read.bci(),
        store: store.bci(),
        anchors: vec![read.bci(), one.bci(), sub.bci()],
    }))
}

pub(crate) fn index_postfix_effects<'a>(
    ssa: &'a SsaTable,
    budget: &mut Budget,
) -> Result<
    BTreeMap<(CanonicalBlockId, u32), &'a jarde_jvm::method_ir::CanonicalInstructionEffect>,
    StopReason,
> {
    let mut effects = BTreeMap::new();
    for effect in ssa.effects().instructions() {
        poll(budget, Some(effect.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(effect.bci()),
        )?;
        effects.insert((effect.block().clone(), effect.bci()), effect);
    }
    Ok(effects)
}

pub(crate) fn postfix_refusal_candidate(
    ssa: &SsaTable,
    compounds: &CompoundAssignments,
    block: &jarde_jvm::method_ir::SsaBlock,
    return_pos: usize,
    budget: &mut Budget,
) -> Result<Option<usize>, StopReason> {
    let instructions = block.instructions();
    let returned_value = single_stack_read(&instructions[return_pos]).map(|(_, value)| value);
    for read_pos in 1..return_pos.saturating_sub(3) {
        let read = &instructions[read_pos];
        poll(budget, Some(read.bci()))?;
        charge(
            budget,
            CountedBudgetDimension::AnalysisSteps,
            1,
            Some(read.bci()),
        )?;
        let copy = &instructions[read_pos + 1];
        let field = read.opcode() == 0xb4 && copy.opcode() == OPCODE_DUP_X1;
        let array = read.opcode() == 0x2e && copy.opcode() == 0x5b;
        if !(field || array)
            || instructions[read_pos + 2].opcode() != 0x04
            || instructions[read_pos + 3].opcode() != 0x60
        {
            continue;
        }
        if array && compounds.owns_expr_instruction(read.bci()) {
            continue;
        }
        let duplicate = &instructions[read_pos - 1];
        if duplicate.opcode() != if field { OPCODE_DUP } else { 0x5c } {
            continue;
        }
        if array {
            // Only flag an unproved return-position array postfix when `ireturn` actually returns
            // the `dup_x2` bottom copy (or a direct `dup` of it); earlier expression-position
            // updates (e.g. `int x = a[i]++; return x;` or `return a[i]++ + (i = 5);`) are not
            // failed return-position postfix shapes.
            let Some(saved) = stack_outputs(copy).first().map(|(_, value)| *value) else {
                continue;
            };
            let returns_saved = returned_value.is_some_and(|ret| {
                ret == saved
                    || definition_in_block(ssa, ret, block.block())
                        .and_then(|bci| instruction_in_block(block, bci))
                        .is_some_and(|def| {
                            def.opcode() == OPCODE_DUP && copy_source(def, ret) == Some(saved)
                        })
            });
            if !returns_saved {
                continue;
            }
        }
        for instruction in &instructions[read_pos + 4..return_pos] {
            poll(budget, Some(instruction.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::AnalysisSteps,
                1,
                Some(instruction.bci()),
            )?;
            if instruction.opcode() == if field { 0xb5 } else { 0x4f } {
                return Ok(Some(read_pos - 1));
            }
        }
    }
    Ok(None)
}

/// A canonical block may cross an exception-table range boundary. Moving an operand into the
/// returned Java expression is safe only when every physical instruction it absorbs has the same
/// ordered handler targets as that lexical return position. Requiring this even for nonthrowing
/// copies keeps the proof simple and deliberately rejects a boundary it cannot represent.
pub(crate) fn postfix_handlers_match(
    effects: &BTreeMap<(CanonicalBlockId, u32), &jarde_jvm::method_ir::CanonicalInstructionEffect>,
    block: &CanonicalBlockId,
    update: &PostfixUpdate,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    let Some(return_effect) = effects.get(&(block.clone(), update.returns)) else {
        return Ok(false);
    };
    let expected = return_effect.handlers();
    for bci in update.anchors.iter().chain(std::iter::once(&update.store)) {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::AnalysisSteps, 1, Some(*bci))?;
        let Some(effect) = effects.get(&(block.clone(), *bci)) else {
            return Ok(false);
        };
        if effect.handlers() != expected {
            return Ok(false);
        }
    }
    Ok(true)
}
