//! A source-local load saved for a pure integer assignment after an intervening update.
//! This is separate from parameter admission: the local's declaration must be proved too.
//! The ordinary binding planner and transaction still own every saved name and statement.
use super::*;

fn bill(budget: &mut Budget, dimension: CountedBudgetDimension, at: u32) -> Result<(), StopReason> {
    charge(budget, dimension, 1, Some(at))?;
    poll(budget, Some(at))
}

impl Builder<'_> {
    /// Certify the whole entry-block prefix through a Store, including its first declaration.
    /// One unsplit int local is initialized by a pure expression, then changed only by unowned
    /// increments before the assignment. All stack values have exactly one forward consumer.
    /// Thus every stale leaf of the Store RHS is independently retained by the ordinary binding
    /// planner; proving only the requested leaf would leave a saved declaration before a refused
    /// sibling. No expression is rendered and no builder state is published during this proof.
    pub(super) fn source_local_snapshot(
        &mut self,
        saved: ValueId,
        producer: u32,
        reader: u32,
    ) -> Result<bool, StopReason> {
        bill(self.budget, CountedBudgetDimension::AnalysisSteps, producer)?;
        let Some(Operation::Load { slot }) = self.operations.get(producer) else {
            return Ok(false);
        };
        let slot = *slot;
        if slot < self.parameters
            || producer >= reader
            || !matches!(self.operations.get(reader), Some(Operation::Store { slot: target }) if *target == slot)
        {
            return Ok(false);
        }
        let Some(block) = self.block_of.get(&producer) else {
            return Ok(false);
        };
        if block.bci() != 0
            || block.is_clone()
            || self.block_of.get(&reader) != Some(block)
            || self.code.exception_handler_count != 0
            || !self.code.exception_handlers.is_empty()
        {
            return Ok(false);
        }
        // The terminal Store always changes the block's exit identity, even when the RHS
        // loads were stable, so comparing with that exit would not reject large stable trees.
        // In this proof's prefix, only iinc can end a loaded local identity before the Store.
        // Its read is that identity's last SSA use: run_block records instruction reads in
        // order, and the full prefix below excludes earlier Stores, handlers and merges.
        // This is only a necessary filter. It neither publishes a binding nor substitutes for
        // the complete proof, and stable leaves pay only these endpoint checks, with no scan.
        let Some(load) = self.instructions.get(&producer).copied() else {
            return Ok(false);
        };
        let mut denotes = None;
        for (read_slot, value) in load.reads() {
            bill(self.budget, CountedBudgetDimension::AnalysisSteps, producer)?;
            if *read_slot != Slot::Local(slot) || denotes.replace(*value).is_some() {
                return Ok(false);
            }
        }
        let Some(denotes) = denotes else {
            return Ok(false);
        };
        let mut loaded = None;
        for (written_slot, value) in load.writes() {
            bill(self.budget, CountedBudgetDimension::AnalysisSteps, producer)?;
            if !matches!(written_slot, Slot::Stack(_)) || loaded.replace(*value).is_some() {
                return Ok(false);
            }
        }
        if loaded != Some(saved) {
            return Ok(false);
        }
        bill(self.budget, CountedBudgetDimension::AnalysisSteps, producer)?;
        let local = self.ssa.value(denotes);
        if !matches!(local.def(), Definition::Instruction { block: defined_in, bci }
            if defined_in == block && *bci < producer)
        {
            return Ok(false);
        }
        let Some(last_use) = local.uses().last() else {
            return Ok(false);
        };
        let Some(update) = last_use.bci() else {
            return Ok(false);
        };
        if last_use.block() != block
            || !(producer < update && update < reader)
            || !matches!(self.operations.get(update), Some(Operation::Increment { slot: target, .. }) if *target == slot)
        {
            return Ok(false);
        }
        let block = block.clone();
        for edge in self.canonical.edges() {
            bill(self.budget, CountedBudgetDimension::AnalysisSteps, reader)?;
            if edge.to() == &block {
                return Ok(false);
            }
        }
        let variable = LocalVariable::whole(slot);
        if self.decided_type(variable) != Some(Type::Int)
            || matches!(
                self.reuse.evidence().get(usize::from(slot)),
                Some(crate::names::SlotEvidence::Split(_))
            )
            || !matches!(
                self.declarations.placements.get(&variable),
                Some(DeclarationPlacement::Local { .. })
            )
        {
            return Ok(false);
        }
        let Some(name) = self.names.text(variable) else {
            return Ok(false);
        };
        if self.undeclared.contains(name) {
            return Ok(false);
        }
        let Some(names) = self.ssa.block(&block) else {
            return Ok(false);
        };
        for (entry, _) in names.entry() {
            bill(self.budget, CountedBudgetDimension::AnalysisSteps, producer)?;
            if matches!(entry, Slot::Stack(_)) {
                return Ok(false);
            }
        }
        // Values leave this map at their sole use. A depth is the maximum leaf depth of the
        // complete pure expression, so a deep sibling cannot hide behind a shallower saved leaf.
        let mut expressions: BTreeMap<ValueId, usize> = BTreeMap::new();
        let mut loads = Vec::new();
        let mut current = None;
        let mut reached = false;
        for instruction in names.instructions() {
            let at = instruction.bci();
            if at > reader {
                break;
            }
            bill(self.budget, CountedBudgetDimension::AnalysisSteps, at)?;
            if !instruction.copies().is_empty()
                || self.postfix.owns(at)
                || self.compounds.owns_read(at)
                || self.compounds.keeps_inline(at)
                || self.chains.owns(at)
                || self.field_copies.owns(at)
                || self.sites.owns(at)
                || self.array_initializers.owns(at)
                || self.local_assignments.contains_key(&at)
                || self.compound_refused_producers.contains(&at)
                || self.binding_plans.contains_key(&at)
            {
                return Ok(false);
            }
            let (arity, local_read, local_write) =
                match (self.operations.get(at), instruction.opcode()) {
                    (Some(Operation::Push(ConstantValue::Int(_))), 0x02..=0x08 | 0x10..=0x13) => {
                        (0, false, false)
                    }
                    (Some(Operation::Load { slot: target }), 0x15 | 0x1a..=0x1d)
                        if *target == slot =>
                    {
                        (0, true, false)
                    }
                    (Some(Operation::Increment { slot: target, .. }), 0x84) if *target == slot => {
                        (0, true, true)
                    }
                    (Some(Operation::Store { slot: target }), 0x36 | 0x3b..=0x3e)
                        if *target == slot =>
                    {
                        (1, false, true)
                    }
                    (
                        Some(Operation::Arithmetic {
                            op: ArithmeticOp::Add,
                        }),
                        0x60,
                    )
                    | (
                        Some(Operation::Arithmetic {
                            op: ArithmeticOp::Subtract,
                        }),
                        0x64,
                    )
                    | (
                        Some(Operation::Arithmetic {
                            op: ArithmeticOp::Multiply,
                        }),
                        0x68,
                    ) => (2, false, false),
                    (Some(Operation::Negate), 0x74) => (1, false, false),
                    _ => return Ok(false),
                };
            if (local_read || local_write) && self.reuse.variable_at(slot, at) != Some(variable) {
                return Ok(false);
            }
            let mut read_count = 0;
            let mut depth = 0;
            for (source, input) in instruction.reads() {
                bill(self.budget, CountedBudgetDimension::AnalysisSteps, at)?;
                read_count += 1;
                if self.ssa.value(*input).ty() != &Value::Int {
                    return Ok(false);
                }
                if local_read {
                    if *source != Slot::Local(slot) || current != Some(*input) || read_count != 1 {
                        return Ok(false);
                    }
                } else {
                    if !matches!(source, Slot::Stack(_)) || read_count > arity {
                        return Ok(false);
                    }
                    let Some(input_depth) = expressions.remove(input) else {
                        return Ok(false);
                    };
                    depth = depth.max(input_depth + usize::from(!local_write));
                }
            }
            if read_count != if local_read { 1 } else { arity } || depth > MAX_VALUE_DEPTH {
                return Ok(false);
            }
            let mut output = None;
            for (target, written) in instruction.writes() {
                bill(self.budget, CountedBudgetDimension::AnalysisSteps, at)?;
                if output.replace(*written).is_some()
                    || self.ssa.value(*written).ty() != &Value::Int
                    || !matches!(self.ssa.value(*written).def(), Definition::Instruction { block: defined_in, bci } if defined_in == &block && *bci == at)
                    || if local_write {
                        *target != Slot::Local(slot)
                    } else {
                        !matches!(target, Slot::Stack(_))
                    }
                    || self.bindings.contains_key(written)
                    || self.binding_refused.contains(written)
                    || self.conditional_values.contains_key(written)
                    || self.postfix.snapshot_at(*written).is_some()
                    || self.short_circuit_operands.contains(written)
                    || self.copy_inputs.contains_key(written)
                {
                    return Ok(false);
                }
            }
            let Some(output) = output else {
                return Ok(false);
            };
            if local_write {
                if at == reader {
                    // This is an assignment to the previously declared local. Leave current at
                    // its pre-Store value: it is exactly what names in this RHS would observe.
                    if local_read || current.is_none() {
                        return Ok(false);
                    }
                    reached = true;
                } else {
                    // Only the first Store may declare the local. Later writes before the
                    // consumer are iinc, whose spelling reads the same current int identity.
                    if !local_read && current.is_some() {
                        return Ok(false);
                    }
                    current = Some(output);
                }
            } else {
                bill(self.budget, CountedBudgetDimension::AnalysisSteps, at)?;
                let [use_] = self.ssa.value(output).uses() else {
                    return Ok(false);
                };
                if use_.block() != &block
                    || !use_
                        .bci()
                        .is_some_and(|use_at| at < use_at && use_at <= reader)
                {
                    return Ok(false);
                }
                bill(self.budget, CountedBudgetDimension::IrItems, at)?;
                expressions.insert(output, depth);
                if local_read {
                    bill(self.budget, CountedBudgetDimension::IrItems, at)?;
                    loads.push((output, at, current));
                }
            }
        }
        if !reached || !expressions.is_empty() {
            return Ok(false);
        }
        let mut found_saved = false;
        for (value, at, denotes) in loads {
            bill(self.budget, CountedBudgetDimension::AnalysisSteps, at)?;
            if denotes == current {
                continue;
            }
            // Every stale sibling must have the same one terminal Store. Single-use pure
            // arithmetic cannot become another saved producer that absorbs this load, and an
            // unowned iinc separates it from the Store, so ordinary retention keeps its save.
            if self.terminal_consumer(value, 0, None)? != Some(reader) {
                return Ok(false);
            }
            poll(self.budget, Some(reader))?;
            found_saved |= value == saved && at == producer;
        }
        Ok(found_saved)
    }

    /// Unified closed-tree admission for an indirect overwritten-local snapshot in any non-clone
    /// canonical block.
    ///
    /// Unlike [`Self::nested_parameter_snapshot`] and [`Self::source_local_snapshot`], this proof
    /// admits any supported statement/branch/copy terminal consumer, unclaimed stack copies (`dup`,
    /// category-2 `dup2`), non-entry blocks, all primitive widths (including narrowed sub-int
    /// updates), and proved reference types. Every operand of `reader` and every same-block local
    /// write to any slot read by the expression tree is walked under the shared budget and depth
    /// bound so a refused sibling or write never leaves a dead `savedN` declaration behind.
    pub(super) fn indirect_overwritten_local_snapshot(
        &mut self,
        saved: ValueId,
        producer: u32,
        reader: u32,
        absorbed_conditional_blocks: &BTreeSet<CanonicalBlockId>,
    ) -> Result<bool, StopReason> {
        #[derive(Clone, Copy)]
        struct Pending {
            value: ValueId,
            eval_at: u32,
            depth: usize,
            before: u32,
        }

        bill(self.budget, CountedBudgetDimension::AnalysisSteps, producer)?;
        if producer >= reader {
            return Ok(false);
        }
        let Some(Operation::Load { slot }) = self.operations.get(producer) else {
            return Ok(false);
        };
        let slot = *slot;
        let Some(block) = self.block_of.get(&producer).cloned() else {
            return Ok(false);
        };
        if block.is_clone()
            || self.block_of.get(&reader) != Some(&block)
            || absorbed_conditional_blocks.contains(&block)
            || self.short_circuit_operands.contains(&saved)
            || !self.shares_a_declaration_region(producer, reader, false)
        {
            return Ok(false);
        }
        let Some(load_instr) = self.instructions.get(&producer).copied() else {
            return Ok(false);
        };
        let Some(denotes) = local_read(load_instr, slot) else {
            return Ok(false);
        };
        if one_stack_output(load_instr).map(|(_, value)| value) != Some(saved) {
            return Ok(false);
        }
        if self.slot_name_denotes_the_same_value(slot, denotes, reader)
            || !self.snapshot_load_is_renderable(slot, producer, denotes)
        {
            return Ok(false);
        }
        let Some(reader_instr) = self.instructions.get(&reader).copied() else {
            return Ok(false);
        };

        // Validate the terminal consumer and collect its root stack operands.
        let Some(root_operands) = self.snapshot_terminal_operands(reader, reader_instr)? else {
            return Ok(false);
        };

        // Verify that no unmodeled / refused instruction sits strictly between `producer` and
        // `reader` in this block; an intervening fallback would turn this save into a dead or
        // orphaned declaration.
        let Some(ssa_block) = self.ssa.block(&block) else {
            return Ok(false);
        };
        for instruction in ssa_block.instructions() {
            let at = instruction.bci();
            if at <= producer || at >= reader {
                continue;
            }
            bill(self.budget, CountedBudgetDimension::AnalysisSteps, at)?;
            if !self.snapshot_intervening_instruction_supported(instruction) {
                return Ok(false);
            }
        }

        let mut pending: Vec<Pending> = Vec::new();
        for operand in root_operands {
            bill(self.budget, CountedBudgetDimension::IrItems, reader)?;
            pending.push(Pending {
                value: operand,
                eval_at: reader,
                depth: 0,
                before: reader,
            });
        }
        let mut seen: BTreeMap<(ValueId, u32), usize> = BTreeMap::new();
        let mut checked_slots: BTreeSet<u16> = BTreeSet::new();
        let mut pending_slots: Vec<u16> = vec![slot];
        let mut trial_bindings: BTreeMap<u32, ValueId> = BTreeMap::new();
        let mut found_saved = false;

        loop {
            while let Some(work) = pending.pop() {
                if work.depth > MAX_VALUE_DEPTH {
                    return Ok(false);
                }
                bill(
                    self.budget,
                    CountedBudgetDimension::AnalysisSteps,
                    work.eval_at,
                )?;
                if seen
                    .get(&(work.value, work.eval_at))
                    .is_some_and(|depth| *depth >= work.depth)
                {
                    continue;
                }
                bill(self.budget, CountedBudgetDimension::IrItems, work.eval_at)?;
                seen.insert((work.value, work.eval_at), work.depth);

                if self.binding_refused.contains(&work.value)
                    || self.short_circuit_operands.contains(&work.value)
                {
                    return Ok(false);
                }
                if self.bindings.contains_key(&work.value)
                    || self.conditional_values.contains_key(&work.value)
                    || self.postfix.snapshot_at(work.value).is_some()
                {
                    continue;
                }
                if let Some(alloc) = self.array_initializers.allocation_value(work.value) {
                    bill(self.budget, CountedBudgetDimension::IrItems, work.eval_at)?;
                    pending.push(Pending {
                        value: alloc,
                        eval_at: work.eval_at,
                        depth: work.depth + 1,
                        before: work.before,
                    });
                    continue;
                }

                let facts = self.ssa.value(work.value);
                let Definition::Instruction {
                    block: defined_in,
                    bci,
                } = facts.def()
                else {
                    return Ok(false);
                };
                let bci = *bci;
                if defined_in != &block
                    || bci >= work.before
                    || self.compound_refused_producers.contains(&bci)
                {
                    return Ok(false);
                }
                let Some(instruction) = self.instructions.get(&bci).copied() else {
                    return Ok(false);
                };

                // Follow unclaimed stack copies (`dup`, category-2 `dup2` Form 2) when every copy
                // input is either already inline-safe or guaranteed to be saved by `copy_inputs`.
                if !instruction.copies().is_empty() {
                    if !self.unclaimed_stack_copy(instruction) {
                        return Ok(false);
                    }
                    let mut matched = false;
                    for (output, input) in instruction.copies() {
                        bill(self.budget, CountedBudgetDimension::AnalysisSteps, bci)?;
                        let copy_input = *input;
                        if *output == work.value {
                            matched = true;
                        }
                        if !self.snapshot_copy_input_admitted(copy_input, bci, &block)? {
                            return Ok(false);
                        }
                        if let Definition::Instruction {
                            bci: input_bci,
                            block: input_block,
                        } = self.ssa.value(copy_input).def()
                            && input_block == &block
                            && *input_bci < bci
                        {
                            let input_bci = *input_bci;
                            if !self.saved_copy_input(copy_input, 0) {
                                trial_bindings.insert(input_bci, copy_input);
                            }
                            if matches!(
                                self.operations.get(input_bci),
                                Some(Operation::Load { .. })
                            ) && self.copy_inputs.contains_key(&copy_input)
                            {
                                // Copy-input loads are owned by the `copy_inputs` branch (saved or
                                // `StableLocal`); their load renderability was verified in
                                // `snapshot_copy_input_admitted`.
                                if let Some(Operation::Load { slot: load_slot }) =
                                    self.operations.get(input_bci)
                                {
                                    pending_slots.push(*load_slot);
                                }
                            } else {
                                let eval_at = if self.saved_copy_input(copy_input, 0) {
                                    work.eval_at
                                } else {
                                    input_bci
                                };
                                let next_depth = if eval_at == input_bci {
                                    0
                                } else {
                                    work.depth + 1
                                };
                                bill(self.budget, CountedBudgetDimension::IrItems, bci)?;
                                pending.push(Pending {
                                    value: copy_input,
                                    eval_at,
                                    depth: next_depth,
                                    before: bci,
                                });
                            }
                        } else {
                            return Ok(false);
                        }
                    }
                    if !matched {
                        return Ok(false);
                    }
                    continue;
                }

                // Proved object construction sites (`new T(...)`) consume constructor arguments.
                if let Some(site) = self.sites.site_of(bci) {
                    if bci != site.constructor || self.invoke_descriptor(bci).is_none() {
                        return Ok(false);
                    }
                    let operands = stack_operands(instruction);
                    if operands.is_empty() {
                        return Ok(false);
                    }
                    for (_, operand) in operands.into_iter().skip(1) {
                        bill(self.budget, CountedBudgetDimension::IrItems, bci)?;
                        pending.push(Pending {
                            value: operand,
                            eval_at: work.eval_at,
                            depth: work.depth + 1,
                            before: bci,
                        });
                    }
                    continue;
                }

                if one_stack_output(instruction).map(|(_, value)| value) != Some(work.value) {
                    return Ok(false);
                }

                if let Some(Operation::Load { slot: load_slot }) = self.operations.get(bci) {
                    let load_slot = *load_slot;
                    let Some(load_denotes) = local_read(instruction, load_slot) else {
                        return Ok(false);
                    };
                    if let Some(variable) = self.reuse.variable_at(load_slot, bci)
                        && self
                            .declarations
                            .this_aliases
                            .get(&variable)
                            .is_some_and(|alias| alias.reads.contains(&bci))
                    {
                        continue;
                    }
                    if load_slot == 0 && self.has_receiver {
                        if !self.slot_name_denotes_the_same_value(0, load_denotes, work.eval_at) {
                            return Ok(false);
                        }
                        continue;
                    }
                    if !self.snapshot_load_is_renderable(load_slot, bci, load_denotes) {
                        return Ok(false);
                    }
                    pending_slots.push(load_slot);

                    if !self.slot_name_denotes_the_same_value(load_slot, load_denotes, work.eval_at)
                    {
                        if self.copy_inputs.contains_key(&work.value)
                            || self.compounds.owns_read(bci)
                            || self.compounds.keeps_inline(bci)
                            || self.postfix.owns(bci)
                            || self.chains.owns(bci)
                            || self.binding_consumers(
                                work.value,
                                self.crosses_a_proved_cut(work.value),
                            ) != 1
                            || self.terminal_consumer(work.value, 0, None)? != Some(work.eval_at)
                            || !self.shares_a_declaration_region(bci, work.eval_at, false)
                        {
                            return Ok(false);
                        }
                        trial_bindings.insert(bci, work.value);
                        if work.value == saved && bci == producer && work.eval_at == reader {
                            found_saved = true;
                        }
                    }
                    continue;
                }

                let Some(operands) = self.snapshot_expr_operands(bci, instruction)? else {
                    return Ok(false);
                };
                for operand in operands {
                    bill(self.budget, CountedBudgetDimension::IrItems, bci)?;
                    pending.push(Pending {
                        value: operand,
                        eval_at: work.eval_at,
                        depth: work.depth + 1,
                        before: bci,
                    });
                }
            }

            let Some(check_slot) = pending_slots.pop() else {
                break;
            };
            if !checked_slots.insert(check_slot) {
                continue;
            }
            let Some(ssa_block) = self.ssa.block(&block) else {
                return Ok(false);
            };
            let instructions: Vec<&SsaInstruction> = ssa_block.instructions().iter().collect();
            for instruction in instructions {
                let at = instruction.bci();
                if at >= reader {
                    break;
                }
                bill(self.budget, CountedBudgetDimension::AnalysisSteps, at)?;
                if !instruction
                    .writes()
                    .iter()
                    .any(|(target, _)| *target == Slot::Local(check_slot))
                {
                    continue;
                }
                if self.postfix.owns(at) || self.eliminated_store_at(check_slot, at) {
                    continue;
                }
                if self.compounds.owns_read(at)
                    || self.compounds.keeps_inline(at)
                    || self.local_assignments.contains_key(&at)
                    || self.compound_refused_producers.contains(&at)
                {
                    return Ok(false);
                }
                let Some(target_ty) = self.snapshot_write_target_type(check_slot, at) else {
                    return Ok(false);
                };
                match self.operations.get(at) {
                    Some(Operation::Increment { slot: target, .. }) if *target == check_slot => {
                        if target_ty != Type::Int {
                            return Ok(false);
                        }
                    }
                    Some(Operation::Store { slot: target }) if *target == check_slot => {
                        let operands = stack_operands(instruction);
                        let [(_, rhs)] = operands.as_slice() else {
                            return Ok(false);
                        };
                        if !self.snapshot_store_rhs_fits(*rhs, &target_ty) {
                            return Ok(false);
                        }
                        bill(self.budget, CountedBudgetDimension::IrItems, at)?;
                        pending.push(Pending {
                            value: *rhs,
                            eval_at: at,
                            depth: 0,
                            before: at,
                        });
                    }
                    _ => return Ok(false),
                }
            }
        }

        if !found_saved {
            return Ok(false);
        }
        self.verify_indirect_snapshot_trial(
            &block,
            producer,
            reader,
            &trial_bindings,
            &checked_slots,
        )
    }

    /// Dry-run the admitted snapshot bindings, intervening statements, and terminal consumer
    /// through `lower.rs`'s real renderers under a full checkpoint/restore transaction.
    ///
    /// This closes every typing, spellability, overload, narrowing, and opcode-compatibility rule
    /// against the single source of truth in `lower.rs` so no refused sibling or consumer can
    /// leave a dead `savedN` declaration behind, while rolling back all presentation state on both
    /// refusal and budget/cancellation stops.
    fn verify_indirect_snapshot_trial(
        &mut self,
        block: &CanonicalBlockId,
        producer: u32,
        reader: u32,
        trial_bindings: &BTreeMap<u32, ValueId>,
        checked_slots: &BTreeSet<u16>,
    ) -> Result<bool, StopReason> {
        let checkpoint = self.checkpoint();
        let saved_copy_inputs = self.copy_inputs.clone();
        let stmts_start = checkpoint.finally.stmts.len();
        let undeclared_start = self.undeclared.len();
        let trial: Result<bool, StopReason> = (|| {
            if let Some(ssa_block) = self.ssa.block(block) {
                let copy_entries: Vec<ValueId> = ssa_block
                    .instructions()
                    .iter()
                    .filter(|instr| instr.bci() < reader && self.unclaimed_stack_copy(instr))
                    .flat_map(|instr| instr.copies().iter().map(|(_, input)| *input))
                    .collect();
                for input in copy_entries {
                    self.copy_inputs
                        .entry(input)
                        .or_insert(CopyInput::Requested);
                }
            }
            let block_entry_slots: BTreeSet<u16> = self
                .ssa
                .block(block)
                .map(|ssa_block| {
                    ssa_block
                        .entry()
                        .iter()
                        .filter_map(|(slot, value)| match slot {
                            Slot::Local(s)
                                if !matches!(
                                    self.ssa.value(*value).ty(),
                                    Value::Top
                                        | Value::Second
                                        | Value::Uninitialized { .. }
                                        | Value::UninitializedThis
                                        | Value::ReturnAddress
                                ) =>
                            {
                                Some(*s)
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            for (&variable, placement) in &self.declarations.placements {
                match placement {
                    DeclarationPlacement::Elevated { .. } => {
                        self.declared.insert(variable);
                    }
                    DeclarationPlacement::Local { .. }
                        if block_entry_slots.contains(&variable.slot())
                            && self.reuse.variable_at(variable.slot(), block.bci())
                                == Some(variable) =>
                    {
                        self.declared.insert(variable);
                    }
                    _ => {}
                }
            }
            for (index, (&anchor, &val)) in trial_bindings.iter().enumerate() {
                if self.bindings.contains_key(&val) {
                    continue;
                }
                let expr = match self.render_value(val, anchor, 0) {
                    Ok(expr) => expr,
                    Err(ValueRenderFailure::Stop(stop)) => return Err(stop),
                    Err(ValueRenderFailure::Refusal(_)) => return Ok(false),
                };
                let Some(ty) = expr.presented else {
                    return Ok(false);
                };
                self.bindings.insert(
                    val,
                    Binding {
                        name: format!("__snapshot_trial_{index}"),
                        ty,
                        anchor,
                    },
                );
            }
            let Some(ssa_block) = self.ssa.block(block) else {
                return Ok(false);
            };
            let instructions: Vec<&SsaInstruction> = ssa_block.instructions().iter().collect();
            for instr in &instructions {
                let at = instr.bci();
                if at >= reader {
                    break;
                }
                let is_checked_write_before_producer = at < producer
                    && instr.writes().iter().any(
                        |(slot, _)| matches!(slot, Slot::Local(s) if checked_slots.contains(s)),
                    );
                if at > producer || is_checked_write_before_producer {
                    self.instruction(instr)?;
                    if contains_fallback(&self.stmts[stmts_start..])
                        || self.undeclared.len() != undeclared_start
                    {
                        return Ok(false);
                    }
                }
            }
            let Some(reader_instr) = self.instructions.get(&reader).copied() else {
                return Ok(false);
            };
            match self.operations.get(reader) {
                Some(Operation::Comparison { .. }) => match self.test_expr(reader, false) {
                    Ok(expr) if expr.presented == Some(Type::Boolean) => {}
                    Ok(_) | Err(ValueRenderFailure::Refusal(_)) => return Ok(false),
                    Err(ValueRenderFailure::Stop(stop)) => return Err(stop),
                },
                Some(Operation::NumericComparison { .. }) => {
                    let Ok((branch_bci, _)) = self.numeric_comparison_reader(reader_instr) else {
                        return Ok(false);
                    };
                    match self.test_expr(branch_bci, false) {
                        Ok(expr) if expr.presented == Some(Type::Boolean) => {}
                        Ok(_) | Err(ValueRenderFailure::Refusal(_)) => return Ok(false),
                        Err(ValueRenderFailure::Stop(stop)) => return Err(stop),
                    }
                }
                Some(Operation::Switch { .. }) => {
                    let operands = stack_operands(reader_instr);
                    let [(_, selector)] = operands.as_slice() else {
                        return Ok(false);
                    };
                    match self.render_value(*selector, reader, 0) {
                        Ok(expr)
                            if matches!(
                                expr.presented,
                                Some(Type::Int | Type::Byte | Type::Short | Type::Char)
                            ) => {}
                        Ok(_) | Err(ValueRenderFailure::Refusal(_)) => return Ok(false),
                        Err(ValueRenderFailure::Stop(stop)) => return Err(stop),
                    }
                }
                _ if self.expression_value_instruction(reader)
                    && one_stack_output(reader_instr).is_some_and(|(_, out)| {
                        self.copy_inputs.contains_key(&out)
                            || self.forward_conditional_carries.contains_key(&out)
                    }) =>
                {
                    let Some((_, out)) = one_stack_output(reader_instr) else {
                        return Ok(false);
                    };
                    match self.render_value(out, reader, 0) {
                        Ok(expr) if expr.presented.is_some() => {}
                        Ok(_) | Err(ValueRenderFailure::Refusal(_)) => return Ok(false),
                        Err(ValueRenderFailure::Stop(stop)) => return Err(stop),
                    }
                }
                _ => {
                    let stmts_before_reader = self.stmts.len();
                    self.instruction(reader_instr)?;
                    if self.stmts.len() == stmts_before_reader {
                        return Ok(false);
                    }
                }
            }
            Ok(!contains_fallback(&self.stmts[stmts_start..])
                && self.undeclared.len() == undeclared_start)
        })();
        self.copy_inputs = saved_copy_inputs;
        self.restore(checkpoint);
        trial
    }

    fn snapshot_type_matches_value(ty: &Type, ssa_ty: &Value) -> bool {
        matches!(
            (ty, ssa_ty),
            (
                Type::Boolean | Type::Byte | Type::Char | Type::Short | Type::Int,
                Value::Int
            ) | (Type::Long, Value::Long)
                | (Type::Float, Value::Float)
                | (Type::Double, Value::Double)
                | (Type::Reference(_), Value::Ref(_) | Value::Null)
        )
    }

    fn snapshot_local_type(
        &self,
        slot: u16,
        variable: LocalVariable,
        denotes: ValueId,
    ) -> Option<Type> {
        let ty = self
            .caught_clause_parameter_type(slot, denotes)
            .or_else(|| self.decided_type(variable))?;
        Self::snapshot_type_matches_value(&ty, self.ssa.value(denotes).ty()).then_some(ty)
    }

    fn snapshot_load_is_renderable(&self, slot: u16, bci: u32, denotes: ValueId) -> bool {
        if slot == 0 && self.has_receiver {
            return false;
        }
        let Some(variable) = self.reuse.variable_at(slot, bci) else {
            return false;
        };
        let Some(name) = self.names.text(variable) else {
            return false;
        };
        if self.undeclared.contains(name)
            || matches!(
                self.reuse.evidence().get(usize::from(slot)),
                Some(crate::names::SlotEvidence::Split(_))
            )
            || matches!(self.decision(variable), Some(Decided::Unknown(_)))
            || matches!(
                self.declarations.placements.get(&variable),
                Some(DeclarationPlacement::Incomplete { .. })
            )
            || !self.slot_name_denotes_the_same_value(slot, denotes, bci)
        {
            return false;
        }
        self.snapshot_local_type(slot, variable, denotes).is_some()
    }

    fn snapshot_write_target_type(&self, slot: u16, bci: u32) -> Option<Type> {
        if slot == 0 && self.has_receiver {
            return None;
        }
        let variable = self.reuse.variable_at(slot, bci)?;
        let name = self.names.text(variable)?;
        if self.undeclared.contains(name)
            || matches!(
                self.reuse.evidence().get(usize::from(slot)),
                Some(crate::names::SlotEvidence::Split(_))
            )
            || matches!(self.decision(variable), Some(Decided::Unknown(_)))
            || matches!(
                self.declarations.placements.get(&variable),
                Some(DeclarationPlacement::Incomplete { .. })
            )
        {
            return None;
        }
        self.decided_type(variable)
    }

    fn snapshot_terminal_operands(
        &mut self,
        reader: u32,
        instruction: &SsaInstruction,
    ) -> Result<Option<Vec<ValueId>>, StopReason> {
        let operands: Vec<ValueId> = stack_operands(instruction)
            .into_iter()
            .map(|(_, value)| value)
            .collect();
        match self.operations.get(reader) {
            Some(Operation::Store { slot }) => {
                let [rhs] = operands.as_slice() else {
                    return Ok(None);
                };
                let Some(target_ty) = self.snapshot_write_target_type(*slot, reader) else {
                    return Ok(None);
                };
                if !self.snapshot_store_rhs_fits(*rhs, &target_ty) {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::Return) => {
                let [returned] = operands.as_slice() else {
                    return Ok(None);
                };
                let Some(return_ty) = self.return_type.as_ref() else {
                    return Ok(None);
                };
                let ok =
                    Self::snapshot_type_matches_value(return_ty, self.ssa.value(*returned).ty());
                if !ok || !self.snapshot_store_rhs_fits(*returned, return_ty) {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::Invoke(target)) => {
                if self.invoke_descriptor(reader).is_none()
                    || (target.name() == "<init>"
                        && self.prologues.at(reader).is_none()
                        && self.sites.site_of(reader).is_none())
                {
                    return Ok(None);
                }
                if let Some((_, output)) = one_stack_output(instruction)
                    && !self.pops().discards_result(reader)
                    && !self.forward_conditional_carries.contains_key(&output)
                    && !(self.copy_inputs.contains_key(&output)
                        && self.copy_readers(output, reader)?.is_some())
                {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::Field { .. }) => {
                let Some((_, shape)) = self.fields.claim(reader) else {
                    return Ok(None);
                };
                if shape.writes() {
                    return Ok(Some(operands));
                }
                if let Some((_, output)) = one_stack_output(instruction)
                    && self.copy_inputs.contains_key(&output)
                    && self.copy_readers(output, reader)?.is_some()
                {
                    return Ok(Some(operands));
                }
                Ok(None)
            }
            Some(Operation::ArrayStore { .. }) => Ok((operands.len() == 3).then_some(operands)),
            Some(Operation::Comparison { .. }) => {
                Ok((operands.len() == 1 || operands.len() == 2).then_some(operands))
            }
            Some(Operation::NumericComparison { .. }) => Ok((operands.len() == 2
                && self.numeric_comparison_reader(instruction).is_ok())
            .then_some(operands)),
            Some(Operation::Switch { .. } | Operation::Throw) => {
                Ok((operands.len() == 1).then_some(operands))
            }
            _ => {
                if self.expression_value_instruction(reader)
                    && let Some((_, output)) = one_stack_output(instruction)
                    && self.copy_inputs.contains_key(&output)
                    && self.copy_readers(output, reader)?.is_some()
                {
                    return Ok(Some(operands));
                }
                Ok(None)
            }
        }
    }

    fn snapshot_intervening_instruction_supported(&self, instruction: &SsaInstruction) -> bool {
        let at = instruction.bci();
        if self.unclaimed_stack_copy(instruction)
            || self.postfix.owns(at)
            || self.compounds.owns_read(at)
            || self.compounds.keeps_inline(at)
            || self.compounds.owns_copy(at)
            || self.chains.owns(at)
            || self.field_copies.owns(at)
            || self.sites.owns(at)
            || self.array_initializers.owns(at)
            || self.local_assignments.contains_key(&at)
            || self.enums.owns(at)
            || self.pops().accounts_for(at)
            || self
                .static_prefix_return
                .as_ref()
                .is_some_and(|prefix| prefix.owns(at))
        {
            return true;
        }
        match self.operations.get(at) {
            Some(
                Operation::Push(_)
                | Operation::Load { .. }
                | Operation::Store { .. }
                | Operation::Increment { .. }
                | Operation::Arithmetic { .. }
                | Operation::Shift { .. }
                | Operation::Bitwise { .. }
                | Operation::Negate
                | Operation::PrimitiveConversion { .. }
                | Operation::NumericComparison { .. }
                | Operation::Invoke(_)
                | Operation::ArrayLoad
                | Operation::ArrayElementLoad { .. }
                | Operation::ArrayStore { .. }
                | Operation::ArrayLength
                | Operation::NewArray { .. }
                | Operation::InstanceOf { .. }
                | Operation::CheckCast { .. },
            ) => true,
            Some(Operation::Field { .. }) => self.fields.owns(at),
            _ => false,
        }
    }

    fn snapshot_copy_input_admitted(
        &mut self,
        input: ValueId,
        copy_bci: u32,
        block: &CanonicalBlockId,
    ) -> Result<bool, StopReason> {
        let Definition::Instruction {
            bci: input_bci,
            block: input_block,
        } = self.ssa.value(input).def()
        else {
            return Ok(false);
        };
        let input_bci = *input_bci;
        if input_block != block || input_bci >= copy_bci {
            return Ok(false);
        }
        if self.saved_copy_input(input, 0) {
            return Ok(true);
        }
        if !self.copy_inputs.contains_key(&input) {
            return Ok(false);
        }
        let Some((producer, anchor, _)) = self.binding_producer(input, self.ssa.value(input))
        else {
            return Ok(false);
        };
        if producer != input_bci || self.copy_readers(input, anchor)?.is_none() {
            return Ok(false);
        }
        if let Some(Operation::Load { slot }) = self.operations.get(input_bci) {
            let Some(instr) = self.instructions.get(&input_bci).copied() else {
                return Ok(false);
            };
            let Some(read) = local_read(instr, *slot) else {
                return Ok(false);
            };
            return Ok(self.snapshot_load_is_renderable(*slot, input_bci, read));
        }
        Ok(true)
    }

    fn snapshot_expr_operands(
        &self,
        bci: u32,
        instruction: &SsaInstruction,
    ) -> Result<Option<Vec<ValueId>>, StopReason> {
        let operands: Vec<ValueId> = stack_operands(instruction)
            .into_iter()
            .map(|(_, value)| value)
            .collect();
        match self.operations.get(bci) {
            Some(Operation::Push(constant)) => {
                let valid = match constant {
                    ConstantValue::Class { ty, .. } => {
                        !class_literal_path_is_shadowed(ty, self.declaring_class)
                    }
                    ConstantValue::Float(bits) => {
                        ConstantValue::float_presentation(*bits)
                            != SpecialValuePresentation::UnpresentableNan
                    }
                    ConstantValue::Double(bits) => {
                        ConstantValue::double_presentation(*bits)
                            != SpecialValuePresentation::UnpresentableNan
                    }
                    _ => true,
                };
                Ok((valid && operands.is_empty()).then_some(operands))
            }
            Some(Operation::Arithmetic { .. } | Operation::Shift { .. }) => {
                if operands.len() != 2
                    || operands
                        .iter()
                        .any(|operand| self.snapshot_value_is_boolean(*operand, 0))
                {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::Bitwise { .. }) => {
                if operands.len() != 2 {
                    return Ok(None);
                }
                let left_bool = self.snapshot_value_is_boolean(operands[0], 0);
                let right_bool = self.snapshot_value_is_boolean(operands[1], 0);
                let is_bool_lit = |value: ValueId| {
                    let unwrapped = self.snapshot_unwrap_copy(value, 0);
                    matches!(
                        self.ssa.value(unwrapped).def(),
                        Definition::Instruction { bci, .. }
                            if matches!(
                                self.operations.get(*bci),
                                Some(Operation::Push(ConstantValue::Int(0 | 1)))
                            )
                    )
                };
                if (left_bool && !right_bool && !is_bool_lit(operands[1]))
                    || (right_bool && !left_bool && !is_bool_lit(operands[0]))
                {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::Negate | Operation::PrimitiveConversion { .. }) => {
                if operands.len() != 1 || self.snapshot_value_is_boolean(operands[0], 0) {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::Invoke(target)) => {
                if target.name() == "<init>"
                    || self.invoke_descriptor(bci).is_none()
                    || self.chains.owns(bci)
                {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::Field { .. }) => {
                if self.field_copies.owns(bci)
                    || !self
                        .fields
                        .claim(bci)
                        .is_some_and(|(_, shape)| !shape.writes())
                {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(
                Operation::ArrayLoad | Operation::ArrayElementLoad { .. } | Operation::ArrayLength,
            ) => {
                if self.enums.owns(bci) || self.array_initializers.owns(bci) {
                    return Ok(None);
                }
                Ok(Some(operands))
            }
            Some(Operation::NewArray { .. }) => Ok(Some(operands)),
            Some(Operation::InstanceOf { ty } | Operation::CheckCast { ty }) => {
                let valid = operands.len() == 1
                    && (self.bridge_owns(bci) || spell_class_operand(ty).is_some());
                Ok(valid.then_some(operands))
            }
            _ => Ok(None),
        }
    }

    fn snapshot_unwrap_copy(&self, mut value: ValueId, mut depth: usize) -> ValueId {
        while depth <= MAX_VALUE_DEPTH {
            let Definition::Instruction { bci, .. } = self.ssa.value(value).def() else {
                break;
            };
            let Some(instruction) = self.instructions.get(bci).copied() else {
                break;
            };
            if !self.unclaimed_stack_copy(instruction) {
                break;
            }
            let Some((_, input)) = instruction
                .copies()
                .iter()
                .find(|(output, _)| *output == value)
            else {
                break;
            };
            value = *input;
            depth += 1;
        }
        value
    }

    fn snapshot_value_is_boolean(&self, value: ValueId, depth: usize) -> bool {
        if depth > MAX_VALUE_DEPTH {
            return false;
        }
        let value = self.snapshot_unwrap_copy(value, 0);
        if let Some(expr) = self.conditional_values.get(&value) {
            return expr.presented == Some(Type::Boolean);
        }
        let Definition::Instruction { bci, .. } = self.ssa.value(value).def() else {
            return false;
        };
        let bci = *bci;
        match self.operations.get(bci) {
            Some(Operation::Load { slot }) => {
                self.instructions
                    .get(&bci)
                    .copied()
                    .and_then(|instruction| local_read(instruction, *slot))
                    .and_then(|read| {
                        let var = self.reuse.variable_at(*slot, bci)?;
                        self.snapshot_local_type(*slot, var, read)
                    })
                    == Some(Type::Boolean)
            }
            Some(Operation::InstanceOf { .. }) => true,
            Some(Operation::Invoke(_)) => self
                .invoke_descriptor(bci)
                .is_some_and(|desc| desc.ends_with(b")Z")),
            Some(Operation::Field { .. }) => self
                .fields
                .claim(bci)
                .is_some_and(|(access, _)| access.descriptor.0.as_slice() == b"Z"),
            Some(op @ (Operation::ArrayLoad | Operation::ArrayElementLoad { .. })) => {
                self.snapshot_array_load_element_type(bci, op) == Some(Type::Boolean)
            }
            Some(Operation::Bitwise { .. }) => {
                self.instructions
                    .get(&bci)
                    .copied()
                    .is_some_and(|instruction| {
                        let ops = stack_operands(instruction);
                        ops.len() == 2
                            && self.snapshot_value_is_boolean(ops[0].1, depth + 1)
                            && self.snapshot_value_is_boolean(ops[1].1, depth + 1)
                    })
            }
            _ => false,
        }
    }

    fn snapshot_array_load_element_type(&self, bci: u32, operation: &Operation) -> Option<Type> {
        let instruction = self.instructions.get(&bci).copied()?;
        let operands = stack_operands(instruction);
        let [(_, array), _] = operands.as_slice() else {
            return None;
        };
        let stated = stated_element(operation);
        array_element(self.ssa, self.operations, *array, stated.as_ref())
    }

    fn snapshot_store_rhs_fits(&self, rhs: ValueId, target_ty: &Type) -> bool {
        if !matches!(
            target_ty,
            Type::Boolean | Type::Byte | Type::Short | Type::Char
        ) {
            return true;
        }
        let value = self.snapshot_unwrap_copy(rhs, 0);
        if let Some(expr) = self.conditional_values.get(&value) {
            return expr.presented.as_ref() == Some(target_ty);
        }
        let Definition::Instruction { bci, .. } = self.ssa.value(value).def() else {
            return false;
        };
        let bci = *bci;
        match target_ty {
            Type::Boolean => {
                self.snapshot_value_is_boolean(value, 0)
                    || matches!(
                        self.operations.get(bci),
                        Some(Operation::Push(ConstantValue::Int(0 | 1)))
                    )
            }
            Type::Byte | Type::Short | Type::Char => match self.operations.get(bci) {
                Some(Operation::PrimitiveConversion { target, .. }) => {
                    target == target_ty || (*target == Type::Byte && *target_ty == Type::Short)
                }
                Some(Operation::Push(ConstantValue::Int(constant))) => match target_ty {
                    Type::Byte => i8::try_from(*constant).is_ok(),
                    Type::Short => i16::try_from(*constant).is_ok(),
                    Type::Char => u16::try_from(*constant).is_ok(),
                    _ => false,
                },
                Some(Operation::Load { slot }) => self
                    .instructions
                    .get(&bci)
                    .copied()
                    .and_then(|instruction| local_read(instruction, *slot))
                    .and_then(|read| {
                        let var = self.reuse.variable_at(*slot, bci)?;
                        self.snapshot_local_type(*slot, var, read)
                    })
                    .is_some_and(|src| {
                        src == *target_ty || (src == Type::Byte && *target_ty == Type::Short)
                    }),
                Some(Operation::Invoke(_)) => {
                    self.invoke_descriptor(bci)
                        .is_some_and(|desc| match target_ty {
                            Type::Byte => desc.ends_with(b")B"),
                            Type::Short => desc.ends_with(b")S") || desc.ends_with(b")B"),
                            Type::Char => desc.ends_with(b")C"),
                            _ => false,
                        })
                }
                Some(Operation::Field { .. }) => {
                    self.fields
                        .claim(bci)
                        .is_some_and(|(access, _)| match target_ty {
                            Type::Byte => access.descriptor.0.as_slice() == b"B",
                            Type::Short => matches!(access.descriptor.0.as_slice(), b"S" | b"B"),
                            Type::Char => access.descriptor.0.as_slice() == b"C",
                            _ => false,
                        })
                }
                Some(op @ (Operation::ArrayLoad | Operation::ArrayElementLoad { .. })) => self
                    .snapshot_array_load_element_type(bci, op)
                    .is_some_and(|src| {
                        src == *target_ty || (src == Type::Byte && *target_ty == Type::Short)
                    }),
                _ => false,
            },
            _ => true,
        }
    }
}
