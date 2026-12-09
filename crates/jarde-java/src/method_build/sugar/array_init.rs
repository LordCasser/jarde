//! Bounded same-block array initializer recovery.

use super::super::*;

/// One same-block array chain whose allocation, stores and final consumer were proved together.
/// `owned` contains the allocation's replaced length, copy/index/store scaffolding, and any
/// proved local postfix update whose statement moves into one element;
/// element producers remain in their expression trees and are rendered once in order.
#[derive(Clone, Debug)]
pub(crate) struct ArrayInitializer {
    pub(crate) allocation_value: ValueId,
    pub(crate) final_value: ValueId,
    /// Each element stays paired with the array-store instruction that proved its assignment.
    /// The separate, ordered pair is the only authority for a conversion's store provenance.
    pub(crate) elements: Vec<(ValueId, u32)>,
    /// Construction sites paired with their element value, when this element was accepted by the
    /// candidate-scoped construction verifier. This is structural provenance, not another owner.
    pub(crate) element_sites: Vec<Option<u32>>,
    pub(crate) local_postfix: BTreeMap<u32, LocalPostfixElement>,
    pub(crate) element_sources: Vec<u32>,
    pub(crate) owned: Vec<u32>,
    pub(crate) sources: Vec<u32>,
    pub(crate) consumer: u32,
    pub(crate) children: Vec<u32>,
    pub(crate) depth: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalPostfixElement {
    pub(crate) slot: u16,
    pub(crate) old_local: ValueId,
    pub(crate) load: u32,
    pub(crate) update: u32,
}

#[derive(Default)]
pub(crate) struct ArrayInitializers {
    pub(crate) allocations: BTreeMap<u32, ArrayInitializer>,
    pub(crate) aliases: BTreeMap<ValueId, ValueId>,
    pub(crate) owned: BTreeSet<u32>,
    pub(crate) element_sources: BTreeSet<u32>,
    /// Construction sites committed with a complete array candidate and moved exactly once into
    /// the ordinary Sites census.
    pub(crate) pending_sites: BTreeMap<u32, crate::init::Site>,
}

/// A borrowed read view of array candidates available to a constructor argument proof. The
/// current block's complete-but-not-yet-committed candidates overlay the previously committed
/// plan; neither map is cloned or published through this view.
pub(crate) type PendingArrayCandidates<'a> = (
    &'a BTreeMap<u32, ArrayInitializer>,
    &'a BTreeMap<ValueId, u32>,
);

pub(crate) struct ChildArrayFacts<'a> {
    pub(crate) committed: &'a ArrayInitializers,
    pub(crate) candidates: Option<PendingArrayCandidates<'a>>,
}

impl ArrayInitializers {
    pub(crate) fn owns(&self, at: u32) -> bool {
        self.owned.contains(&at)
    }

    pub(crate) fn at_allocation(&self, at: u32) -> Option<&ArrayInitializer> {
        self.allocations.get(&at)
    }

    pub(crate) fn allocation_value(&self, value: ValueId) -> Option<ValueId> {
        self.aliases.get(&value).copied()
    }

    pub(crate) fn controls_binding(&self, at: u32) -> bool {
        self.owns(at) || self.element_sources.contains(&at)
    }

    pub(crate) fn child_facts(&self) -> ChildArrayFacts<'_> {
        ChildArrayFacts {
            committed: self,
            candidates: None,
        }
    }

    pub(crate) fn child_facts_with_candidates<'a>(
        &'a self,
        candidates: &'a BTreeMap<u32, ArrayInitializer>,
        candidate_values: &'a BTreeMap<ValueId, u32>,
    ) -> ChildArrayFacts<'a> {
        ChildArrayFacts {
            committed: self,
            candidates: Some((candidates, candidate_values)),
        }
    }

    /// The complete physical interval of a proved inline array initializer whose sole consumer is
    /// an invocation in this construction's argument run, including the constructor call itself
    /// when the initializer's final value is the exact physical argument. The element production,
    /// closed interval and single-use judgements are the ones this plan already proved; this
    /// accessor only states the chain's BCIs and final value, while the caller checks the actual
    /// operand identity. Every source other than the consumer must sit between the construction's
    /// copy and call, so the initializer is written where the bytecode evaluated it.
    #[cfg(test)]
    pub(crate) fn inline_argument_chain_bcis(
        &self,
        allocation: u32,
        dup: u32,
        constructor: u32,
        serves_argument: impl Fn(u32, ValueId) -> bool,
    ) -> Option<BTreeSet<u32>> {
        self.child_facts()
            .inline_argument_chain_bcis(allocation, dup, constructor, serves_argument)
    }

    pub(crate) fn take_pending_sites(&mut self) -> BTreeMap<u32, crate::init::Site> {
        std::mem::take(&mut self.pending_sites)
    }

    #[cfg(test)]
    pub(crate) fn has_candidate_at(&self, allocation: u32) -> bool {
        self.allocations.contains_key(&allocation)
    }

    pub(crate) fn commit_site(&mut self, site: crate::init::Site) {
        self.pending_sites.insert(site.head, site);
    }

    pub(crate) fn owns_or_site_owns(
        &self,
        bci: u32,
        budget: &mut Budget,
    ) -> Result<bool, StopReason> {
        if self.owned.contains(&bci) {
            return Ok(true);
        }
        for site in self.pending_sites.values() {
            poll(budget, Some(site.head))?;
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(site.head))?;
            for owned in &site.owned {
                poll(budget, Some(*owned))?;
                charge(budget, CountedBudgetDimension::IrItems, 1, Some(*owned))?;
                if *owned == bci {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    #[cfg(test)]
    pub(crate) fn prove(
        ssa: &SsaTable,
        operations: &Operations,
        fields: &field::Plan,
        budget: &mut Budget,
    ) -> Result<Self, StopReason> {
        Self::prove_with_composition(ssa, operations, fields, None, budget)
    }

    pub(crate) fn prove_with_composition(
        ssa: &SsaTable,
        operations: &Operations,
        fields: &field::Plan,
        composition: Option<&crate::init::ArrayCompositionContext<'_>>,
        budget: &mut Budget,
    ) -> Result<Self, StopReason> {
        let mut proved = Self::default();
        // Most bodies never enter this proof: read the already-published instruction facts for an
        // array allocation first, without spending the presentation budget. In particular, a
        // body with no array allocation must keep its pre-rule budget profile. The effects map is
        // only needed to compare exception handlers for a candidate initializer chain.
        if !ssa
            .effects()
            .instructions()
            .iter()
            .any(|effect| matches!(effect.opcode(), 0xbc | 0xbd))
        {
            return Ok(proved);
        }

        let mut effects = BTreeMap::new();
        for effect in ssa.effects().instructions() {
            poll(budget, Some(effect.bci()))?;
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                1,
                Some(effect.bci()),
            )?;
            effects.insert(effect.bci(), effect);
        }

        for block in ssa.blocks() {
            let mut candidates = BTreeMap::new();
            let mut candidate_values = BTreeMap::new();
            let mut candidate_sites: BTreeMap<u32, Vec<crate::init::Site>> = BTreeMap::new();
            for allocation in block.instructions().iter().rev() {
                poll(budget, Some(allocation.bci()))?;
                charge(
                    budget,
                    CountedBudgetDimension::IrItems,
                    1,
                    Some(allocation.bci()),
                )?;
                if !matches!(
                    operations.get(allocation.bci()),
                    Some(Operation::NewArray { .. })
                ) {
                    continue;
                }
                let child_facts =
                    proved.child_facts_with_candidates(&candidates, &candidate_values);
                if let Some((initializer, sites)) = prove_array_initializer(
                    ssa,
                    operations,
                    fields,
                    &child_facts,
                    composition,
                    block,
                    allocation,
                    &effects,
                    &candidates,
                    &candidate_values,
                    budget,
                )? {
                    candidate_values.insert(initializer.final_value, allocation.bci());
                    if !sites.is_empty() {
                        candidate_sites.insert(allocation.bci(), sites);
                    }
                    candidates.insert(allocation.bci(), initializer);
                }
            }
            // A child whose sole consumer is an array store **of an array this block builds**
            // cannot stand alone: only a closed parent expression may commit it. Walk from
            // ordinary consumers after all proofs.
            for (at, candidate) in &candidates {
                if matches!(
                    operations.get(candidate.consumer),
                    Some(Operation::ArrayStore { .. })
                ) && instruction_in_block(block, candidate.consumer).is_some_and(|store| {
                    store_writes_into_a_constructed_array(ssa, operations, block.block(), store)
                }) {
                    continue;
                }
                let mut chain = Vec::new();
                let mut stack = vec![*at];
                let mut closed = true;
                while let Some(next) = stack.pop() {
                    let Some(node) = candidates.get(&next) else {
                        closed = false;
                        break;
                    };
                    chain.push(next);
                    stack.extend(node.children.iter().copied());
                }
                let mut claimed = BTreeSet::new();
                let mut chain_sites = Vec::new();
                let mut array_conflict = !closed;
                if !array_conflict {
                    for bci in &chain {
                        for owned in &candidates[bci].owned {
                            if proved.owns_or_site_owns(*owned, budget)? || !claimed.insert(*owned)
                            {
                                array_conflict = true;
                                break;
                            }
                        }
                        if array_conflict {
                            break;
                        }
                    }
                }
                if array_conflict {
                    continue;
                }
                let mut site_conflict = false;
                'sites: for bci in &chain {
                    if let Some(sites) = candidate_sites.get(bci) {
                        for site in sites {
                            poll(budget, Some(site.head))?;
                            charge(budget, CountedBudgetDimension::IrItems, 1, Some(site.head))?;
                            for owned in &site.owned {
                                poll(budget, Some(*owned))?;
                                charge(budget, CountedBudgetDimension::IrItems, 1, Some(*owned))?;
                                if proved.owns_or_site_owns(*owned, budget)?
                                    || !claimed.insert(*owned)
                                {
                                    site_conflict = true;
                                    break 'sites;
                                }
                            }
                        }
                    }
                }
                if site_conflict {
                    continue;
                }
                for bci in &chain {
                    if let Some(sites) = candidate_sites.remove(bci) {
                        poll(budget, Some(*bci))?;
                        charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
                        for site in sites {
                            poll(budget, Some(site.head))?;
                            charge(budget, CountedBudgetDimension::IrItems, 1, Some(site.head))?;
                            chain_sites.push(site);
                        }
                    }
                }
                for bci in chain {
                    let node = candidates[&bci].clone();
                    proved.owned.extend(node.owned.iter().copied());
                    proved
                        .element_sources
                        .extend(node.element_sources.iter().copied());
                    proved
                        .aliases
                        .insert(node.final_value, node.allocation_value);
                    proved.allocations.insert(bci, node);
                }
                for site in chain_sites {
                    proved.commit_site(site);
                }
            }
        }
        Ok(proved)
    }
}

impl ChildArrayFacts<'_> {
    /// The source interval of a later, already-proved array argument consumed by one reader.
    /// Its candidate proof owns the element/value/use checks; this view only states where the
    /// sibling initializer sits so an earlier array can close the constructor's remaining run.
    pub(crate) fn sibling_argument_sources(
        &self,
        value: ValueId,
        consumer: u32,
        after: u32,
        budget: &mut Budget,
    ) -> Result<Option<BTreeSet<u32>>, StopReason> {
        poll(budget, Some(consumer))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(consumer))?;
        let Some((candidates, candidate_values)) = self.candidates else {
            return Ok(None);
        };
        let Some(allocation) = candidate_values.get(&value) else {
            return Ok(None);
        };
        let Some(initializer) = candidates.get(allocation) else {
            return Ok(None);
        };
        if initializer.final_value != value || initializer.consumer != consumer {
            return Ok(None);
        }
        let mut sources = BTreeSet::new();
        for bci in &initializer.sources {
            poll(budget, Some(*bci))?;
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
            if *bci == consumer {
                continue;
            }
            if *bci <= after || !sources.insert(*bci) {
                return Ok(None);
            }
        }
        Ok(Some(sources))
    }

    #[cfg(test)]
    pub(crate) fn inline_argument_chain_bcis(
        &self,
        allocation: u32,
        dup: u32,
        constructor: u32,
        serves_argument: impl Fn(u32, ValueId) -> bool,
    ) -> Option<BTreeSet<u32>> {
        let mut meter = crate::init::VerifyMeter::unmetered();
        self.inline_argument_chain_bcis_metered(
            allocation,
            dup,
            constructor,
            serves_argument,
            &mut meter,
        )
        .expect("an unmetered child-array lookup cannot stop")
    }

    pub(crate) fn inline_argument_chain_bcis_metered(
        &self,
        allocation: u32,
        dup: u32,
        constructor: u32,
        serves_argument: impl Fn(u32, ValueId) -> bool,
        meter: &mut crate::init::VerifyMeter<'_>,
    ) -> Result<Option<BTreeSet<u32>>, StopReason> {
        let Some(initializer) = self.committed.allocations.get(&allocation).or_else(|| {
            self.candidates
                .and_then(|(candidates, _)| candidates.get(&allocation))
        }) else {
            return Ok(None);
        };
        let consumer = initializer.consumer;
        let within = |bci: u32| dup < bci && bci < constructor;
        let consumer_is_argument = (within(consumer) || consumer == constructor)
            && serves_argument(consumer, initializer.final_value);
        if !consumer_is_argument {
            return Ok(None);
        }
        let mut sources = BTreeSet::new();
        for bci in &initializer.sources {
            meter.charge(CountedBudgetDimension::IrItems, Some(*bci))?;
            if *bci != consumer && !within(*bci) {
                return Ok(None);
            }
            sources.insert(*bci);
        }
        Ok(Some(sources))
    }
}

// Keep the raw SSA, operation, effect and child-proof facts explicit at this bounded proof site;
// bundling them into another state object would duplicate the existing ArrayInitializers plan.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_array_initializer(
    ssa: &SsaTable,
    operations: &Operations,
    fields: &field::Plan,
    child_facts: &ChildArrayFacts<'_>,
    composition: Option<&crate::init::ArrayCompositionContext<'_>>,
    block: &jarde_jvm::method_ir::SsaBlock,
    allocation: &SsaInstruction,
    effects: &BTreeMap<u32, &jarde_jvm::method_ir::CanonicalInstructionEffect>,
    children: &BTreeMap<u32, ArrayInitializer>,
    child_values: &BTreeMap<ValueId, u32>,
    budget: &mut Budget,
) -> Result<Option<(ArrayInitializer, Vec<crate::init::Site>)>, StopReason> {
    let Some(Operation::NewArray {
        element,
        dimensions: 1,
        total_dimensions,
    }) = operations.get(allocation.bci())
    else {
        return Ok(None);
    };
    let component = if *total_dimensions == 1 {
        element.clone()
    } else {
        Type::Reference(format!(
            "{}{}",
            element.spell(),
            "[]".repeat(usize::from(*total_dimensions) - 1)
        ))
    };
    let operands = stack_operands(allocation);
    let [(_, length_value)] = operands.as_slice() else {
        return Ok(None);
    };
    let Some(length) = integer_constant(ssa, operations, *length_value) else {
        return Ok(None);
    };
    let Ok(length) = usize::try_from(length) else {
        return Ok(None);
    };
    if length == 0 {
        return Ok(None);
    }
    let Some((_, mut array_value)) = one_stack_output(allocation) else {
        return Ok(None);
    };
    let allocation_value = array_value;
    // Every `dup` along this initializer chain aliases `allocation_value`; resolve its element type
    // once at depth 0 instead of walking `expected_index` levels of `dup` (which hits
    // `MAX_VALUE_DEPTH` past 24 elements on real lookup tables).
    let Some(actual_element) = array_element(ssa, operations, allocation_value, None) else {
        return Ok(None);
    };
    if actual_element != component {
        return Ok(None);
    }
    let Some(allocation_pos) = position_in_block(block, allocation.bci()) else {
        return Ok(None);
    };
    // Every element needs at least `dup; index; value; arraystore`, and the surviving copy needs
    // one final consumer. This also bounds the Vec capacity by the already decoded Code/IR size.
    let Some(required) = length.checked_mul(4).and_then(|items| items.checked_add(1)) else {
        return Ok(None);
    };
    if block
        .instructions()
        .len()
        .saturating_sub(allocation_pos + 1)
        < required
    {
        return Ok(None);
    }
    if !single_use_at_with_budget(ssa, *length_value, block.block(), allocation.bci(), budget)? {
        return Ok(None);
    }

    let Some(length_bci) = definition_in_block(ssa, *length_value, block.block()) else {
        return Ok(None);
    };
    let allocation_effect = effects.get(&allocation.bci()).copied();
    let Some(allocation_effect) = allocation_effect else {
        return Ok(None);
    };
    let expected_handlers = allocation_effect.handlers();

    let mut owned = vec![allocation.bci(), length_bci];
    let mut elements = Vec::with_capacity(length);
    let mut local_postfix = BTreeMap::new();
    let mut dependencies = BTreeSet::new();
    let mut element_sources = BTreeSet::new();
    let mut child_allocations = Vec::new();
    let mut construction_sites = Vec::new();
    let mut element_sites = Vec::with_capacity(length);
    let mut depth = 1;
    let mut cursor = allocation_pos + 1;

    for expected_index in 0..length {
        let Some(duplicate) = block.instructions().get(cursor) else {
            return Ok(None);
        };
        charge_array_initializer_instruction(duplicate, budget)?;
        if duplicate.opcode() != OPCODE_DUP
            || !matches!(operations.get(duplicate.bci()), Some(Operation::Duplicate))
            || !single_use_at_with_budget(ssa, array_value, block.block(), duplicate.bci(), budget)?
        {
            return Ok(None);
        }
        let Some((_, duplicated)) = single_stack_read(duplicate) else {
            return Ok(None);
        };
        if duplicated != array_value {
            return Ok(None);
        }
        let copies = stack_outputs(duplicate);
        let [(_, first_copy), (_, second_copy)] = copies.as_slice() else {
            return Ok(None);
        };
        if first_copy == second_copy {
            return Ok(None);
        }

        let Some(index_instruction) = block.instructions().get(cursor + 1) else {
            return Ok(None);
        };
        charge_array_initializer_instruction(index_instruction, budget)?;
        let Some((_, index_value)) = one_stack_output(index_instruction) else {
            return Ok(None);
        };
        let Some(expected_index) = i64::try_from(expected_index).ok() else {
            return Ok(None);
        };
        if !matches!(
            operations.get(index_instruction.bci()),
            Some(Operation::Push(ConstantValue::Int(index))) if *index == expected_index
        ) {
            return Ok(None);
        }

        // The first store using either copy is the only store this `dup` can own. An intervening
        // escape, unrelated effect, wrong index or unknown operation fails the closure checks below.
        let mut store_match = None;
        for (store_pos, candidate) in block.instructions().iter().enumerate().skip(cursor + 2) {
            charge_array_initializer_instruction(candidate, budget)?;
            if !matches!(
                operations.get(candidate.bci()),
                Some(Operation::ArrayStore { .. })
            ) {
                continue;
            }
            let candidate_operands = stack_operands(candidate);
            if let [(_, candidate_array), (_, _), (_, _)] = candidate_operands.as_slice()
                && (*candidate_array == *first_copy || *candidate_array == *second_copy)
            {
                store_match = Some((store_pos, candidate, candidate_operands));
                break;
            }
        }
        let Some((store_pos, store, store_operands)) = store_match else {
            return Ok(None);
        };
        let [(_, stored_array), (_, stored_index), (_, stored_value)] = store_operands.as_slice()
        else {
            return Ok(None);
        };
        if *stored_index != index_value
            || !single_use_at_with_budget(ssa, index_value, block.block(), store.bci(), budget)?
        {
            return Ok(None);
        }
        let retained = if *stored_array == *first_copy {
            *second_copy
        } else if *stored_array == *second_copy {
            *first_copy
        } else {
            return Ok(None);
        };
        if !single_use_at_with_budget(ssa, *stored_array, block.block(), store.bci(), budget)? {
            return Ok(None);
        }

        let Some(Operation::ArrayStore {
            element: opcode_element,
        }) = operations.get(store.bci())
        else {
            return Ok(None);
        };
        if !array_store_opcode_matches(&actual_element, opcode_element.as_ref(), store.opcode()) {
            return Ok(None);
        }

        let mut element_dependencies = BTreeSet::new();
        let mut element_site = None;
        let value_context = ExpressionBciContext {
            ssa,
            operations,
            fields,
            block,
            start: cursor + 2,
            end: store_pos,
        };
        let child = child_values
            .get(stored_value)
            .and_then(|at| children.get(at).map(|child| (at, child)))
            .filter(|(_, child)| child.consumer == store.bci());
        if let Some((child_at, child)) = child {
            poll(budget, Some(*child_at))?;
            depth = depth.max(child.depth + 1);
            // Rendering each nested level traverses its final alias and then its allocation.
            if depth > MAX_VALUE_DEPTH / 2 {
                return Ok(None);
            }
            charge(
                budget,
                CountedBudgetDimension::IrItems,
                child.sources.len() as u64,
                Some(*child_at),
            )?;
            if !matches!(operations.get(*child_at), Some(Operation::NewArray { .. }))
                || child.sources.iter().any(|bci| {
                    *bci != store.bci()
                        && !position_in_block(block, *bci)
                            .is_some_and(|pos| pos >= cursor + 2 && pos < store_pos)
                })
            {
                return Ok(None);
            }
            element_dependencies.extend(
                child
                    .sources
                    .iter()
                    .copied()
                    .filter(|bci| *bci != store.bci()),
            );
            child_allocations.push(*child_at);
        } else {
            let constructed_site = if matches!(&component, Type::Reference(_)) {
                (|| -> Result<Option<crate::init::Site>, StopReason> {
                    let Some(composition) = composition else {
                        return Ok(None);
                    };
                    let Some(constructor) = definition_in_block(ssa, *stored_value, block.block())
                    else {
                        return Ok(None);
                    };
                    if constructor < block.instructions()[cursor + 2].bci()
                        || constructor >= store.bci()
                    {
                        return Ok(None);
                    }
                    let mut constructor_instruction = None;
                    for (position, candidate) in block
                        .instructions()
                        .iter()
                        .enumerate()
                        .take(store_pos)
                        .skip(cursor + 2)
                    {
                        charge_array_initializer_instruction(candidate, budget)?;
                        if candidate.bci() == constructor {
                            constructor_instruction = Some((position, candidate));
                            break;
                        }
                    }
                    let Some((_, constructor_instruction)) = constructor_instruction else {
                        return Ok(None);
                    };
                    let Some(Operation::Invoke(call)) = operations.get(constructor) else {
                        return Ok(None);
                    };
                    if call.name() != "<init>" {
                        return Ok(None);
                    }
                    let constructor_reads = stack_operands(constructor_instruction);
                    charge(
                        budget,
                        CountedBudgetDimension::IrItems,
                        constructor_reads.len() as u64,
                        Some(constructor),
                    )?;
                    let Some((_, receiver)) = constructor_reads.first() else {
                        return Ok(None);
                    };
                    let Value::Uninitialized { new_site } = ssa.value(*receiver).ty() else {
                        return Ok(None);
                    };
                    if new_site.block() != block.block() {
                        return Ok(None);
                    }
                    let head = new_site.bci();
                    let mut allocation_position = None;
                    for (position, candidate) in block
                        .instructions()
                        .iter()
                        .enumerate()
                        .take(store_pos)
                        .skip(cursor + 2)
                    {
                        charge_array_initializer_instruction(candidate, budget)?;
                        if candidate.bci() == head {
                            allocation_position = Some((position, candidate));
                            break;
                        }
                    }
                    let Some((position, _)) = allocation_position else {
                        return Ok(None);
                    };
                    let Some(Operation::Allocate { ty }) = operations.get(head) else {
                        return Ok(None);
                    };
                    crate::init::verify_array_store(
                        ssa,
                        operations,
                        fields,
                        child_facts,
                        composition,
                        crate::init::ArrayStoreCandidate {
                            block: block.instructions(),
                            head,
                            index: position,
                            ty: ty.clone(),
                            store: store.bci(),
                            stored_value: *stored_value,
                        },
                        budget,
                    )
                })()
            } else {
                Ok(None)
            };
            let constructed_site = constructed_site?;
            if let Some(site) = constructed_site {
                let interval_dependencies: BTreeSet<u32> = site
                    .expression
                    .iter()
                    .copied()
                    .filter(|bci| {
                        position_in_block(block, *bci)
                            .is_some_and(|pos| pos >= cursor + 2 && pos < store_pos)
                    })
                    .collect();
                if interval_dependencies.is_empty() {
                    return Ok(None);
                }
                element_dependencies = interval_dependencies;
                if !expression_values_have_single_use_except(
                    ssa,
                    block,
                    &element_dependencies,
                    &site.single_use_atoms,
                    store.bci(),
                    budget,
                )? || !dependency_uses_stay_within_metered(
                    ssa,
                    block,
                    &element_dependencies,
                    store.bci(),
                    budget,
                )? {
                    return Ok(None);
                }
                element_sources.extend(site.expression.iter().copied());
                element_site = Some(site.head);
                construction_sites.extend(site.into_composition_sites(budget)?);
            } else {
                let postfix = if component == Type::Int {
                    prove_local_postfix_element(
                        ssa,
                        operations,
                        block,
                        cursor + 2,
                        store_pos,
                        *stored_value,
                        budget,
                    )?
                } else {
                    None
                };
                if let Some(postfix) = postfix {
                    element_dependencies.extend([postfix.load, postfix.update]);
                    owned.push(postfix.update);
                    local_postfix.insert(store.bci(), postfix);
                } else if !collect_expression_bcis(
                    &value_context,
                    *stored_value,
                    &mut element_dependencies,
                    &mut BTreeSet::new(),
                    budget,
                    0,
                )? {
                    return Ok(None);
                }
                if !expression_values_have_single_use(
                    ssa,
                    block,
                    &element_dependencies,
                    store.bci(),
                    budget,
                )? || !dependency_uses_stay_within(
                    ssa,
                    block,
                    &element_dependencies,
                    store.bci(),
                    budget,
                )? {
                    return Ok(None);
                }
            }
        }
        if element_dependencies.is_empty()
            || !interval_is_expression(block, cursor + 2, store_pos, &element_dependencies, budget)?
        {
            return Ok(None);
        }
        dependencies.extend(element_dependencies.iter().copied());
        element_sources.extend(element_dependencies.iter().copied());
        elements.push((*stored_value, store.bci()));
        element_sites.push(element_site);
        owned.extend([duplicate.bci(), index_instruction.bci(), store.bci()]);

        if expected_index + 1 == i64::try_from(length).unwrap_or(i64::MAX) {
            let Some(reader) = array_initializer_reader(
                ArrayReaderContext {
                    ssa,
                    operations,
                    fields,
                    child_facts,
                    effects,
                },
                expected_handlers,
                block,
                store_pos,
                retained,
                budget,
            )?
            else {
                return Ok(None);
            };
            let Some(consumer) = block.instructions().get(reader) else {
                return Ok(None);
            };
            charge_array_initializer_instruction(consumer, budget)?;
            if !array_initializer_consumer(operations, fields, consumer, retained)
                && !(consumer.opcode() == 0x53
                    && matches!(stack_operands(consumer).as_slice(), [(_, _), (_, _), (_, value)] if *value == retained))
                || !single_use_at_with_budget(ssa, retained, block.block(), consumer.bci(), budget)?
            {
                return Ok(None);
            }
            cursor = reader;
        } else {
            let Some(next_duplicate) = block.instructions().get(store_pos + 1) else {
                return Ok(None);
            };
            if !matches!(
                operations.get(next_duplicate.bci()),
                Some(Operation::Duplicate)
            ) || !single_use_at_with_budget(
                ssa,
                retained,
                block.block(),
                next_duplicate.bci(),
                budget,
            )? {
                return Ok(None);
            }
            cursor = store_pos + 1;
        }
        array_value = retained;
    }

    let consumer = block.instructions()[cursor].bci();
    let mut source_bcis: BTreeSet<u32> = owned.iter().copied().collect();
    source_bcis.extend(dependencies);
    source_bcis.insert(consumer);
    for bci in &source_bcis {
        poll(budget, Some(*bci))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(*bci))?;
        let Some(effect) = effects.get(bci) else {
            return Ok(None);
        };
        if effect.may_throw() && effect.handlers() != expected_handlers {
            return Ok(None);
        }
    }

    Ok(Some((
        ArrayInitializer {
            allocation_value,
            final_value: array_value,
            elements,
            element_sites,
            local_postfix,
            element_sources: element_sources.into_iter().collect(),
            owned,
            sources: source_bcis.into_iter().collect(),
            consumer,
            children: child_allocations,
            depth,
        },
        construction_sites,
    )))
}

/// The only local update admitted inside an initializer element is the physical
/// `iload slot; iinc slot, +1; iastore` window. The old local version may feed exactly
/// the load and update; the old stack copy may feed only this store.
pub(crate) fn prove_local_postfix_element(
    ssa: &SsaTable,
    operations: &Operations,
    block: &jarde_jvm::method_ir::SsaBlock,
    start: usize,
    store_pos: usize,
    stored_value: ValueId,
    budget: &mut Budget,
) -> Result<Option<LocalPostfixElement>, StopReason> {
    if store_pos != start + 2 {
        return Ok(None);
    }
    let [load, update] = &block.instructions()[start..store_pos] else {
        return Ok(None);
    };
    charge_array_initializer_instruction(load, budget)?;
    charge_array_initializer_instruction(update, budget)?;
    let Some(Operation::Load { slot }) = operations.get(load.bci()) else {
        return Ok(None);
    };
    if !matches!(load.opcode(), 0x15 | 0x1a..=0x1d)
        || !matches!(operations.get(update.bci()), Some(Operation::Increment { slot: updated, amount: 1 }) if updated == slot)
    {
        return Ok(None);
    }
    let ([(Slot::Local(read_slot), old_local)], [(Slot::Stack(_), loaded)]) =
        (load.reads(), load.writes())
    else {
        return Ok(None);
    };
    let ([(Slot::Local(update_slot), update_old)], [(Slot::Local(written_slot), new_local)]) =
        (update.reads(), update.writes())
    else {
        return Ok(None);
    };
    if read_slot != slot
        || update_slot != slot
        || written_slot != slot
        || old_local != update_old
        || old_local == new_local
        || *loaded != stored_value
        || !single_use_at_with_budget(
            ssa,
            stored_value,
            block.block(),
            block.instructions()[store_pos].bci(),
            budget,
        )?
    {
        return Ok(None);
    }
    let uses = ssa.value(*old_local).uses();
    for usage in uses {
        poll(budget, usage.bci())?;
        charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
    }
    if uses.len() != 2
        || !uses
            .iter()
            .any(|use_site| use_site.block() == block.block() && use_site.bci() == Some(load.bci()))
        || !uses.iter().any(|use_site| {
            use_site.block() == block.block() && use_site.bci() == Some(update.bci())
        })
    {
        return Ok(None);
    }
    Ok(Some(LocalPostfixElement {
        slot: *slot,
        old_local: *old_local,
        load: load.bci(),
        update: update.bci(),
    }))
}

pub(crate) fn charge_array_initializer_instruction(
    instruction: &SsaInstruction,
    budget: &mut Budget,
) -> Result<(), StopReason> {
    poll(budget, Some(instruction.bci()))?;
    charge(
        budget,
        CountedBudgetDimension::IrItems,
        1,
        Some(instruction.bci()),
    )
}

pub(crate) fn integer_constant(
    ssa: &SsaTable,
    operations: &Operations,
    value: ValueId,
) -> Option<i64> {
    let Definition::Instruction { bci, .. } = ssa.value(value).def() else {
        return None;
    };
    match operations.get(*bci)? {
        Operation::Push(ConstantValue::Int(value)) => Some(*value),
        _ => None,
    }
}

pub(crate) fn single_use_at_with_budget(
    ssa: &SsaTable,
    value: ValueId,
    block: &CanonicalBlockId,
    at: u32,
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    poll(budget, Some(at))?;
    charge(budget, CountedBudgetDimension::IrItems, 1, Some(at))?;
    let uses = ssa.value(value).uses();
    for usage in uses {
        poll(budget, usage.bci())?;
        charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
    }
    Ok(matches!(uses, [usage] if usage.block() == block && usage.bci() == Some(at)))
}

pub(crate) fn array_store_opcode_matches(
    component: &Type,
    opcode_element: Option<&Type>,
    opcode: u8,
) -> bool {
    match component {
        Type::Reference(_) => opcode == 0x53 && opcode_element.is_none(),
        Type::Boolean | Type::Byte => opcode == 0x54 && opcode_element == Some(&Type::Int),
        Type::Char => opcode == 0x55 && opcode_element == Some(&Type::Int),
        Type::Short => opcode == 0x56 && opcode_element == Some(&Type::Int),
        Type::Int => opcode == 0x4f && opcode_element == Some(&Type::Int),
        Type::Long => opcode == 0x50 && opcode_element == Some(&Type::Long),
        Type::Float => opcode == 0x51 && opcode_element == Some(&Type::Float),
        Type::Double => opcode == 0x52 && opcode_element == Some(&Type::Double),
    }
}

pub(crate) fn array_initializer_consumer(
    operations: &Operations,
    fields: &field::Plan,
    instruction: &SsaInstruction,
    value: ValueId,
) -> bool {
    if !stack_operands(instruction)
        .iter()
        .any(|(_, operand)| *operand == value)
    {
        return false;
    }
    match operations.get(instruction.bci()) {
        Some(Operation::Return | Operation::Store { .. } | Operation::Invoke(_))
        | Some(Operation::InvokeDynamic(_)) => true,
        Some(Operation::Field {
            access: FieldAccess::Write,
            ..
        }) => fields
            .claim(instruction.bci())
            .is_some_and(|(_, shape)| shape.writes()),
        // The dance's single reader may also be a **subscript or a length**: the array the value
        // is, read one step further (`new int[]{9}[0]`, `new int[]{9}.length`). The reader is the
        // value's only use — the caller's own single-use test states that — so the text written at
        // that position is the array expression itself, exactly as the positions above write it.
        // Only the **receiver** position is admitted: the value the read indexes. An element store
        // whose *array* operand is this value is the child geometry of an outer initializer, which
        // only the closed parent chain may commit, and a store into an array the same expression
        // built is no Java assignment target at all.
        Some(
            Operation::ArrayLoad | Operation::ArrayElementLoad { .. } | Operation::ArrayLength,
        ) => {
            matches!(stack_operands(instruction).as_slice(), [(_, array), ..] if *array == value)
        }
        _ => false,
    }
}

/// The position of the instruction one proved initializer's retained array value is **read** by.
///
/// The positions that read the array with no operand of their own — a local store, a field write,
/// a call, a `return`, an element store — are read by the instruction immediately after the last
/// element store, which is where the text of every one of them lands. A **subscript** reads its
/// array only after producing its index (`…; iastore; iconst_0; iaload`, `…; iastore; iload i;
/// iaload`), so its reader stands one step further: it is the value's own single use, and the
/// instructions between the store and it are the reader's other operand — an expression run judged
/// exactly the way this initializer's own element values are judged ([`collect_expression_bcis`]),
/// so the two ends of one dance are read by one classification and not by two.
///
/// Anything else in between (an instruction no operand of the reader produces, an effect of its
/// own, a value a later statement reads) is not this proof's business: the initializer stays
/// unproved, exactly as it did when the instruction after the store was the only reader this walk
/// looked at.
#[derive(Clone, Copy)]
pub(crate) struct ArrayReaderContext<'a> {
    pub(crate) ssa: &'a SsaTable,
    pub(crate) operations: &'a Operations,
    pub(crate) fields: &'a field::Plan,
    pub(crate) child_facts: &'a ChildArrayFacts<'a>,
    pub(crate) effects: &'a BTreeMap<u32, &'a jarde_jvm::method_ir::CanonicalInstructionEffect>,
}

pub(crate) fn array_initializer_reader(
    ctx: ArrayReaderContext<'_>,
    expected_handlers: &[u32],
    block: &jarde_jvm::method_ir::SsaBlock,
    store_pos: usize,
    retained: ValueId,
    budget: &mut Budget,
) -> Result<Option<usize>, StopReason> {
    let ArrayReaderContext {
        ssa,
        operations,
        fields,
        child_facts,
        effects,
    } = ctx;
    let Some(next) = block.instructions().get(store_pos + 1) else {
        return Ok(None);
    };
    let next_is_constructor = matches!(
        operations.get(next.bci()),
        Some(Operation::Invoke(call))
            if call.kind() == InvokeKind::Special && call.name() == "<init>"
    );
    if single_use_at_with_budget(ssa, retained, block.block(), next.bci(), budget)?
        && !next_is_constructor
    {
        return Ok(Some(store_pos + 1));
    }
    let uses = ssa.value(retained).uses();
    for usage in uses {
        poll(budget, usage.bci())?;
        charge(budget, CountedBudgetDimension::IrItems, 1, usage.bci())?;
    }
    let [usage] = uses else {
        return Ok(None);
    };
    if usage.block() != block.block() {
        return Ok(None);
    }
    let Some(reader) = usage.bci() else {
        return Ok(None);
    };
    let Some(reader_pos) = position_in_block(block, reader) else {
        return Ok(None);
    };
    if reader_pos <= store_pos {
        return Ok(None);
    }
    let Some(instruction) = block.instructions().get(reader_pos) else {
        return Ok(None);
    };
    let context = ExpressionBciContext {
        ssa,
        operations,
        fields,
        block,
        start: store_pos + 1,
        end: reader_pos,
    };
    let operands = stack_operands(instruction);
    let constructor = matches!(
        operations.get(reader),
        Some(Operation::Invoke(call))
            if call.kind() == InvokeKind::Special && call.name() == "<init>"
    );
    let mut dependencies = BTreeSet::new();
    let mut sibling_sources = BTreeSet::new();
    let mut seen = BTreeSet::new();
    if constructor {
        let mut retained_position = None;
        let mut operand_counts = BTreeMap::new();
        for (position, (_, value)) in operands.iter().enumerate() {
            poll(budget, Some(reader))?;
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(reader))?;
            *operand_counts.entry(*value).or_insert(0usize) += 1;
            if *value == retained && retained_position.replace(position).is_some() {
                return Ok(None);
            }
        }
        let Some(retained_position) = retained_position else {
            return Ok(None);
        };
        if retained_position == 0 || operand_counts.get(&retained) != Some(&1) {
            return Ok(None);
        }
        // Prefix operands have already run before the current initializer's last store. Entry
        // values and this block's entry phis are available from block entry; an instruction value
        // must be produced earlier in this same block. Other definitions cannot justify skipping
        // their producer interval.
        for (_, value) in operands.iter().take(retained_position) {
            poll(budget, Some(reader))?;
            charge(budget, CountedBudgetDimension::IrItems, 1, Some(reader))?;
            let available_before_store = match ssa.value(*value).def() {
                Definition::Entry { .. } => true,
                Definition::Phi {
                    block: definition_block,
                    ..
                } => definition_block == block.block(),
                Definition::Instruction {
                    block: definition_block,
                    bci,
                } => {
                    let mut before_store = false;
                    if definition_block == block.block() {
                        for earlier in block.instructions().iter().take(store_pos) {
                            poll(budget, Some(earlier.bci()))?;
                            charge(
                                budget,
                                CountedBudgetDimension::AnalysisSteps,
                                1,
                                Some(earlier.bci()),
                            )?;
                            if earlier.bci() == *bci {
                                before_store = true;
                                break;
                            }
                        }
                    }
                    before_store
                }
                Definition::Caught { .. } => false,
            };
            if !available_before_store {
                return Ok(None);
            }
        }
        // Java evaluates the receiver and earlier arguments before this array expression. The
        // definition checks above prove their values are already available before the store; only
        // later physical operands close this reader's remaining run.
        for (_, operand) in operands.iter().skip(retained_position + 1) {
            let is_sibling_array = child_facts.sibling_argument_sources(
                *operand,
                reader,
                block.instructions()[store_pos].bci(),
                budget,
            )?;
            if let Some(sources) = is_sibling_array {
                if operand_counts.get(operand) != Some(&1) {
                    return Ok(None);
                }
                for source in sources {
                    if !sibling_sources.insert(source) {
                        return Ok(None);
                    }
                }
            } else if !collect_expression_bcis(
                &context,
                *operand,
                &mut dependencies,
                &mut seen,
                budget,
                0,
            )? {
                return Ok(None);
            }
        }
    } else {
        for (_, operand) in operands {
            if operand == retained {
                continue;
            }
            if !collect_expression_bcis(&context, operand, &mut dependencies, &mut seen, budget, 0)?
            {
                return Ok(None);
            }
        }
    }
    // The run must be exactly the later argument productions: earlier physical operands were
    // evaluated before this initializer, while a sibling array contributes only its already
    // proved source interval and remains outside this initializer's own source/ownership set.
    let interval: BTreeSet<u32> = block.instructions()[store_pos + 1..reader_pos]
        .iter()
        .map(SsaInstruction::bci)
        .collect();
    if sibling_sources
        .iter()
        .any(|source| dependencies.contains(source))
    {
        return Ok(None);
    }
    let accounted: BTreeSet<u32> = dependencies
        .iter()
        .chain(sibling_sources.iter())
        .copied()
        .collect();
    if interval != accounted
        || !dependency_uses_stay_within(ssa, block, &dependencies, reader, budget)?
    {
        return Ok(None);
    }
    // Every effect in the suffix is evaluated as part of the same constructor expression. Its
    // exception edge must agree with the array element run, including sources certified by a
    // sibling initializer; those sibling sources remain outside this array's own ownership.
    for source in accounted {
        poll(budget, Some(source))?;
        charge(budget, CountedBudgetDimension::IrItems, 1, Some(source))?;
        let Some(effect) = effects.get(&source) else {
            return Ok(None);
        };
        if effect.may_throw() && effect.handlers() != expected_handlers {
            return Ok(None);
        }
    }
    Ok(Some(reader_pos))
}

/// Whether one candidate's consumer is an element store **into an array this run builds in this
/// block**.
///
/// That store is the child geometry of an outer initializer: the parent's own `dup` produced the
/// copy the store writes through, so the array the element is stored into is the very expression
/// the candidate belongs to (a hand-built store may name the creation itself). Only the closed
/// parent chain may commit such a candidate — whether or not the parent's own proof closed, which
/// is the reading the commit walk always had. A store into an array the body already had (a field
/// read, a local, a parameter) is no such geometry: the store is the dance's own single reader, and
/// the candidate stands alone.
pub(crate) fn store_writes_into_a_constructed_array(
    ssa: &SsaTable,
    operations: &Operations,
    block: &CanonicalBlockId,
    store: &SsaInstruction,
) -> bool {
    let Some((_, array)) = stack_operands(store).first().copied() else {
        return false;
    };
    match ssa.value(array).def() {
        Definition::Instruction { block: origin, bci } if origin == block => matches!(
            operations.get(*bci),
            Some(Operation::Duplicate | Operation::NewArray { .. })
        ),
        _ => false,
    }
}
