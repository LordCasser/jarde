//! Bounded reference producer/copy constraints shared by selected-Header proofs and local planning.
//! Descriptor uses constrain the declarations Java will read; verifier names on copies and phis
//! are not independent producers. Named conversions consume exact-BCI, environment-bound facts.
//! The registered platform parent rows are raw class-header facts, separate from selected Headers.

use crate::decode::Operations;
use crate::facts::{ConstantValue, FieldAccess, Operation};
use jarde_jvm::method_ir::{
    Definition, PhiInput, RefType, Slot, SsaTable, SsaValue, Value, ValueId,
};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::error::Result;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Reference constraints over the current immutable method. Domains contain producer types and
/// descriptor requirements, propagated only along actual local copies. They are possible source
/// declarations, not assertions that any conversion is legal.
pub(crate) struct ReferenceConstraints {
    pub(crate) bounds: ReferenceBounds,
    pub(crate) domains: BTreeMap<u16, BTreeSet<String>>,
    pub(crate) requirements: BTreeMap<(u16, u32), BTreeSet<String>>,
    pub(crate) consumers: Vec<(u32, ValueId, String)>,
    pub(crate) stores: Vec<(u16, u32, ValueId)>,
    pub(crate) array_uses: BTreeSet<(u16, u32, u8)>,
}

pub(crate) fn reference_constraints(
    ssa: &SsaTable,
    operations: &Operations,
    return_type: Option<&crate::ast::Type>,
    has_receiver: bool,
    budget: &mut Budget,
) -> Result<ReferenceConstraints> {
    use crate::facts::InvokeKind;
    let bounds = reference_bounds(ssa, operations, has_receiver, budget)?;
    let mut domains = BTreeMap::<u16, BTreeSet<String>>::new();
    let mut requirements = BTreeMap::<(u16, u32), BTreeSet<String>>::new();
    let mut consumers = Vec::new();
    let mut stores = Vec::new();
    let mut copies = BTreeSet::new();
    let mut array_uses = BTreeSet::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            let bci = instruction.bci();
            let mut stack: Vec<_> = instruction
                .reads()
                .iter()
                .filter_map(|(slot, value)| {
                    if let Slot::Stack(depth) = slot {
                        Some((*depth, *value))
                    } else {
                        None
                    }
                })
                .collect();
            stack.sort_by_key(|(depth, _)| *depth);
            if matches!(
                operations.get(bci),
                Some(
                    Operation::ArrayLength
                        | Operation::ArrayLoad
                        | Operation::ArrayElementLoad { .. }
                        | Operation::ArrayStore { .. }
                )
            ) && let Some((_, array)) = stack.first()
            {
                for origin in bounds.local_sources(*array, budget)? {
                    budget.charge(CountedBudgetDimension::IrItems, 1)?;
                    array_uses.insert(origin);
                }
            }
            let mut require = |ordinal: usize, ty: crate::ast::Type| {
                if let (Some((_, value)), crate::ast::Type::Reference(target)) =
                    (stack.get(ordinal), ty)
                {
                    consumers.push((bci, *value, target));
                }
            };
            match operations.get(bci) {
                Some(Operation::Invoke(target)) => {
                    let receiver = usize::from(target.kind() != InvokeKind::Static);
                    if matches!(target.kind(), InvokeKind::Virtual | InvokeKind::Interface)
                        && let Some(owner) = crate::build::spell_class_operand(target.raw_owner())
                    {
                        require(0, crate::ast::Type::Reference(owner));
                    }
                    if let Ok(facts) = jarde_reader::classfile::descriptor_facts(
                        &target.raw_descriptor().0,
                        jarde_reader::classfile::DescriptorKind::Method,
                    ) {
                        for (ordinal, component) in facts.parameters().iter().enumerate() {
                            if let Some(ty) = crate::type_of_component(component) {
                                require(ordinal + receiver, ty);
                            }
                        }
                    }
                }
                Some(Operation::InvokeDynamic(site)) => {
                    if let Ok(facts) = jarde_reader::classfile::descriptor_facts(
                        &site.raw_descriptor().0,
                        jarde_reader::classfile::DescriptorKind::Method,
                    ) {
                        for (ordinal, component) in facts.parameters().iter().enumerate() {
                            if let Some(ty) = crate::type_of_component(component) {
                                require(ordinal, ty);
                            }
                        }
                    }
                }
                Some(Operation::Return) => {
                    if let Some(ty) = return_type {
                        require(0, ty.clone());
                    }
                }
                Some(Operation::Throw) => {
                    require(
                        0,
                        crate::ast::Type::Reference("java.lang.Throwable".to_owned()),
                    );
                }
                Some(
                    Operation::ArrayElementLoad { element: None }
                    | Operation::ArrayStore { element: None },
                ) => {
                    require(
                        0,
                        crate::ast::Type::Reference("java.lang.Object[]".to_owned()),
                    );
                }
                Some(Operation::Field {
                    access,
                    is_static,
                    owner,
                    descriptor,
                    ..
                }) => {
                    if !is_static && let Some(owner) = crate::names::source_class_name(owner) {
                        require(0, crate::ast::Type::Reference(owner));
                    }
                    if *access == FieldAccess::Write
                        && let Some(ty) =
                            crate::source_proof::generic_call_reference_type_from_descriptor(
                                &descriptor.0,
                            )
                    {
                        require(usize::from(!is_static), ty);
                    }
                }
                Some(Operation::Store { slot }) if stack.len() == 1 => {
                    let value = stack[0].1;
                    if let Some(types) = bounds.types_of(value) {
                        let domain = domains.entry(*slot).or_default();
                        budget.charge(CountedBudgetDimension::IrItems, 1)?;
                        domain.insert("java.lang.Object".to_owned());
                        for ty in types {
                            budget.charge(CountedBudgetDimension::IrItems, 1)?;
                            domain.insert(ty.to_owned());
                        }
                        stores.push((*slot, bci, value));
                        for (source, load, projection) in bounds.local_sources(value, budget)? {
                            copies.insert((source, load, projection, *slot, bci));
                        }
                    }
                }
                Some(Operation::Load { slot }) => {
                    for (_, value) in instruction.writes() {
                        if let Some(types) = bounds.types_of(*value) {
                            for ty in types {
                                budget.charge(CountedBudgetDimension::IrItems, 1)?;
                                domains.entry(*slot).or_default().insert(ty.to_owned());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for (_, value, target) in &consumers {
        for (slot, load, projection) in bounds.local_sources(*value, budget)? {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::IrItems, 2)?;
            let target = format!("{target}{}", "[]".repeat(usize::from(projection)));
            domains.entry(slot).or_default().insert(target.clone());
            requirements.entry((slot, load)).or_default().insert(target);
        }
    }
    // A copy can constrain both ends. Partition slots into undirected connected components and
    // verify potential consistency (`p[from] == p[to] + proj`) before choosing exact bidirectional
    // closure vs. bounded 3-phase propagation for inconsistent (nonzero-cycle) components.
    let copies: Vec<_> = copies.into_iter().collect();
    propagate_copy_domains(&copies, &mut domains, budget)?;
    Ok(ReferenceConstraints {
        bounds,
        domains,
        requirements,
        consumers,
        stores,
        array_uses,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ComponentConsistency {
    Consistent,
    Inconsistent,
}

fn strip_array_dimensions(mut name: &str, projection: u8) -> Option<&str> {
    for _ in 0..projection {
        name = name.strip_suffix("[]")?;
    }
    Some(name)
}

fn propagate_copy_domains(
    copies: &[(u16, u32, u8, u16, u32)],
    domains: &mut BTreeMap<u16, BTreeSet<String>>,
    budget: &mut Budget,
) -> Result<()> {
    let mut adjacent = BTreeMap::<u16, BTreeSet<usize>>::new();
    for (index, (source, _, _, target, _)) in copies.iter().enumerate() {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::IrEdges, 2)?;
        adjacent.entry(*source).or_default().insert(index);
        adjacent.entry(*target).or_default().insert(index);
    }
    budget.charge(CountedBudgetDimension::IrItems, domains.len() as u64 * 2)?;

    let mut visited = BTreeSet::new();
    for &root in adjacent.keys() {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if !visited.insert(root) {
            continue;
        }
        // Step 1: Partition undirected connected component and verify potential consistency.
        // Every edge `(from, _, proj, to, _)` constrains `p[from] == p[to] + proj`.
        let mut component_slots = BTreeSet::new();
        let mut component_edges = BTreeSet::new();
        let mut potential = BTreeMap::<u16, i64>::new();
        budget.charge(CountedBudgetDimension::IrItems, 1)?;
        potential.insert(root, 0);
        let mut bfs = VecDeque::from([root]);
        let mut consistency = ComponentConsistency::Consistent;

        while let Some(slot) = bfs.pop_front() {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            component_slots.insert(slot);
            let slot_potential = potential[&slot];
            for &edge_idx in adjacent.get(&slot).into_iter().flatten() {
                budget.poll()?;
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                component_edges.insert(edge_idx);
                let (from, _, projection, to, _) = copies[edge_idx];
                let proj = i64::from(projection);
                let (neighbor, expected_potential) = if from == slot {
                    (to, slot_potential - proj)
                } else {
                    (from, slot_potential + proj)
                };
                match potential.get(&neighbor) {
                    Some(&existing) => {
                        if existing != expected_potential {
                            consistency = ComponentConsistency::Inconsistent;
                        }
                    }
                    None => {
                        budget.charge(CountedBudgetDimension::IrItems, 1)?;
                        potential.insert(neighbor, expected_potential);
                        visited.insert(neighbor);
                        bfs.push_back(neighbor);
                    }
                }
            }
        }

        match consistency {
            ComponentConsistency::Consistent => {
                // Step 2A: All undirected cycles have net weight 0, so `rank(slot) - p[slot]`
                // is invariant and full bidirectional propagation is exact and terminating.
                propagate_component_bidirectional(
                    &component_slots,
                    &adjacent,
                    copies,
                    domains,
                    budget,
                )?;
            }
            ComponentConsistency::Inconsistent => {
                // Step 2B: Nonzero-weight undirected cycle (e.g. slot reuse with both array and
                // element copies). Run 3 bounded monotone phases so array ranks cannot diverge.
                // Phase 1: rank-non-increasing closure (proj == 0 bidirectional, proj > 0 forward).
                propagate_component_non_increasing(
                    &component_slots,
                    &adjacent,
                    copies,
                    domains,
                    budget,
                )?;

                // Phase 2: single-hop backward lift from the frozen Phase-1 snapshot.
                let mut lifted_targets = BTreeSet::new();
                for &edge_idx in &component_edges {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    let (_, _, projection, to, _) = copies[edge_idx];
                    if projection > 0 {
                        lifted_targets.insert(to);
                    }
                }
                let mut phase1_snapshot = BTreeMap::<u16, BTreeSet<String>>::new();
                for slot in lifted_targets {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if let Some(set) = domains.get(&slot) {
                        budget.charge(CountedBudgetDimension::AnalysisSteps, set.len() as u64)?;
                        phase1_snapshot.insert(slot, set.clone());
                    }
                }
                for &edge_idx in &component_edges {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    let (from, _, projection, to, _) = copies[edge_idx];
                    if projection == 0 {
                        continue;
                    }
                    let Some(target_domain) = phase1_snapshot.get(&to) else {
                        continue;
                    };
                    let suffixes = "[]".repeat(usize::from(projection));
                    for name in target_domain {
                        budget.poll()?;
                        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                        if crate::names::peel_array_brackets(name).1 + usize::from(projection) > 255
                        {
                            continue;
                        }
                        let candidate = format!("{name}{suffixes}");
                        let domain = domains.entry(from).or_default();
                        if !domain.contains(&candidate) {
                            budget.charge(CountedBudgetDimension::IrItems, 1)?;
                            domain.insert(candidate);
                        }
                    }
                }

                // Phase 3: rank-non-increasing closure so Phase-2 lifts propagate along
                // proj == 0 fan-outs and downstream forward peels without re-entering lifts.
                propagate_component_non_increasing(
                    &component_slots,
                    &adjacent,
                    copies,
                    domains,
                    budget,
                )?;
            }
        }
    }
    Ok(())
}

fn propagate_component_bidirectional(
    component_slots: &BTreeSet<u16>,
    adjacent: &BTreeMap<u16, BTreeSet<usize>>,
    copies: &[(u16, u32, u8, u16, u32)],
    domains: &mut BTreeMap<u16, BTreeSet<String>>,
    budget: &mut Budget,
) -> Result<()> {
    let mut queue = VecDeque::new();
    let mut queued = BTreeSet::new();
    for &slot in component_slots {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if domains.get(&slot).is_some_and(|set| !set.is_empty()) {
            queue.push_back(slot);
            queued.insert(slot);
        }
    }
    while let Some(slot) = queue.pop_front() {
        queued.remove(&slot);
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let count = domains.get(&slot).map_or(0, BTreeSet::len);
        budget.charge(CountedBudgetDimension::AnalysisSteps, count as u64)?;
        let source = domains.get(&slot).cloned().unwrap_or_default();
        for index in adjacent.get(&slot).into_iter().flatten() {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            let (from, _, projection, to, _) = &copies[*index];
            let suffixes = (*from != slot).then(|| "[]".repeat(usize::from(*projection)));
            for name in &source {
                budget.poll()?;
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                if *from == slot {
                    let Some(candidate) = strip_array_dimensions(name.as_str(), *projection) else {
                        continue;
                    };
                    let domain = domains.entry(*to).or_default();
                    if !domain.contains(candidate) {
                        budget.charge(CountedBudgetDimension::IrItems, 1)?;
                        domain.insert(candidate.to_owned());
                        if queued.insert(*to) {
                            queue.push_back(*to);
                        }
                    }
                } else {
                    if crate::names::peel_array_brackets(name).1 + usize::from(*projection) > 255 {
                        continue;
                    }
                    let candidate = format!("{name}{}", suffixes.as_deref().unwrap_or_default());
                    let domain = domains.entry(*from).or_default();
                    if !domain.contains(&candidate) {
                        budget.charge(CountedBudgetDimension::IrItems, 1)?;
                        domain.insert(candidate);
                        if queued.insert(*from) {
                            queue.push_back(*from);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn propagate_component_non_increasing(
    component_slots: &BTreeSet<u16>,
    adjacent: &BTreeMap<u16, BTreeSet<usize>>,
    copies: &[(u16, u32, u8, u16, u32)],
    domains: &mut BTreeMap<u16, BTreeSet<String>>,
    budget: &mut Budget,
) -> Result<()> {
    let mut queue = VecDeque::new();
    let mut queued = BTreeSet::new();
    for &slot in component_slots {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if domains.get(&slot).is_some_and(|set| !set.is_empty()) {
            queue.push_back(slot);
            queued.insert(slot);
        }
    }
    while let Some(slot) = queue.pop_front() {
        queued.remove(&slot);
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let count = domains.get(&slot).map_or(0, BTreeSet::len);
        budget.charge(CountedBudgetDimension::AnalysisSteps, count as u64)?;
        let source = domains.get(&slot).cloned().unwrap_or_default();
        for index in adjacent.get(&slot).into_iter().flatten() {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            let (from, _, projection, to, _) = &copies[*index];
            let destination = if *from == slot {
                *to
            } else if *projection == 0 {
                *from
            } else {
                continue;
            };
            for name in &source {
                budget.poll()?;
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                let Some(candidate) = strip_array_dimensions(name.as_str(), *projection) else {
                    continue;
                };
                let domain = domains.entry(destination).or_default();
                if !domain.contains(candidate) {
                    budget.charge(CountedBudgetDimension::IrItems, 1)?;
                    domain.insert(candidate.to_owned());
                    if queued.insert(destination) {
                        queue.push_back(destination);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Complete reference producer bounds for this SSA table. Types are interned once; propagation
/// copies small indices, rather than duplicating class-name strings at each value and phi.
pub(crate) struct ReferenceBounds {
    names: Vec<String>,
    values: BTreeMap<ValueId, BTreeSet<usize>>,
    reads: BTreeMap<ValueId, (u16, u32)>,
    flows: BTreeMap<ValueId, Vec<(ValueId, u8)>>,
}

/// The original named producer type and its format, before source spelling. A CONSTANT_Class
/// operand is an internal name/array descriptor; a declared parameter/field/result is a descriptor.
/// Copies and phis are handled by the existing flow graph, never by reinterpreting their names.
pub(crate) fn named_reference_type<'a>(
    value: &'a SsaValue,
    operations: &Operations,
    has_receiver: bool,
) -> Option<(&'a [u8], &'a jarde_reader::view::LoaderId, bool)> {
    let Value::Ref(RefType::Named { name, loader }) = value.ty() else {
        return None;
    };
    let class_operand = match value.def() {
        Definition::Entry {
            slot: Slot::Local(0),
            ..
        } => has_receiver,
        Definition::Caught { .. } => true,
        Definition::Instruction { bci, .. } => match operations.get(*bci) {
            Some(Operation::Allocate { .. } | Operation::CheckCast { .. }) => true,
            Some(Operation::Invoke(target)) => target.raw_name().0 == b"<init>",
            _ => false,
        },
        _ => false,
    };
    Some((name, loader, class_operand))
}

impl ReferenceBounds {
    /// The same actual SSA copy/phi/array dependencies used by erased bounds. Source Signature
    /// propagation consumes this graph rather than reconstructing another stack or local walk.
    pub(crate) fn parents_of(&self, value: ValueId) -> &[(ValueId, u8)] {
        self.flows.get(&value).map_or(&[], Vec::as_slice)
    }

    /// None is an unproved producer; an empty set is the proved null-only bound.
    pub(crate) fn types_of(&self, value: ValueId) -> Option<impl Iterator<Item = &str>> {
        Some(
            self.values
                .get(&value)?
                .iter()
                .map(|index| self.names[*index].as_str()),
        )
    }

    /// The physical loads from which a consumer obtains its reference. A projection counts
    /// reference-array element reads between that load and the consumer. Casts and fresh values
    /// stop the walk: they have their own type and do not impose an upcast on the earlier local.
    pub(crate) fn local_sources(
        &self,
        value: ValueId,
        budget: &mut Budget,
    ) -> Result<BTreeSet<(u16, u32, u8)>> {
        collect_local_sources(value, &self.reads, &self.flows, budget)
    }
}

fn collect_local_sources<V: Copy + Ord>(
    start: V,
    reads: &BTreeMap<V, (u16, u32)>,
    flows: &BTreeMap<V, Vec<(V, u8)>>,
    budget: &mut Budget,
) -> Result<BTreeSet<(u16, u32, u8)>> {
    enum Frame<V> {
        Enter(V, u8),
        Exit(V),
    }

    let mut pending = vec![Frame::Enter(start, 0_u8)];
    let mut active_path = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut result = BTreeSet::new();
    while let Some(frame) = pending.pop() {
        match frame {
            Frame::Exit(value) => {
                active_path.remove(&value);
            }
            Frame::Enter(value, projection) => {
                budget.poll()?;
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                // Cut back-edges on the active DFS path so positive-weight cycles on the
                // operand stack terminate immediately instead of spinning to 255, while `seen`
                // keeps diamond phi chains strictly polynomial.
                if active_path.contains(&value) || !seen.insert((value, projection)) {
                    continue;
                }
                if let Some((slot, at)) = reads.get(&value) {
                    result.insert((*slot, *at, projection));
                    continue;
                }
                let Some(parents) = flows.get(&value) else {
                    continue;
                };
                if parents.is_empty() {
                    continue;
                }
                active_path.insert(value);
                pending.push(Frame::Exit(value));
                for (parent, peel) in parents {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    // An array has at most 255 dimensions. A cycle requiring more cannot describe
                    // a source reference-array type; it provides no additional load origin.
                    if let Some(projection) = projection.checked_add(*peel) {
                        pending.push(Frame::Enter(*parent, projection));
                    }
                }
            }
        }
    }
    Ok(result)
}

/// Solve copies and reference phis with a bounded work queue. Every incoming dependency is
/// retained: one unknown leaf blocks the result even when another predecessor has a useful
/// type. A cyclic component needs a real producer or null seed, so a rootless self-phi cannot
/// manufacture a declared type. This uses the immutable SSA; it reads no dependency Body.
pub(crate) fn reference_bounds(
    ssa: &SsaTable,
    operations: &Operations,
    has_receiver: bool,
    budget: &mut Budget,
) -> Result<ReferenceBounds> {
    let mut instructions = BTreeMap::new();
    for block in ssa.blocks() {
        for instruction in block.instructions() {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            instructions.insert((block.block().clone(), instruction.bci()), instruction);
        }
    }
    let mut phis = BTreeMap::new();
    for phi in ssa.phis() {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        phis.insert(phi.value(), phi);
    }
    let mut names = Vec::new();
    let mut name_indices = BTreeMap::new();
    let mut values = BTreeMap::<ValueId, BTreeSet<usize>>::new();
    let mut dependencies = BTreeMap::<ValueId, Vec<(ValueId, u8)>>::new();
    let mut reads = BTreeMap::new();
    let mut rooted = BTreeSet::new();
    let mut blocked = BTreeSet::new();
    for (id, value) in ssa.values_with_ids() {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if !matches!(value.ty(), Value::Ref(_) | Value::Null) {
            continue;
        }
        budget.charge(CountedBudgetDimension::IrItems, 1)?;
        values.insert(id, BTreeSet::new());
        let mut direct = None;
        let mut parents = Vec::new();
        let mut seed = false;
        if let Some(replaced) = value.replaced_by() {
            parents.push((replaced, 0));
        } else if let Some((name, _, class_operand)) =
            named_reference_type(value, operations, has_receiver)
        {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                (name.len() as u64).div_ceil(64),
            )?;
            let raw = jarde_reader::model::JvmBytes(name.to_vec());
            direct = if class_operand {
                crate::build::spell_class_operand(&raw)
            } else {
                raw.to_unicode()
                    .and_then(|name| crate::build::spell_reference(&name))
            };
            seed = direct.is_some();
        } else if matches!(value.ty(), Value::Null) {
            seed = true;
        } else {
            match value.def() {
                Definition::Phi { .. } => {
                    if let Some(phi) = phis.get(&id) {
                        for input in phi.inputs() {
                            budget.poll()?;
                            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                            parents.push((
                                match input {
                                    PhiInput::Value(value) => *value,
                                    PhiInput::Itself => id,
                                },
                                0,
                            ));
                        }
                    }
                }
                Definition::Instruction { block, bci } => {
                    if let Some(instruction) = instructions.get(&(block.clone(), *bci)) {
                        match operations.get(*bci) {
                            Some(Operation::Push(ConstantValue::String(_))) => {
                                direct = Some("java.lang.String".to_owned())
                            }
                            Some(Operation::Push(ConstantValue::Class { .. })) => {
                                direct = Some("java.lang.Class".to_owned())
                            }
                            Some(Operation::Load { slot }) => {
                                parents.extend(instruction.reads().iter().filter_map(
                                    |(read, value)| {
                                        (*read == Slot::Local(*slot)).then_some((*value, 0))
                                    },
                                ));
                            }
                            Some(Operation::Store { .. } | Operation::Duplicate) => {
                                if let [(Slot::Stack(_), value)] = instruction.reads() {
                                    parents.push((*value, 0));
                                }
                            }
                            Some(Operation::ArrayLoad | Operation::ArrayElementLoad { .. }) => {
                                // The lowest consumed stack depth is the array; the index is
                                // above it. A reference element peels one source array dimension.
                                if let Some((_, array)) = instruction
                                    .reads()
                                    .iter()
                                    .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
                                    .min_by_key(|(slot, _)| match slot {
                                        Slot::Stack(depth) => *depth,
                                        _ => unreachable!(),
                                    })
                                {
                                    parents.push((*array, 1));
                                }
                            }
                            Some(Operation::Field {
                                access: FieldAccess::Read,
                                descriptor,
                                ..
                            }) => {
                                direct = crate::source_proof::generic_call_reference_type_from_descriptor(&descriptor.0)
                                    .map(|ty| ty.spell().to_owned());
                            }
                            Some(Operation::Invoke(target)) => {
                                if let Ok(facts) = jarde_reader::classfile::descriptor_facts(
                                    &target.raw_descriptor().0,
                                    jarde_reader::classfile::DescriptorKind::Method,
                                ) {
                                    direct = facts
                                        .result()
                                        .and_then(crate::type_of_component)
                                        .filter(|ty| matches!(ty, crate::ast::Type::Reference(_)))
                                        .map(|ty| ty.spell().to_owned());
                                }
                            }
                            Some(Operation::CheckCast { ty }) => {
                                direct = crate::build::spell_class_operand(ty);
                            }
                            Some(Operation::NewArray {
                                element,
                                total_dimensions,
                                ..
                            }) => {
                                direct = Some(format!(
                                    "{}{}",
                                    element.spell(),
                                    "[]".repeat(usize::from(*total_dimensions))
                                ));
                            }
                            _ => {}
                        }
                        seed = direct.is_some();
                    }
                }
                Definition::Entry { .. } | Definition::Caught { .. } => {}
            }
        }
        if let Definition::Instruction { block, bci } = value.def() {
            if let Some(instruction) = instructions.get(&(block.clone(), *bci)) {
                match operations.get(*bci) {
                    Some(Operation::Load { slot }) => {
                        reads.insert(id, (*slot, *bci));
                        if parents.is_empty() {
                            parents.extend(instruction.reads().iter().filter_map(
                                |(read, value)| {
                                    (*read == Slot::Local(*slot)).then_some((*value, 0))
                                },
                            ));
                        }
                    }
                    Some(Operation::Store { .. } | Operation::Duplicate) if parents.is_empty() => {
                        if let [(Slot::Stack(_), source)] = instruction.reads() {
                            parents.push((*source, 0));
                        }
                    }
                    Some(Operation::ArrayLoad | Operation::ArrayElementLoad { .. })
                        if parents.is_empty() =>
                    {
                        if let Some((_, source)) = instruction
                            .reads()
                            .iter()
                            .filter(|(slot, _)| matches!(slot, Slot::Stack(_)))
                            .min_by_key(|(slot, _)| match slot {
                                Slot::Stack(depth) => *depth,
                                _ => unreachable!(),
                            })
                        {
                            parents.push((*source, 1));
                        }
                    }
                    _ => {}
                }
            }
        } else if let Definition::Phi { .. } = value.def()
            && parents.is_empty()
            && let Some(phi) = phis.get(&id)
        {
            for input in phi.inputs() {
                budget.poll()?;
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                parents.push((
                    match input {
                        PhiInput::Value(source) => *source,
                        PhiInput::Itself => id,
                    },
                    0,
                ));
            }
        }
        if let Definition::Instruction { block, bci } = value.def()
            && let Some(instruction) = instructions.get(&(block.clone(), *bci))
            && let Some((_, source)) = instruction
                .copies()
                .iter()
                .find(|(output, _)| *output == id)
        {
            parents.clear();
            parents.push((*source, 0));
        }
        // A verifier name on a copy or phi is a bound, not an additional producer. In particular
        // it cannot root an otherwise rootless cycle or turn a null/String copy into Object.
        let copy = matches!(value.def(), Definition::Instruction { bci, .. }
            if matches!(operations.get(*bci), Some(Operation::Load { .. } | Operation::Store { .. }
                | Operation::Duplicate | Operation::ArrayLoad | Operation::ArrayElementLoad { .. })));
        if copy || !parents.is_empty() || matches!(value.def(), Definition::Phi { .. }) {
            direct = None;
            seed = false;
        }
        if let Some(name) = direct {
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                (name.len() as u64).div_ceil(64),
            )?;
            let index = match name_indices.get(&name) {
                Some(index) => *index,
                None => {
                    budget.charge(CountedBudgetDimension::IrItems, 1)?;
                    let index = names.len();
                    names.push(name.clone());
                    name_indices.insert(name, index);
                    index
                }
            };
            budget.charge(CountedBudgetDimension::IrItems, 1)?;
            values
                .get_mut(&id)
                .expect("reference node exists")
                .insert(index);
        }
        if seed {
            rooted.insert(id);
        }
        if !parents.is_empty() {
            dependencies.insert(id, parents);
        } else if !seed {
            blocked.insert(id);
        }
    }
    let mut readers = BTreeMap::<ValueId, BTreeSet<(ValueId, u8)>>::new();
    for (value, parents) in &dependencies {
        for (parent, projection) in parents {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            if !values.contains_key(parent) {
                blocked.insert(*value);
            }
            budget.charge(CountedBudgetDimension::IrEdges, 1)?;
            readers
                .entry(*parent)
                .or_default()
                .insert((*value, *projection));
        }
    }
    let mut queue: VecDeque<_> = values.keys().copied().collect();
    let mut queued: BTreeSet<_> = values.keys().copied().collect();
    while let Some(value) = queue.pop_front() {
        queued.remove(&value);
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let source = &values[&value];
        budget.charge(CountedBudgetDimension::AnalysisSteps, source.len() as u64)?;
        let source = source.clone();
        for (reader, projection) in readers.get(&value).into_iter().flatten() {
            budget.poll()?;
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            let mut changed = false;
            if rooted.contains(&value) {
                changed |= rooted.insert(*reader);
            }
            if blocked.contains(&value) {
                changed |= blocked.insert(*reader);
            }
            for index in &source {
                budget.poll()?;
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                let index = if *projection == 0 {
                    *index
                } else {
                    let Some(component) = names[*index].strip_suffix("[]") else {
                        changed |= blocked.insert(*reader);
                        continue;
                    };
                    if matches!(
                        component,
                        "boolean" | "byte" | "short" | "char" | "int" | "long" | "float" | "double"
                    ) {
                        changed |= blocked.insert(*reader);
                        continue;
                    }
                    budget.charge(
                        CountedBudgetDimension::AnalysisSteps,
                        (component.len() as u64).div_ceil(64),
                    )?;
                    let component = component.to_owned();
                    match name_indices.get(&component) {
                        Some(index) => *index,
                        None => {
                            budget.charge(CountedBudgetDimension::IrItems, 1)?;
                            let index = names.len();
                            names.push(component.clone());
                            name_indices.insert(component, index);
                            index
                        }
                    }
                };
                let target = values
                    .get_mut(reader)
                    .expect("dependency reader is a reference node");
                if !target.contains(&index) {
                    budget.charge(CountedBudgetDimension::IrItems, 1)?;
                    target.insert(index);
                    changed = true;
                }
            }
            if changed && queued.insert(*reader) {
                queue.push_back(*reader);
            }
        }
    }
    values.retain(|value, _| rooted.contains(value) && !blocked.contains(value));
    Ok(ReferenceBounds {
        names,
        values,
        reads,
        flows: dependencies,
    })
}

/// Shared source-side consumption of the relation established for this exact physical use.
/// The proved relation at the exact site decides before any static row: a matched negative
/// refuses decisively, a matched positive carries the answer, and only a site no relation
/// states falls back to the structural head and the release-8 canonical rows. The previous
/// order — canonical rows first — answered a table-covered pair before its own relation was
/// read, so a snapshot-shadowed platform name, an uncertain loader chain or a non-8 release
/// kept a cast the environment's own header walk refuses (F2's five production-reachable
/// forms; the N3 adjudication orders the facts by strength).
pub(crate) fn reference_assignable(
    java_release: u16,
    source: &str,
    target: &str,
    bci: u32,
    relations: &[crate::report::ReferenceRelationInput],
) -> bool {
    let mut stated = false;
    for proof in relations
        .iter()
        .filter(|proof| proof.bci == bci && proof.source == source && proof.target == target)
    {
        if !proof.relation.is_assignable(java_release) {
            return false;
        }
        stated = true;
    }
    if stated {
        return true;
    }
    structurally_assignable(source, target)
        || (java_release == 8 && canonical_platform_rows(source, target))
}

/// The initializer element's own contract: the closed structural facts, then the proved
/// relations at this exact store BCI — and **no** canonical platform floor. A platform table
/// alone is not an initializer proof (pinned by `build.rs`'s
/// `initializer_reference_widening_reuses_scalar_and_equal_rank_array_facts`): the
/// invocation-argument floor admits hierarchy rows the snapshot header never proved for this
/// store, while an initializer element may widen only where Java's own shape says so or where
/// the header walk proved this exact pair at this exact store.
pub(crate) fn initializer_reference_assignable(
    java_release: u16,
    source: &str,
    target: &str,
    bci: u32,
    relations: &[crate::report::ReferenceRelationInput],
) -> bool {
    if structurally_assignable(source, target) {
        return true;
    }
    proved_reference_relations(java_release, source, target, bci, relations)
}

/// The structural head both floors share: identity, the common supertype of every reference,
/// and Java's closed array-shape rules.
fn structurally_assignable(source: &str, target: &str) -> bool {
    source == target || target == "java.lang.Object" || array_reference_widens(source, target)
}

/// The proved-relations walk both floors share: relations matching this exact site decide — a
/// non-assignable relation at the site refuses decisively, a proved one carries the answer.
fn proved_reference_relations(
    java_release: u16,
    source: &str,
    target: &str,
    bci: u32,
    relations: &[crate::report::ReferenceRelationInput],
) -> bool {
    let mut proved = false;
    for proof in relations
        .iter()
        .filter(|proof| proof.bci == bci && proof.source == source && proof.target == target)
    {
        if !proof.relation.is_assignable(java_release) {
            return false;
        }
        proved = true;
    }
    proved
}

/// The transcribed release-8 platform rows the engine states as its own canonical hierarchy:
/// the `java.util` collection tree, the `java.lang` Throwable tree, and the platform interface
/// and array families. Every row is receipted under `openspec/evidence/java-syntax-2026-10-05/`
/// (the `widening-row-sources` javap transcription of Corretto 1.8.0_432 `rt.jar`) and pinned by
/// the `build.rs` unit tests; no release other than 8 has a receipt, so every caller of this
/// fold passes `8` — a caller with a live release context gates on it.
fn canonical_platform_rows(source: &str, target: &str) -> bool {
    release_reference_argument_widens(8, source, target)
        || java_lang_throwable_widens(source, target)
        || platform_interface_argument_widens(8, source, target)
        || platform_array_argument_widens(8, source, target)
}

pub(crate) fn reference_intrinsically_assignable(source: &str, target: &str) -> bool {
    if structurally_assignable(source, target) {
        return true;
    }
    // The canonical platform rows are the rest of the intrinsic floor. A caller without a
    // release context — the local declaration planner's write-compatibility closure — admits
    // exactly the transcribed hierarchy this engine states, releaseless by construction: the
    // planner's candidate domains are frame/descriptor facts the class file itself carries,
    // not an environment answer a release could contradict.
    canonical_platform_rows(source, target)
}

/// Whether one presented array type can be widened to a proven array type or array supertype using
/// only Java's closed array component rules. Class and interface inheritance is deliberately not
/// consulted here.
///
/// Both names are Java spellings read from existing type facts; this helper only peels their array
/// suffixes. A descriptor can contain at most 255 array dimensions, which bounds the component
/// walk.
pub(crate) fn array_reference_widens(presented: &str, required: &str) -> bool {
    const MAX_ARRAY_DIMENSIONS: usize = 255;

    fn array_parts(name: &str) -> Option<(&str, usize)> {
        let mut base = name;
        let mut dimensions = 0usize;
        while let Some(component) = base.strip_suffix("[]") {
            dimensions += 1;
            if dimensions > MAX_ARRAY_DIMENSIONS {
                return None;
            }
            base = component;
        }
        if dimensions == 0 || base.is_empty() || base == "void" {
            return None;
        }
        Some((base, dimensions))
    }

    fn primitive(name: &str) -> bool {
        matches!(
            name,
            "boolean" | "byte" | "char" | "short" | "int" | "long" | "float" | "double"
        )
    }

    let Some((presented_base, mut presented_dimensions)) = array_parts(presented) else {
        return false;
    };
    let (required_base, mut required_dimensions) = match array_parts(required) {
        Some((base, dimensions)) => (base, dimensions),
        // Every array type implements these two marker interfaces. A class component with one of
        // these names is not enough evidence: the marker shortcut applies only to an array value.
        None if matches!(required, "java.lang.Cloneable" | "java.io.Serializable") => {
            return true;
        }
        None => return false,
    };

    loop {
        // The current outer arrays have been reduced to their component types. An array component
        // is a reference even when its own element type is primitive (`int[]` is an Object).
        let presented_component_is_array = presented_dimensions > 1;
        let required_component_is_array = required_dimensions > 1;
        let presented_component_is_reference =
            presented_component_is_array || !primitive(presented_base);

        if !required_component_is_array
            && required_base == "java.lang.Object"
            && presented_component_is_reference
        {
            return true;
        }

        if !required_component_is_array
            && matches!(
                required_base,
                "java.lang.Cloneable" | "java.io.Serializable"
            )
            && presented_component_is_array
        {
            return true;
        }

        if presented_component_is_array && required_component_is_array {
            presented_dimensions -= 1;
            required_dimensions -= 1;
            continue;
        }

        if !presented_component_is_array && !required_component_is_array {
            // Primitive components are invariant; reference components are admitted only when
            // identical here. The Object and marker cases above are the sole widenings proved by
            // array shape.
            return presented_base == required_base;
        }

        // An array component cannot become an arbitrary class/interface component, and an
        // arbitrary class/interface component cannot become an array component.
        return false;
    }
}

/// The array position of the platform tables above: whether one presented **array** type can be
/// widened to a required array type whose deepest reference components are a pair one of those
/// closed tables proves. `String[]` at a `CharSequence[]` position is the shape
/// `String.join(CharSequence, CharSequence...)` writes for a `String[]` argument, and
/// `String[][]` at a `CharSequence[][]` position is the same relation one rank deeper.
///
/// The array shapes must agree rank for rank — a primitive component never stands in for a
/// reference one, and an array component never meets a class component — exactly as
/// [`array_reference_widens`] states them; this predicate then states no fact of its own, it only
/// asks these tables the scalar positions ask. The two channels that answered arrays before this
/// change are deliberately **not** consulted here: [`release_reference_argument_widens`] and
/// [`java_lang_throwable_widens`] keep the array answer they always stated, so an
/// `IllegalStateException[]` argument at a `Throwable[]` position stays refused exactly as before.
// The invocation-argument floor reads these transcribed release-8 rows: a site no proved
// relation states is answered from the canonical rows alone, and the `build.rs` unit tests keep
// pinning every row (evidence receipts under `openspec/evidence/java-syntax-2026-10-05/`).
pub(crate) fn platform_array_argument_widens(
    java_release: u16,
    presented: &str,
    required: &str,
) -> bool {
    const MAX_ARRAY_DIMENSIONS: usize = 255;

    let mut presented = presented;
    let mut required = required;
    for _ in 0..MAX_ARRAY_DIMENSIONS {
        let (Some(presented_component), Some(required_component)) =
            (presented.strip_suffix("[]"), required.strip_suffix("[]"))
        else {
            return false;
        };
        if presented_component.is_empty() || required_component.is_empty() {
            return false;
        }
        let presented_is_array = presented_component.ends_with("[]");
        let required_is_array = required_component.ends_with("[]");
        if presented_is_array != required_is_array {
            return false;
        }
        if !presented_is_array {
            return platform_interface_argument_widens(
                java_release,
                presented_component,
                required_component,
            );
        }
        presented = presented_component;
        required = required_component;
    }
    false
}

/// The Java 8 `java.util` collection hierarchy one invocation argument may cross, stated as the
/// fixed direct edges of the release-8 tree, plus the two `java.io` reader edges the three-layer
/// stream-construction chain states. A class row is a javadoc `extends` (one superclass) or
/// `implements` (one interface) relation of that class; an interface row is a javadoc `extends`
/// relation of that interface. The walk follows the rows to their roots, so the answer is exactly
/// the ancestors this closed set reaches — `List -> Collection -> Iterable`, `TreeSet ->
/// NavigableSet -> SortedSet -> Set -> Collection`, and the like — and nothing outside the
/// enumerated `java.util` collection types (`java.util.concurrent`, the `Collections`/`Arrays`
/// factories, `EnumSet`/`IdentityHashMap`/`PriorityQueue` and the non-collection `java.util` types
/// such as `Dictionary`/`Date`, plus every user class), and nothing outside the two `java.io`
/// edges' own ancestors, widens until a resolution-environment hierarchy proof exists. The same
/// channel already states the `java.lang` Throwable tree ([`java_lang_throwable_widens`]); this is
/// its `java.util` counterpart.
///
/// The two `java.io` rows are the third layer of the wrapped-stream construction: a
/// `BufferedReader` over an `InputStreamReader` over a `FileInputStream` presents each inner
/// stream at the next constructor's own parameter type. Both rows are `javap` transcriptions of
/// the release-8 library (`InputStreamReader`'s constructor is `(java.io.InputStream,
/// java.lang.String)` and `BufferedReader`'s is `(java.io.Reader)`, and each class's own header
/// names the direct superclass the row states); the transcription and its self-check live in
/// `openspec/evidence/java-syntax-2026-10-05/widening-row-sources/`. The set stays closed: a
/// presented type widens exactly to the ancestors these declared edges reach, and no other
/// `java.io` type states an edge here, so `java.io.FileReader` (a subclass of `InputStreamReader`)
/// and every other reader stay refused until their own row is transcribed.
pub(crate) fn release_reference_argument_widens(
    java_release: u16,
    presented: &str,
    required: &str,
) -> bool {
    // One row per documented direct `extends`/`implements` of the release-8 `java.util` collection
    // tree. A row's two names are the javadoc's own declaration of that type.
    const DIRECT_EDGES: &[(&str, &str)] = &[
        // The `Abstract*` skeletons the concrete classes are built on.
        ("java.util.AbstractCollection", "java.util.Collection"),
        ("java.util.AbstractList", "java.util.AbstractCollection"),
        ("java.util.AbstractList", "java.util.List"),
        ("java.util.AbstractSequentialList", "java.util.AbstractList"),
        ("java.util.AbstractSet", "java.util.AbstractCollection"),
        ("java.util.AbstractSet", "java.util.Set"),
        ("java.util.AbstractMap", "java.util.Map"),
        // The `List` implementations.
        ("java.util.ArrayList", "java.util.AbstractList"),
        ("java.util.ArrayList", "java.util.List"),
        ("java.util.LinkedList", "java.util.AbstractSequentialList"),
        ("java.util.LinkedList", "java.util.List"),
        ("java.util.LinkedList", "java.util.Deque"),
        ("java.util.Vector", "java.util.AbstractList"),
        ("java.util.Vector", "java.util.List"),
        ("java.util.Stack", "java.util.Vector"),
        // The `Set` implementations.
        ("java.util.HashSet", "java.util.AbstractSet"),
        ("java.util.HashSet", "java.util.Set"),
        ("java.util.LinkedHashSet", "java.util.HashSet"),
        ("java.util.LinkedHashSet", "java.util.Set"),
        ("java.util.TreeSet", "java.util.AbstractSet"),
        ("java.util.TreeSet", "java.util.NavigableSet"),
        // The `Map` implementations. `Hashtable`'s other javadoc parent is `java.util.Dictionary`,
        // which is not a collection type: no row states it, so a `Dictionary` slot stays refused.
        ("java.util.HashMap", "java.util.AbstractMap"),
        ("java.util.HashMap", "java.util.Map"),
        ("java.util.LinkedHashMap", "java.util.HashMap"),
        ("java.util.LinkedHashMap", "java.util.Map"),
        ("java.util.Hashtable", "java.util.Map"),
        ("java.util.Properties", "java.util.Hashtable"),
        ("java.util.TreeMap", "java.util.AbstractMap"),
        ("java.util.TreeMap", "java.util.NavigableMap"),
        // The `Deque` implementation and its skeleton.
        ("java.util.ArrayDeque", "java.util.AbstractCollection"),
        ("java.util.ArrayDeque", "java.util.Deque"),
        // The interface chain itself, down to the `Iterable` root.
        ("java.util.Collection", "java.lang.Iterable"),
        ("java.util.List", "java.util.Collection"),
        ("java.util.Queue", "java.util.Collection"),
        ("java.util.Deque", "java.util.Queue"),
        ("java.util.Set", "java.util.Collection"),
        ("java.util.SortedSet", "java.util.Set"),
        ("java.util.NavigableSet", "java.util.SortedSet"),
        ("java.util.SortedMap", "java.util.Map"),
        ("java.util.NavigableMap", "java.util.SortedMap"),
        // The two `java.io` edges of the three-layer stream chain: `FileInputStream` at
        // `InputStreamReader(InputStream, String)` and `InputStreamReader` at
        // `BufferedReader(Reader)`. Each is the class's own `extends` clause (javap,
        // release 8), transcribed with its header in the widening-row-sources protocol file.
        ("java.io.FileInputStream", "java.io.InputStream"),
        ("java.io.InputStreamReader", "java.io.Reader"),
    ];
    // The rows are one acyclic superclass/interface graph, so the walk from the presented type
    // reaches every ancestor the table proves; the step cap only bounds a corrupted table the same
    // way the array walk bounds a corrupted rank, and each parent is compared as it is appended, so
    // the answer is the widening relation alone — a presented type equal to the required one is the
    // dispatch's same-name answer, never this table's.
    if java_release != 8 {
        return false;
    }
    let mut frontier: Vec<&str> = vec![presented];
    for _ in 0..DIRECT_EDGES.len() {
        let mut next: Vec<&str> = Vec::new();
        for current in &frontier {
            for (child, parent) in DIRECT_EDGES {
                if child == current {
                    if *parent == required {
                        return true;
                    }
                    next.push(parent);
                }
            }
        }
        if next.is_empty() {
            return false;
        }
        frontier = next;
    }
    false
}

/// The JDK 8 `java.lang` Throwable family one invocation argument may cross. The JVM verifier
/// already admitted the argument's value to the invoked descriptor's parameter, so an exception
/// value a `Throwable` slot receives (a wrap-and-rethrow's cause, a forwarding method's caught
/// exception) cannot fail the widening on either side — the relation is the platform's own fixed
/// class hierarchy, the same closed knowledge [`release_reference_argument_widens`] states for
/// its one pair. Every row is one direct superclass edge of the release-8 `java.lang` tree, kept
/// spelled out for review; the walk admits exactly the ancestors these rows reach, and nothing
/// outside `java.lang` (the `java.io`, `java.util` and user subclasses of the same family state
/// no row here) widens until a resolution-environment hierarchy proof exists.
// The invocation-argument floor reads these transcribed release-8 rows: a site no proved
// relation states is answered from the canonical rows alone, and the `build.rs` unit tests keep
// pinning every row (evidence receipts under `openspec/evidence/java-syntax-2026-10-05/`).
pub(crate) fn java_lang_throwable_widens(presented: &str, required: &str) -> bool {
    // (class, direct superclass), one row per documented `extends` of the JDK 8 java.lang
    // Throwable tree. A row's two names are the javadoc's own declaration of that class.
    const DIRECT_EDGES: &[(&str, &str)] = &[
        // The two roots of the checked and unchecked halves.
        ("java.lang.Exception", "java.lang.Throwable"),
        ("java.lang.Error", "java.lang.Throwable"),
        // The unchecked half under RuntimeException.
        ("java.lang.RuntimeException", "java.lang.Exception"),
        (
            "java.lang.IllegalStateException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.IllegalArgumentException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.NullPointerException",
            "java.lang.RuntimeException",
        ),
        ("java.lang.ClassCastException", "java.lang.RuntimeException"),
        (
            "java.lang.ArrayStoreException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.ArithmeticException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.IndexOutOfBoundsException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.NegativeArraySizeException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.IllegalMonitorStateException",
            "java.lang.RuntimeException",
        ),
        ("java.lang.SecurityException", "java.lang.RuntimeException"),
        (
            "java.lang.UnsupportedOperationException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.TypeNotPresentException",
            "java.lang.RuntimeException",
        ),
        (
            "java.lang.EnumConstantNotPresentException",
            "java.lang.RuntimeException",
        ),
        // The checked half under Exception.
        (
            "java.lang.CloneNotSupportedException",
            "java.lang.Exception",
        ),
        ("java.lang.InterruptedException", "java.lang.Exception"),
        (
            "java.lang.ReflectiveOperationException",
            "java.lang.Exception",
        ),
        (
            "java.lang.ClassNotFoundException",
            "java.lang.ReflectiveOperationException",
        ),
        // The two documented IllegalArgumentException subclasses.
        (
            "java.lang.NumberFormatException",
            "java.lang.IllegalArgumentException",
        ),
        (
            "java.lang.IllegalThreadStateException",
            "java.lang.IllegalArgumentException",
        ),
        // The two documented IndexOutOfBoundsException subclasses.
        (
            "java.lang.ArrayIndexOutOfBoundsException",
            "java.lang.IndexOutOfBoundsException",
        ),
        (
            "java.lang.StringIndexOutOfBoundsException",
            "java.lang.IndexOutOfBoundsException",
        ),
        // The Error tree: the roots of its three branches, then each branch's own subclasses.
        ("java.lang.ThreadDeath", "java.lang.Error"),
        ("java.lang.AssertionError", "java.lang.Error"),
        ("java.lang.LinkageError", "java.lang.Error"),
        ("java.lang.VirtualMachineError", "java.lang.Error"),
        ("java.lang.ClassCircularityError", "java.lang.LinkageError"),
        ("java.lang.ClassFormatError", "java.lang.LinkageError"),
        (
            "java.lang.ExceptionInInitializerError",
            "java.lang.LinkageError",
        ),
        ("java.lang.NoClassDefFoundError", "java.lang.LinkageError"),
        ("java.lang.UnsatisfiedLinkError", "java.lang.LinkageError"),
        ("java.lang.VerifyError", "java.lang.LinkageError"),
        ("java.lang.BootstrapMethodError", "java.lang.LinkageError"),
        (
            "java.lang.IncompatibleClassChangeError",
            "java.lang.LinkageError",
        ),
        (
            "java.lang.AbstractMethodError",
            "java.lang.IncompatibleClassChangeError",
        ),
        (
            "java.lang.IllegalAccessError",
            "java.lang.IncompatibleClassChangeError",
        ),
        (
            "java.lang.InstantiationError",
            "java.lang.IncompatibleClassChangeError",
        ),
        (
            "java.lang.NoSuchFieldError",
            "java.lang.IncompatibleClassChangeError",
        ),
        (
            "java.lang.NoSuchMethodError",
            "java.lang.IncompatibleClassChangeError",
        ),
        ("java.lang.InternalError", "java.lang.VirtualMachineError"),
        (
            "java.lang.OutOfMemoryError",
            "java.lang.VirtualMachineError",
        ),
        (
            "java.lang.StackOverflowError",
            "java.lang.VirtualMachineError",
        ),
        ("java.lang.UnknownError", "java.lang.VirtualMachineError"),
    ];
    // The rows are one acyclic superclass chain, so the walk from the presented class reaches
    // every ancestor the table proves; the step cap only bounds a corrupted table the same way
    // the array walk bounds a corrupted rank. The parent is compared after each step, so the
    // answer is the widening relation alone: a presented type equal to the required one is the
    // dispatch's same-name answer, never this table's.
    let mut current = presented;
    for _ in 0..DIRECT_EDGES.len() {
        let Some((_, parent)) = DIRECT_EDGES.iter().find(|(child, _)| *child == current) else {
            return false;
        };
        current = parent;
        if current == required {
            return true;
        }
    }
    false
}

/// The release-8 implementer sets and superclasses of the platform types the two tables above do
/// not state: the `java.lang` interfaces `CharSequence` and `Comparable`, the `java.lang.Number`
/// superclass of the six boxed numeric classes, `java.io.Serializable`, and the enum family's own
/// `java.util.EnumSet` collection type.
///
/// The JVM verifier already admitted the argument's value to the invoked descriptor's parameter,
/// so a value one of these rows names cannot fail the widening: every row is the platform's own
/// fixed relation between two names the JDK ships, stated exactly as the release-8 javadoc
/// declares it — a class row is the implementer's own declaration of that interface, or the
/// superclass whose declaration carries it — and a pair no row states does not widen. The answer is
/// therefore the same closed knowledge [`release_reference_argument_widens`] states for its
/// `java.util` tree and [`java_lang_throwable_widens`] for its `java.lang` Throwable family, and a
/// caller renders a hit exactly as it renders theirs.
///
/// An enum constant's value needs no row here: the enum class is a class of the analyzed snapshot,
/// and its own class-file header names `java.lang.Enum`, which the snapshot hierarchy proof already
/// states. Only the platform type a snapshot does not hold is tabled.
///
/// Two further families are stated the same way, both transcribed from the same release-8 `rt.jar`
/// (`openspec/evidence/java-syntax-2026-10-05/widening-row-sources/`, the 2026-10-06 rows): the
/// `java.time` Temporal family (its seven named types, each under `java.time.temporal.Temporal` and
/// `java.time.temporal.TemporalAccessor` — the second read through the first's own header, the
/// chain the `TEMPORAL_FAMILY` row note spells out) and `java.util.concurrent.CompletableFuture`'s
/// two interfaces. Their rows, their gate and the render are this function's, so a `LocalDateTime`
/// at a `TemporalAccessor` slot and a `CompletableFuture` at a `CompletionStage` slot are answered
/// exactly as a `String` at a `CharSequence` slot is.
///
/// The boxed-number family the 2026-10-07 slice states is the `java.lang.Number` edge of the same
/// six names the `COMPARABLE` and `SERIALIZABLE` tables already carry, transcribed from the same
/// release-8 `rt.jar` (the six headers' own `extends java.lang.Number` clause, the lines
/// `openspec/evidence/java-syntax-2026-10-05/widening-row-sources/javap-headers.txt` already
/// holds). The release-8 direct-child check
/// (`openspec/changes/recover-boxed-number-widening/results/probe/number-universe.out`) found
/// exactly those six direct `java.lang` subclasses, with no intermediate `java.lang` class. This
/// table additionally carries the separately verified `BigDecimal -> Number` header edge from
/// `release8-header-root-v1.json`. `BigInteger` and the `java.util.concurrent.atomic` subclasses
/// state no row; a pair no row states keeps its refusal.
// The invocation-argument floor reads these transcribed release-8 rows: a site no proved
// relation states is answered from the canonical rows alone, and the `build.rs` unit tests keep
// pinning every row (evidence receipts under `openspec/evidence/java-syntax-2026-10-05/`).
pub(crate) fn platform_interface_argument_widens(
    java_release: u16,
    presented: &str,
    required: &str,
) -> bool {
    // `java.lang.CharSequence`'s implementers: `String`, `StringBuffer` and `StringBuilder`
    // declare the interface in their own headers, and so does `java.nio.CharBuffer`. The closed
    // four rows are the release-8 javadoc's set this change pins; the same javadoc's implementer
    // list also names `javax.swing.text.Segment`, which states no row here, so that pair keeps its
    // refusal rather than widening from memory.
    const CHAR_SEQUENCE: &[(&str, &str)] = &[
        ("java.lang.String", "java.lang.CharSequence"),
        ("java.lang.StringBuffer", "java.lang.CharSequence"),
        ("java.lang.StringBuilder", "java.lang.CharSequence"),
        ("java.nio.CharBuffer", "java.lang.CharSequence"),
    ];
    // `java.lang.Comparable`'s `java.lang` implementers: `String` and the eight boxed types, each
    // of which declares `Comparable<itself>` in its own header. The `java.math` and other JDK
    // implementers state no row (this table is the `java.lang` set).
    const COMPARABLE: &[(&str, &str)] = &[
        ("java.lang.String", "java.lang.Comparable"),
        ("java.lang.Byte", "java.lang.Comparable"),
        ("java.lang.Short", "java.lang.Comparable"),
        ("java.lang.Integer", "java.lang.Comparable"),
        ("java.lang.Long", "java.lang.Comparable"),
        ("java.lang.Float", "java.lang.Comparable"),
        ("java.lang.Double", "java.lang.Comparable"),
        ("java.lang.Character", "java.lang.Comparable"),
        ("java.lang.Boolean", "java.lang.Comparable"),
    ];
    // `java.io.Serializable`'s `java.lang` implementers of the same nine names: `String`,
    // `Character` and `Boolean` declare the interface in their own headers, and the six `Number`
    // subclasses reach it through the `java.lang.Number` header that declares it — the javadoc's
    // own implemented-interface list, read the way this file's java.util table reads
    // `Properties -> java.util.Map` off `Hashtable`.
    const SERIALIZABLE: &[(&str, &str)] = &[
        ("java.lang.String", "java.io.Serializable"),
        ("java.lang.Byte", "java.io.Serializable"),
        ("java.lang.Short", "java.io.Serializable"),
        ("java.lang.Integer", "java.io.Serializable"),
        ("java.lang.Long", "java.io.Serializable"),
        ("java.lang.Float", "java.io.Serializable"),
        ("java.lang.Double", "java.io.Serializable"),
        ("java.lang.Character", "java.io.Serializable"),
        ("java.lang.Boolean", "java.io.Serializable"),
    ];
    // `java.lang.Number`'s direct children pinned here: the six boxed numbers and BigDecimal. The
    // six boxed headers and the Corretto 8 `java.math.BigDecimal` header each state
    // `extends java.lang.Number`; the latter is pinned by
    // `openspec/changes/recover-bigdecimal-number-widening/results/release8-header-root-v1.json`
    // (rt.jar SHA-256 `b27515a608ee447566b688e2bbb2257b1f0d8eceb96c307b87eb28d90a6630f4`).
    // BigInteger and the `java.util.concurrent.atomic` family remain outside this closed set.
    const NUMBER_FAMILY: &[(&str, &str)] = &[
        ("java.lang.Byte", "java.lang.Number"),
        ("java.lang.Short", "java.lang.Number"),
        ("java.lang.Integer", "java.lang.Number"),
        ("java.lang.Long", "java.lang.Number"),
        ("java.lang.Float", "java.lang.Number"),
        ("java.lang.Double", "java.lang.Number"),
        ("java.math.BigDecimal", "java.lang.Number"),
    ];
    // The enum family's collection type: `java.util.EnumSet` extends `java.util.AbstractSet`, and
    // the javadoc's implemented-interface list reaches `Set`, `Collection` and `Iterable` — the
    // rows the `EnumSet.retainAll(Collection)` argument position of an `EnumSet` parameter needs.
    // `EnumSet`'s `Cloneable`/`Serializable` relations state no row: the collection positions are
    // the ones the enum change pins.
    const ENUM_FAMILY: &[(&str, &str)] = &[
        ("java.util.EnumSet", "java.util.AbstractSet"),
        ("java.util.EnumSet", "java.util.Set"),
        ("java.util.EnumSet", "java.util.Collection"),
        ("java.util.EnumSet", "java.lang.Iterable"),
    ];
    // The `java.time` Temporal family: every one of the seven names declares
    // `java.time.temporal.Temporal` in its own header, and the `TemporalAccessor` row of each name
    // is that interface's own declaration (`java.time.temporal.Temporal extends
    // java.time.temporal.TemporalAccessor`) — the javadoc-style read of an implemented-interface
    // list through the header that carries it, the way this file's java.util table reads
    // `Properties -> java.util.Map` off `Hashtable`. The chain is the same for all seven:
    //
    //   java.time.<name> --implements--> java.time.temporal.Temporal
    //                    --extends-->    java.time.temporal.TemporalAccessor
    //
    // The closed fourteen rows are the ones the change pins after the header check: the MVP's
    // `LocalDateTime`/`LocalDate`/`LocalTime` and the four the proposal admits (`Instant`,
    // `ZonedDateTime`, `OffsetDateTime`, `OffsetTime`). The interface family's other platform
    // implementers (`java.time.chrono.*`, the adjuster types) state no row here.
    const TEMPORAL_FAMILY: &[(&str, &str)] = &[
        ("java.time.LocalDateTime", "java.time.temporal.Temporal"),
        (
            "java.time.LocalDateTime",
            "java.time.temporal.TemporalAccessor",
        ),
        ("java.time.LocalDate", "java.time.temporal.Temporal"),
        ("java.time.LocalDate", "java.time.temporal.TemporalAccessor"),
        ("java.time.LocalTime", "java.time.temporal.Temporal"),
        ("java.time.LocalTime", "java.time.temporal.TemporalAccessor"),
        ("java.time.Instant", "java.time.temporal.Temporal"),
        ("java.time.Instant", "java.time.temporal.TemporalAccessor"),
        ("java.time.ZonedDateTime", "java.time.temporal.Temporal"),
        (
            "java.time.ZonedDateTime",
            "java.time.temporal.TemporalAccessor",
        ),
        ("java.time.OffsetDateTime", "java.time.temporal.Temporal"),
        (
            "java.time.OffsetDateTime",
            "java.time.temporal.TemporalAccessor",
        ),
        ("java.time.OffsetTime", "java.time.temporal.Temporal"),
        (
            "java.time.OffsetTime",
            "java.time.temporal.TemporalAccessor",
        ),
    ];
    // The batch-2 rows the CompletableFuture patrol registered: one header line declares both
    // interfaces (`CompletableFuture<T> implements Future<T>, CompletionStage<T>`), so both are
    // stated and the rest of the `java.util.concurrent` tree is not.
    const COMPLETABLE_FUTURE: &[(&str, &str)] = &[
        (
            "java.util.concurrent.CompletableFuture",
            "java.util.concurrent.CompletionStage",
        ),
        (
            "java.util.concurrent.CompletableFuture",
            "java.util.concurrent.Future",
        ),
    ];
    // Every row is a release-8 javadoc relation, so the gate the java.util table states for its own
    // rows applies here too: another release's platform facts are not this table's.
    if java_release != 8 {
        return false;
    }
    [
        CHAR_SEQUENCE,
        COMPARABLE,
        SERIALIZABLE,
        NUMBER_FAMILY,
        ENUM_FAMILY,
        TEMPORAL_FAMILY,
        COMPLETABLE_FUTURE,
    ]
    .iter()
    .any(|rows| rows.contains(&(presented, required)))
}

// Direct parent facts from Corretto 8 rt.jar, SHA256
// b27515a608ee447566b688e2bbb2257b1f0d8eceb96c307b87eb28d90a6630f4.
// Source/header pins: results/s2a-variable-legalization-v1/platform-parents-v1.
// Each node is consulted only after the environment establishes clean absence.
const JAVA8_DIRECT_PARENTS: &[(&str, &[&str])] = &[
    (
        "java/io/BufferedInputStream",
        &["java/io/FilterInputStream"],
    ),
    (
        "java/io/BufferedOutputStream",
        &["java/io/FilterOutputStream"],
    ),
    ("java/io/BufferedReader", &["java/io/Reader"]),
    ("java/io/BufferedWriter", &["java/io/Writer"]),
    ("java/io/ByteArrayInputStream", &["java/io/InputStream"]),
    ("java/io/ByteArrayOutputStream", &["java/io/OutputStream"]),
    ("java/io/CharArrayReader", &["java/io/Reader"]),
    ("java/io/CharArrayWriter", &["java/io/Writer"]),
    ("java/io/CharConversionException", &["java/io/IOException"]),
    (
        "java/io/Closeable",
        &["java/lang/Object", "java/lang/AutoCloseable"],
    ),
    ("java/io/DataInput", &["java/lang/Object"]),
    (
        "java/io/DataInputStream",
        &["java/io/FilterInputStream", "java/io/DataInput"],
    ),
    ("java/io/DataOutput", &["java/lang/Object"]),
    (
        "java/io/DataOutputStream",
        &["java/io/FilterOutputStream", "java/io/DataOutput"],
    ),
    ("java/io/EOFException", &["java/io/IOException"]),
    (
        "java/io/Externalizable",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/io/File",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
        ],
    ),
    ("java/io/FileInputStream", &["java/io/InputStream"]),
    ("java/io/FileNotFoundException", &["java/io/IOException"]),
    ("java/io/FileOutputStream", &["java/io/OutputStream"]),
    ("java/io/FileReader", &["java/io/InputStreamReader"]),
    ("java/io/FileWriter", &["java/io/OutputStreamWriter"]),
    ("java/io/FilterInputStream", &["java/io/InputStream"]),
    ("java/io/FilterOutputStream", &["java/io/OutputStream"]),
    ("java/io/FilterReader", &["java/io/Reader"]),
    ("java/io/FilterWriter", &["java/io/Writer"]),
    ("java/io/Flushable", &["java/lang/Object"]),
    ("java/io/IOError", &["java/lang/Error"]),
    ("java/io/IOException", &["java/lang/Exception"]),
    (
        "java/io/InputStream",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    ("java/io/InputStreamReader", &["java/io/Reader"]),
    ("java/io/InterruptedIOException", &["java/io/IOException"]),
    (
        "java/io/InvalidClassException",
        &["java/io/ObjectStreamException"],
    ),
    (
        "java/io/InvalidObjectException",
        &["java/io/ObjectStreamException"],
    ),
    ("java/io/LineNumberReader", &["java/io/BufferedReader"]),
    (
        "java/io/NotSerializableException",
        &["java/io/ObjectStreamException"],
    ),
    (
        "java/io/ObjectInput",
        &[
            "java/lang/Object",
            "java/io/DataInput",
            "java/lang/AutoCloseable",
        ],
    ),
    (
        "java/io/ObjectInputStream",
        &[
            "java/io/InputStream",
            "java/io/ObjectInput",
            "java/io/ObjectStreamConstants",
        ],
    ),
    (
        "java/io/ObjectOutput",
        &[
            "java/lang/Object",
            "java/io/DataOutput",
            "java/lang/AutoCloseable",
        ],
    ),
    (
        "java/io/ObjectOutputStream",
        &[
            "java/io/OutputStream",
            "java/io/ObjectOutput",
            "java/io/ObjectStreamConstants",
        ],
    ),
    ("java/io/ObjectStreamConstants", &["java/lang/Object"]),
    ("java/io/ObjectStreamException", &["java/io/IOException"]),
    (
        "java/io/OutputStream",
        &["java/lang/Object", "java/io/Closeable", "java/io/Flushable"],
    ),
    ("java/io/OutputStreamWriter", &["java/io/Writer"]),
    ("java/io/PipedInputStream", &["java/io/InputStream"]),
    ("java/io/PipedOutputStream", &["java/io/OutputStream"]),
    ("java/io/PipedReader", &["java/io/Reader"]),
    ("java/io/PipedWriter", &["java/io/Writer"]),
    (
        "java/io/PrintStream",
        &[
            "java/io/FilterOutputStream",
            "java/lang/Appendable",
            "java/io/Closeable",
        ],
    ),
    ("java/io/PrintWriter", &["java/io/Writer"]),
    (
        "java/io/PushbackInputStream",
        &["java/io/FilterInputStream"],
    ),
    ("java/io/PushbackReader", &["java/io/FilterReader"]),
    (
        "java/io/RandomAccessFile",
        &[
            "java/lang/Object",
            "java/io/DataOutput",
            "java/io/DataInput",
            "java/io/Closeable",
        ],
    ),
    (
        "java/io/Reader",
        &[
            "java/lang/Object",
            "java/lang/Readable",
            "java/io/Closeable",
        ],
    ),
    ("java/io/SequenceInputStream", &["java/io/InputStream"]),
    ("java/io/Serializable", &["java/lang/Object"]),
    (
        "java/io/StreamCorruptedException",
        &["java/io/ObjectStreamException"],
    ),
    ("java/io/StringReader", &["java/io/Reader"]),
    ("java/io/StringWriter", &["java/io/Writer"]),
    ("java/io/SyncFailedException", &["java/io/IOException"]),
    ("java/io/UTFDataFormatException", &["java/io/IOException"]),
    (
        "java/io/UncheckedIOException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/io/UnsupportedEncodingException",
        &["java/io/IOException"],
    ),
    (
        "java/io/Writer",
        &[
            "java/lang/Object",
            "java/lang/Appendable",
            "java/io/Closeable",
            "java/io/Flushable",
        ],
    ),
    (
        "java/lang/AbstractMethodError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/AbstractStringBuilder",
        &[
            "java/lang/Object",
            "java/lang/Appendable",
            "java/lang/CharSequence",
        ],
    ),
    ("java/lang/Appendable", &["java/lang/Object"]),
    (
        "java/lang/ArithmeticException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/ArrayIndexOutOfBoundsException",
        &["java/lang/IndexOutOfBoundsException"],
    ),
    (
        "java/lang/ArrayStoreException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/AssertionError", &["java/lang/Error"]),
    ("java/lang/AutoCloseable", &["java/lang/Object"]),
    (
        "java/lang/Boolean",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/lang/BootstrapMethodError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/Byte",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    ("java/lang/CharSequence", &["java/lang/Object"]),
    (
        "java/lang/Character",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/lang/Class",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/reflect/GenericDeclaration",
            "java/lang/reflect/Type",
            "java/lang/reflect/AnnotatedElement",
        ],
    ),
    (
        "java/lang/ClassCastException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/ClassCircularityError",
        &["java/lang/LinkageError"],
    ),
    ("java/lang/ClassFormatError", &["java/lang/LinkageError"]),
    (
        "java/lang/ClassNotFoundException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/CloneNotSupportedException",
        &["java/lang/Exception"],
    ),
    ("java/lang/Cloneable", &["java/lang/Object"]),
    ("java/lang/Comparable", &["java/lang/Object"]),
    (
        "java/lang/Double",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    (
        "java/lang/Enum",
        &[
            "java/lang/Object",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/lang/EnumConstantNotPresentException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/Error", &["java/lang/Throwable"]),
    ("java/lang/Exception", &["java/lang/Throwable"]),
    (
        "java/lang/ExceptionInInitializerError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/Float",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    (
        "java/lang/IllegalAccessError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/IllegalAccessException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/IllegalArgumentException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/IllegalMonitorStateException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/IllegalStateException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/IllegalThreadStateException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/lang/IncompatibleClassChangeError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/IndexOutOfBoundsException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/InstantiationError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/InstantiationException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/Integer",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    (
        "java/lang/InternalError",
        &["java/lang/VirtualMachineError"],
    ),
    ("java/lang/InterruptedException", &["java/lang/Exception"]),
    ("java/lang/Iterable", &["java/lang/Object"]),
    ("java/lang/LinkageError", &["java/lang/Error"]),
    (
        "java/lang/Long",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    (
        "java/lang/NegativeArraySizeException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/NoClassDefFoundError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/NoSuchFieldError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/NoSuchFieldException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/NoSuchMethodError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/NoSuchMethodException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/NullPointerException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/Number",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/lang/NumberFormatException",
        &["java/lang/IllegalArgumentException"],
    ),
    ("java/lang/Object", &[]),
    (
        "java/lang/OutOfMemoryError",
        &["java/lang/VirtualMachineError"],
    ),
    ("java/lang/Readable", &["java/lang/Object"]),
    (
        "java/lang/ReflectiveOperationException",
        &["java/lang/Exception"],
    ),
    ("java/lang/Runnable", &["java/lang/Object"]),
    ("java/lang/RuntimeException", &["java/lang/Exception"]),
    (
        "java/lang/SecurityException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/Short",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    (
        "java/lang/StackOverflowError",
        &["java/lang/VirtualMachineError"],
    ),
    (
        "java/lang/String",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
            "java/lang/CharSequence",
        ],
    ),
    (
        "java/lang/StringBuffer",
        &[
            "java/lang/AbstractStringBuilder",
            "java/io/Serializable",
            "java/lang/CharSequence",
        ],
    ),
    (
        "java/lang/StringBuilder",
        &[
            "java/lang/AbstractStringBuilder",
            "java/io/Serializable",
            "java/lang/CharSequence",
        ],
    ),
    (
        "java/lang/StringIndexOutOfBoundsException",
        &["java/lang/IndexOutOfBoundsException"],
    ),
    (
        "java/lang/Thread",
        &["java/lang/Object", "java/lang/Runnable"],
    ),
    ("java/lang/ThreadDeath", &["java/lang/Error"]),
    (
        "java/lang/Throwable",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/lang/TypeNotPresentException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/UnknownError", &["java/lang/VirtualMachineError"]),
    (
        "java/lang/UnsatisfiedLinkError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/UnsupportedOperationException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/VerifyError", &["java/lang/LinkageError"]),
    ("java/lang/VirtualMachineError", &["java/lang/Error"]),
    ("java/lang/reflect/AnnotatedElement", &["java/lang/Object"]),
    (
        "java/lang/reflect/GenericDeclaration",
        &["java/lang/Object", "java/lang/reflect/AnnotatedElement"],
    ),
    (
        "java/lang/reflect/InvocationTargetException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/reflect/MalformedParameterizedTypeException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/reflect/Type", &["java/lang/Object"]),
    (
        "java/lang/reflect/UndeclaredThrowableException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/math/BigDecimal",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    (
        "java/math/BigInteger",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    ("java/net/BindException", &["java/net/SocketException"]),
    ("java/net/ConnectException", &["java/net/SocketException"]),
    ("java/net/HttpURLConnection", &["java/net/URLConnection"]),
    ("java/net/Inet4Address", &["java/net/InetAddress"]),
    ("java/net/Inet6Address", &["java/net/InetAddress"]),
    (
        "java/net/InetAddress",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    ("java/net/MalformedURLException", &["java/io/IOException"]),
    (
        "java/net/NoRouteToHostException",
        &["java/net/SocketException"],
    ),
    ("java/net/ProtocolException", &["java/io/IOException"]),
    (
        "java/net/ServerSocket",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    (
        "java/net/Socket",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    ("java/net/SocketException", &["java/io/IOException"]),
    (
        "java/net/SocketTimeoutException",
        &["java/io/InterruptedIOException"],
    ),
    (
        "java/net/URI",
        &[
            "java/lang/Object",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    ("java/net/URISyntaxException", &["java/lang/Exception"]),
    (
        "java/net/URL",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    ("java/net/URLConnection", &["java/lang/Object"]),
    ("java/net/UnknownHostException", &["java/io/IOException"]),
    ("java/net/UnknownServiceException", &["java/io/IOException"]),
    ("java/nio/Buffer", &["java/lang/Object"]),
    (
        "java/nio/BufferOverflowException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/nio/BufferUnderflowException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/nio/ByteBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/CharBuffer",
        &[
            "java/nio/Buffer",
            "java/lang/Comparable",
            "java/lang/Appendable",
            "java/lang/CharSequence",
            "java/lang/Readable",
        ],
    ),
    (
        "java/nio/DoubleBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/FloatBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/IntBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/LongBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    ("java/nio/MappedByteBuffer", &["java/nio/ByteBuffer"]),
    (
        "java/nio/ShortBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/channels/ByteChannel",
        &[
            "java/lang/Object",
            "java/nio/channels/ReadableByteChannel",
            "java/nio/channels/WritableByteChannel",
        ],
    ),
    (
        "java/nio/channels/Channel",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    (
        "java/nio/channels/ClosedChannelException",
        &["java/io/IOException"],
    ),
    (
        "java/nio/channels/FileChannel",
        &[
            "java/nio/channels/spi/AbstractInterruptibleChannel",
            "java/nio/channels/SeekableByteChannel",
            "java/nio/channels/GatheringByteChannel",
            "java/nio/channels/ScatteringByteChannel",
        ],
    ),
    (
        "java/nio/channels/GatheringByteChannel",
        &["java/lang/Object", "java/nio/channels/WritableByteChannel"],
    ),
    (
        "java/nio/channels/InterruptibleChannel",
        &["java/lang/Object", "java/nio/channels/Channel"],
    ),
    (
        "java/nio/channels/ReadableByteChannel",
        &["java/lang/Object", "java/nio/channels/Channel"],
    ),
    (
        "java/nio/channels/ScatteringByteChannel",
        &["java/lang/Object", "java/nio/channels/ReadableByteChannel"],
    ),
    (
        "java/nio/channels/SeekableByteChannel",
        &["java/lang/Object", "java/nio/channels/ByteChannel"],
    ),
    (
        "java/nio/channels/WritableByteChannel",
        &["java/lang/Object", "java/nio/channels/Channel"],
    ),
    (
        "java/nio/channels/spi/AbstractInterruptibleChannel",
        &[
            "java/lang/Object",
            "java/nio/channels/Channel",
            "java/nio/channels/InterruptibleChannel",
        ],
    ),
    (
        "java/nio/charset/CharacterCodingException",
        &["java/io/IOException"],
    ),
    (
        "java/nio/charset/MalformedInputException",
        &["java/nio/charset/CharacterCodingException"],
    ),
    (
        "java/nio/charset/UnmappableCharacterException",
        &["java/nio/charset/CharacterCodingException"],
    ),
    (
        "java/nio/charset/UnsupportedCharsetException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/nio/file/AccessDeniedException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/DirectoryNotEmptyException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/FileAlreadyExistsException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/FileSystemException",
        &["java/io/IOException"],
    ),
    (
        "java/nio/file/InvalidPathException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/nio/file/NoSuchFileException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/NotDirectoryException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/Path",
        &[
            "java/lang/Object",
            "java/lang/Comparable",
            "java/lang/Iterable",
            "java/nio/file/Watchable",
        ],
    ),
    ("java/nio/file/Watchable", &["java/lang/Object"]),
    (
        "java/security/GeneralSecurityException",
        &["java/lang/Exception"],
    ),
    (
        "java/security/InvalidKeyException",
        &["java/security/KeyException"],
    ),
    (
        "java/security/KeyException",
        &["java/security/GeneralSecurityException"],
    ),
    (
        "java/security/NoSuchAlgorithmException",
        &["java/security/GeneralSecurityException"],
    ),
    (
        "java/security/SignatureException",
        &["java/security/GeneralSecurityException"],
    ),
    (
        "java/security/cert/CertificateException",
        &["java/security/GeneralSecurityException"],
    ),
    ("java/sql/BatchUpdateException", &["java/sql/SQLException"]),
    (
        "java/sql/SQLException",
        &["java/lang/Exception", "java/lang/Iterable"],
    ),
    (
        "java/sql/SQLNonTransientException",
        &["java/sql/SQLException"],
    ),
    (
        "java/sql/SQLTimeoutException",
        &["java/sql/SQLTransientException"],
    ),
    ("java/sql/SQLTransientException", &["java/sql/SQLException"]),
    ("java/text/ParseException", &["java/lang/Exception"]),
    (
        "java/time/Duration",
        &[
            "java/lang/Object",
            "java/time/temporal/TemporalAmount",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/Instant",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/LocalDate",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/time/chrono/ChronoLocalDate",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/LocalDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/time/chrono/ChronoLocalDateTime",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/LocalTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/OffsetDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/OffsetTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/Period",
        &[
            "java/lang/Object",
            "java/time/chrono/ChronoPeriod",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/ZoneId",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/time/ZoneOffset",
        &[
            "java/time/ZoneId",
            "java/time/temporal/TemporalAccessor",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/ZonedDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/chrono/ChronoZonedDateTime",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/chrono/ChronoLocalDate",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/time/chrono/ChronoLocalDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/time/chrono/ChronoPeriod",
        &["java/lang/Object", "java/time/temporal/TemporalAmount"],
    ),
    (
        "java/time/chrono/ChronoZonedDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/time/temporal/Temporal",
        &["java/lang/Object", "java/time/temporal/TemporalAccessor"],
    ),
    ("java/time/temporal/TemporalAccessor", &["java/lang/Object"]),
    ("java/time/temporal/TemporalAdjuster", &["java/lang/Object"]),
    ("java/time/temporal/TemporalAmount", &["java/lang/Object"]),
    (
        "java/util/AbstractCollection",
        &["java/lang/Object", "java/util/Collection"],
    ),
    (
        "java/util/AbstractList",
        &["java/util/AbstractCollection", "java/util/List"],
    ),
    (
        "java/util/AbstractMap",
        &["java/lang/Object", "java/util/Map"],
    ),
    (
        "java/util/AbstractQueue",
        &["java/util/AbstractCollection", "java/util/Queue"],
    ),
    (
        "java/util/AbstractSequentialList",
        &["java/util/AbstractList"],
    ),
    (
        "java/util/AbstractSet",
        &["java/util/AbstractCollection", "java/util/Set"],
    ),
    (
        "java/util/ArrayDeque",
        &[
            "java/util/AbstractCollection",
            "java/util/Deque",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/ArrayList",
        &[
            "java/util/AbstractList",
            "java/util/List",
            "java/util/RandomAccess",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/Collection",
        &["java/lang/Object", "java/lang/Iterable"],
    ),
    ("java/util/Comparator", &["java/lang/Object"]),
    (
        "java/util/ConcurrentModificationException",
        &["java/lang/RuntimeException"],
    ),
    ("java/util/Deque", &["java/lang/Object", "java/util/Queue"]),
    ("java/util/Dictionary", &["java/lang/Object"]),
    (
        "java/util/EmptyStackException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/EnumMap",
        &[
            "java/util/AbstractMap",
            "java/io/Serializable",
            "java/lang/Cloneable",
        ],
    ),
    (
        "java/util/EnumSet",
        &[
            "java/util/AbstractSet",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    ("java/util/Enumeration", &["java/lang/Object"]),
    ("java/util/EventListener", &["java/lang/Object"]),
    (
        "java/util/HashMap",
        &[
            "java/util/AbstractMap",
            "java/util/Map",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/HashSet",
        &[
            "java/util/AbstractSet",
            "java/util/Set",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/Hashtable",
        &[
            "java/util/Dictionary",
            "java/util/Map",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/IdentityHashMap",
        &[
            "java/util/AbstractMap",
            "java/util/Map",
            "java/io/Serializable",
            "java/lang/Cloneable",
        ],
    ),
    (
        "java/util/InputMismatchException",
        &["java/util/NoSuchElementException"],
    ),
    ("java/util/Iterator", &["java/lang/Object"]),
    (
        "java/util/LinkedHashMap",
        &["java/util/HashMap", "java/util/Map"],
    ),
    (
        "java/util/LinkedHashSet",
        &[
            "java/util/HashSet",
            "java/util/Set",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/LinkedList",
        &[
            "java/util/AbstractSequentialList",
            "java/util/List",
            "java/util/Deque",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/List",
        &["java/lang/Object", "java/util/Collection"],
    ),
    (
        "java/util/ListIterator",
        &["java/lang/Object", "java/util/Iterator"],
    ),
    ("java/util/Map", &["java/lang/Object"]),
    (
        "java/util/MissingResourceException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/NavigableMap",
        &["java/lang/Object", "java/util/SortedMap"],
    ),
    (
        "java/util/NavigableSet",
        &["java/lang/Object", "java/util/SortedSet"],
    ),
    (
        "java/util/NoSuchElementException",
        &["java/lang/RuntimeException"],
    ),
    ("java/util/Optional", &["java/lang/Object"]),
    (
        "java/util/PriorityQueue",
        &["java/util/AbstractQueue", "java/io/Serializable"],
    ),
    ("java/util/Properties", &["java/util/Hashtable"]),
    (
        "java/util/Queue",
        &["java/lang/Object", "java/util/Collection"],
    ),
    ("java/util/RandomAccess", &["java/lang/Object"]),
    (
        "java/util/Set",
        &["java/lang/Object", "java/util/Collection"],
    ),
    (
        "java/util/SortedMap",
        &["java/lang/Object", "java/util/Map"],
    ),
    (
        "java/util/SortedSet",
        &["java/lang/Object", "java/util/Set"],
    ),
    ("java/util/Stack", &["java/util/Vector"]),
    (
        "java/util/TooManyListenersException",
        &["java/lang/Exception"],
    ),
    (
        "java/util/TreeMap",
        &[
            "java/util/AbstractMap",
            "java/util/NavigableMap",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/TreeSet",
        &[
            "java/util/AbstractSet",
            "java/util/NavigableSet",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/Vector",
        &[
            "java/util/AbstractList",
            "java/util/List",
            "java/util/RandomAccess",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/WeakHashMap",
        &["java/util/AbstractMap", "java/util/Map"],
    ),
    (
        "java/util/concurrent/AbstractExecutorService",
        &["java/lang/Object", "java/util/concurrent/ExecutorService"],
    ),
    (
        "java/util/concurrent/ArrayBlockingQueue",
        &[
            "java/util/AbstractQueue",
            "java/util/concurrent/BlockingQueue",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/BlockingDeque",
        &[
            "java/lang/Object",
            "java/util/concurrent/BlockingQueue",
            "java/util/Deque",
        ],
    ),
    (
        "java/util/concurrent/BlockingQueue",
        &["java/lang/Object", "java/util/Queue"],
    ),
    (
        "java/util/concurrent/BrokenBarrierException",
        &["java/lang/Exception"],
    ),
    ("java/util/concurrent/Callable", &["java/lang/Object"]),
    (
        "java/util/concurrent/CancellationException",
        &["java/lang/IllegalStateException"],
    ),
    (
        "java/util/concurrent/CompletableFuture",
        &[
            "java/lang/Object",
            "java/util/concurrent/Future",
            "java/util/concurrent/CompletionStage",
        ],
    ),
    (
        "java/util/concurrent/CompletionException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/concurrent/CompletionStage",
        &["java/lang/Object"],
    ),
    (
        "java/util/concurrent/ConcurrentHashMap",
        &[
            "java/util/AbstractMap",
            "java/util/concurrent/ConcurrentMap",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentLinkedDeque",
        &[
            "java/util/AbstractCollection",
            "java/util/Deque",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentLinkedQueue",
        &[
            "java/util/AbstractQueue",
            "java/util/Queue",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentMap",
        &["java/lang/Object", "java/util/Map"],
    ),
    (
        "java/util/concurrent/ConcurrentNavigableMap",
        &[
            "java/lang/Object",
            "java/util/concurrent/ConcurrentMap",
            "java/util/NavigableMap",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentSkipListMap",
        &[
            "java/util/AbstractMap",
            "java/util/concurrent/ConcurrentNavigableMap",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentSkipListSet",
        &[
            "java/util/AbstractSet",
            "java/util/NavigableSet",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/CopyOnWriteArrayList",
        &[
            "java/lang/Object",
            "java/util/List",
            "java/util/RandomAccess",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/CopyOnWriteArraySet",
        &["java/util/AbstractSet", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/Delayed",
        &["java/lang/Object", "java/lang/Comparable"],
    ),
    (
        "java/util/concurrent/ExecutionException",
        &["java/lang/Exception"],
    ),
    ("java/util/concurrent/Executor", &["java/lang/Object"]),
    (
        "java/util/concurrent/ExecutorService",
        &["java/lang/Object", "java/util/concurrent/Executor"],
    ),
    (
        "java/util/concurrent/ForkJoinPool",
        &["java/util/concurrent/AbstractExecutorService"],
    ),
    ("java/util/concurrent/Future", &["java/lang/Object"]),
    (
        "java/util/concurrent/FutureTask",
        &["java/lang/Object", "java/util/concurrent/RunnableFuture"],
    ),
    (
        "java/util/concurrent/LinkedBlockingQueue",
        &[
            "java/util/AbstractQueue",
            "java/util/concurrent/BlockingQueue",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/RejectedExecutionException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/concurrent/RunnableFuture",
        &[
            "java/lang/Object",
            "java/lang/Runnable",
            "java/util/concurrent/Future",
        ],
    ),
    (
        "java/util/concurrent/RunnableScheduledFuture",
        &[
            "java/lang/Object",
            "java/util/concurrent/RunnableFuture",
            "java/util/concurrent/ScheduledFuture",
        ],
    ),
    (
        "java/util/concurrent/ScheduledExecutorService",
        &["java/lang/Object", "java/util/concurrent/ExecutorService"],
    ),
    (
        "java/util/concurrent/ScheduledFuture",
        &[
            "java/lang/Object",
            "java/util/concurrent/Delayed",
            "java/util/concurrent/Future",
        ],
    ),
    (
        "java/util/concurrent/ScheduledThreadPoolExecutor",
        &[
            "java/util/concurrent/ThreadPoolExecutor",
            "java/util/concurrent/ScheduledExecutorService",
        ],
    ),
    (
        "java/util/concurrent/ThreadPoolExecutor",
        &["java/util/concurrent/AbstractExecutorService"],
    ),
    (
        "java/util/concurrent/TimeoutException",
        &["java/lang/Exception"],
    ),
    (
        "java/util/concurrent/atomic/AtomicBoolean",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/atomic/AtomicInteger",
        &["java/lang/Number", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/atomic/AtomicLong",
        &["java/lang/Number", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/atomic/AtomicReference",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    ("java/util/concurrent/locks/Lock", &["java/lang/Object"]),
    (
        "java/util/concurrent/locks/ReadWriteLock",
        &["java/lang/Object"],
    ),
    (
        "java/util/concurrent/locks/ReentrantLock",
        &[
            "java/lang/Object",
            "java/util/concurrent/locks/Lock",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/locks/ReentrantReadWriteLock",
        &[
            "java/lang/Object",
            "java/util/concurrent/locks/ReadWriteLock",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/regex/PatternSyntaxException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/util/zip/DataFormatException",
        &["java/lang/Exception"],
    ),
    ("java/util/zip/ZipException", &["java/io/IOException"]),
];

// Direct parent facts from OpenJDK 23.0.1 jmods/*.jmod.
// Each node is consulted only after the environment establishes clean absence.
const JAVA23_DIRECT_PARENTS: &[(&str, &[&str])] = &[
    (
        "java/io/BufferedInputStream",
        &["java/io/FilterInputStream"],
    ),
    (
        "java/io/BufferedOutputStream",
        &["java/io/FilterOutputStream"],
    ),
    ("java/io/BufferedReader", &["java/io/Reader"]),
    ("java/io/BufferedWriter", &["java/io/Writer"]),
    ("java/io/ByteArrayInputStream", &["java/io/InputStream"]),
    ("java/io/ByteArrayOutputStream", &["java/io/OutputStream"]),
    ("java/io/CharArrayReader", &["java/io/Reader"]),
    ("java/io/CharArrayWriter", &["java/io/Writer"]),
    ("java/io/CharConversionException", &["java/io/IOException"]),
    (
        "java/io/Closeable",
        &["java/lang/Object", "java/lang/AutoCloseable"],
    ),
    ("java/io/DataInput", &["java/lang/Object"]),
    (
        "java/io/DataInputStream",
        &["java/io/FilterInputStream", "java/io/DataInput"],
    ),
    ("java/io/DataOutput", &["java/lang/Object"]),
    (
        "java/io/DataOutputStream",
        &["java/io/FilterOutputStream", "java/io/DataOutput"],
    ),
    ("java/io/EOFException", &["java/io/IOException"]),
    (
        "java/io/Externalizable",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/io/File",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
        ],
    ),
    ("java/io/FileInputStream", &["java/io/InputStream"]),
    ("java/io/FileNotFoundException", &["java/io/IOException"]),
    ("java/io/FileOutputStream", &["java/io/OutputStream"]),
    ("java/io/FileReader", &["java/io/InputStreamReader"]),
    ("java/io/FileWriter", &["java/io/OutputStreamWriter"]),
    ("java/io/FilterInputStream", &["java/io/InputStream"]),
    ("java/io/FilterOutputStream", &["java/io/OutputStream"]),
    ("java/io/FilterReader", &["java/io/Reader"]),
    ("java/io/FilterWriter", &["java/io/Writer"]),
    ("java/io/Flushable", &["java/lang/Object"]),
    ("java/io/IOError", &["java/lang/Error"]),
    ("java/io/IOException", &["java/lang/Exception"]),
    (
        "java/io/InputStream",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    ("java/io/InputStreamReader", &["java/io/Reader"]),
    ("java/io/InterruptedIOException", &["java/io/IOException"]),
    (
        "java/io/InvalidClassException",
        &["java/io/ObjectStreamException"],
    ),
    (
        "java/io/InvalidObjectException",
        &["java/io/ObjectStreamException"],
    ),
    ("java/io/LineNumberReader", &["java/io/BufferedReader"]),
    (
        "java/io/NotSerializableException",
        &["java/io/ObjectStreamException"],
    ),
    (
        "java/io/ObjectInput",
        &[
            "java/lang/Object",
            "java/io/DataInput",
            "java/lang/AutoCloseable",
        ],
    ),
    (
        "java/io/ObjectInputStream",
        &[
            "java/io/InputStream",
            "java/io/ObjectInput",
            "java/io/ObjectStreamConstants",
        ],
    ),
    (
        "java/io/ObjectOutput",
        &[
            "java/lang/Object",
            "java/io/DataOutput",
            "java/lang/AutoCloseable",
        ],
    ),
    (
        "java/io/ObjectOutputStream",
        &[
            "java/io/OutputStream",
            "java/io/ObjectOutput",
            "java/io/ObjectStreamConstants",
        ],
    ),
    ("java/io/ObjectStreamConstants", &["java/lang/Object"]),
    ("java/io/ObjectStreamException", &["java/io/IOException"]),
    (
        "java/io/OutputStream",
        &["java/lang/Object", "java/io/Closeable", "java/io/Flushable"],
    ),
    ("java/io/OutputStreamWriter", &["java/io/Writer"]),
    ("java/io/PipedInputStream", &["java/io/InputStream"]),
    ("java/io/PipedOutputStream", &["java/io/OutputStream"]),
    ("java/io/PipedReader", &["java/io/Reader"]),
    ("java/io/PipedWriter", &["java/io/Writer"]),
    (
        "java/io/PrintStream",
        &[
            "java/io/FilterOutputStream",
            "java/lang/Appendable",
            "java/io/Closeable",
        ],
    ),
    ("java/io/PrintWriter", &["java/io/Writer"]),
    (
        "java/io/PushbackInputStream",
        &["java/io/FilterInputStream"],
    ),
    ("java/io/PushbackReader", &["java/io/FilterReader"]),
    (
        "java/io/RandomAccessFile",
        &[
            "java/lang/Object",
            "java/io/DataOutput",
            "java/io/DataInput",
            "java/io/Closeable",
        ],
    ),
    (
        "java/io/Reader",
        &[
            "java/lang/Object",
            "java/lang/Readable",
            "java/io/Closeable",
        ],
    ),
    ("java/io/SequenceInputStream", &["java/io/InputStream"]),
    ("java/io/Serializable", &["java/lang/Object"]),
    (
        "java/io/StreamCorruptedException",
        &["java/io/ObjectStreamException"],
    ),
    ("java/io/StringReader", &["java/io/Reader"]),
    ("java/io/StringWriter", &["java/io/Writer"]),
    ("java/io/SyncFailedException", &["java/io/IOException"]),
    ("java/io/UTFDataFormatException", &["java/io/IOException"]),
    (
        "java/io/UncheckedIOException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/io/UnsupportedEncodingException",
        &["java/io/IOException"],
    ),
    (
        "java/io/Writer",
        &[
            "java/lang/Object",
            "java/lang/Appendable",
            "java/io/Closeable",
            "java/io/Flushable",
        ],
    ),
    (
        "java/lang/AbstractMethodError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/AbstractStringBuilder",
        &[
            "java/lang/Object",
            "java/lang/Appendable",
            "java/lang/CharSequence",
        ],
    ),
    ("java/lang/Appendable", &["java/lang/Object"]),
    (
        "java/lang/ArithmeticException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/ArrayIndexOutOfBoundsException",
        &["java/lang/IndexOutOfBoundsException"],
    ),
    (
        "java/lang/ArrayStoreException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/AssertionError", &["java/lang/Error"]),
    ("java/lang/AutoCloseable", &["java/lang/Object"]),
    (
        "java/lang/Boolean",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
        ],
    ),
    (
        "java/lang/BootstrapMethodError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/Byte",
        &[
            "java/lang/Number",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
        ],
    ),
    ("java/lang/CharSequence", &["java/lang/Object"]),
    (
        "java/lang/Character",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
        ],
    ),
    (
        "java/lang/Class",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/reflect/GenericDeclaration",
            "java/lang/reflect/Type",
            "java/lang/reflect/AnnotatedElement",
            "java/lang/invoke/TypeDescriptor$OfField",
            "java/lang/constant/Constable",
        ],
    ),
    (
        "java/lang/ClassCastException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/ClassCircularityError",
        &["java/lang/LinkageError"],
    ),
    ("java/lang/ClassFormatError", &["java/lang/LinkageError"]),
    (
        "java/lang/ClassNotFoundException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/CloneNotSupportedException",
        &["java/lang/Exception"],
    ),
    ("java/lang/Cloneable", &["java/lang/Object"]),
    ("java/lang/Comparable", &["java/lang/Object"]),
    (
        "java/lang/Double",
        &[
            "java/lang/Number",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
            "java/lang/constant/ConstantDesc",
        ],
    ),
    (
        "java/lang/Enum",
        &[
            "java/lang/Object",
            "java/lang/constant/Constable",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/lang/EnumConstantNotPresentException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/Error", &["java/lang/Throwable"]),
    ("java/lang/Exception", &["java/lang/Throwable"]),
    (
        "java/lang/ExceptionInInitializerError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/Float",
        &[
            "java/lang/Number",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
            "java/lang/constant/ConstantDesc",
        ],
    ),
    (
        "java/lang/IllegalAccessError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/IllegalAccessException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/IllegalArgumentException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/IllegalMonitorStateException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/IllegalStateException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/IllegalThreadStateException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/lang/IncompatibleClassChangeError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/IndexOutOfBoundsException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/InstantiationError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/InstantiationException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/Integer",
        &[
            "java/lang/Number",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
            "java/lang/constant/ConstantDesc",
        ],
    ),
    (
        "java/lang/InternalError",
        &["java/lang/VirtualMachineError"],
    ),
    ("java/lang/InterruptedException", &["java/lang/Exception"]),
    ("java/lang/Iterable", &["java/lang/Object"]),
    ("java/lang/LinkageError", &["java/lang/Error"]),
    (
        "java/lang/Long",
        &[
            "java/lang/Number",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
            "java/lang/constant/ConstantDesc",
        ],
    ),
    (
        "java/lang/NegativeArraySizeException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/NoClassDefFoundError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/NoSuchFieldError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/NoSuchFieldException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/NoSuchMethodError",
        &["java/lang/IncompatibleClassChangeError"],
    ),
    (
        "java/lang/NoSuchMethodException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/NullPointerException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/Number",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/lang/NumberFormatException",
        &["java/lang/IllegalArgumentException"],
    ),
    ("java/lang/Object", &[]),
    (
        "java/lang/OutOfMemoryError",
        &["java/lang/VirtualMachineError"],
    ),
    ("java/lang/Readable", &["java/lang/Object"]),
    (
        "java/lang/ReflectiveOperationException",
        &["java/lang/Exception"],
    ),
    ("java/lang/Runnable", &["java/lang/Object"]),
    ("java/lang/RuntimeException", &["java/lang/Exception"]),
    (
        "java/lang/SecurityException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/lang/Short",
        &[
            "java/lang/Number",
            "java/lang/Comparable",
            "java/lang/constant/Constable",
        ],
    ),
    (
        "java/lang/StackOverflowError",
        &["java/lang/VirtualMachineError"],
    ),
    (
        "java/lang/String",
        &[
            "java/lang/Object",
            "java/io/Serializable",
            "java/lang/Comparable",
            "java/lang/CharSequence",
            "java/lang/constant/Constable",
            "java/lang/constant/ConstantDesc",
        ],
    ),
    (
        "java/lang/StringBuffer",
        &[
            "java/lang/AbstractStringBuilder",
            "java/lang/Appendable",
            "java/io/Serializable",
            "java/lang/Comparable",
            "java/lang/CharSequence",
        ],
    ),
    (
        "java/lang/StringBuilder",
        &[
            "java/lang/AbstractStringBuilder",
            "java/lang/Appendable",
            "java/io/Serializable",
            "java/lang/Comparable",
            "java/lang/CharSequence",
        ],
    ),
    (
        "java/lang/StringIndexOutOfBoundsException",
        &["java/lang/IndexOutOfBoundsException"],
    ),
    (
        "java/lang/Thread",
        &["java/lang/Object", "java/lang/Runnable"],
    ),
    ("java/lang/ThreadDeath", &["java/lang/Error"]),
    (
        "java/lang/Throwable",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/lang/TypeNotPresentException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/UnknownError", &["java/lang/VirtualMachineError"]),
    (
        "java/lang/UnsatisfiedLinkError",
        &["java/lang/LinkageError"],
    ),
    (
        "java/lang/UnsupportedOperationException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/VerifyError", &["java/lang/LinkageError"]),
    ("java/lang/VirtualMachineError", &["java/lang/Error"]),
    ("java/lang/constant/Constable", &["java/lang/Object"]),
    ("java/lang/constant/ConstantDesc", &["java/lang/Object"]),
    ("java/lang/invoke/TypeDescriptor", &["java/lang/Object"]),
    (
        "java/lang/invoke/TypeDescriptor$OfField",
        &["java/lang/Object", "java/lang/invoke/TypeDescriptor"],
    ),
    ("java/lang/reflect/AnnotatedElement", &["java/lang/Object"]),
    (
        "java/lang/reflect/GenericDeclaration",
        &["java/lang/Object", "java/lang/reflect/AnnotatedElement"],
    ),
    (
        "java/lang/reflect/InvocationTargetException",
        &["java/lang/ReflectiveOperationException"],
    ),
    (
        "java/lang/reflect/MalformedParameterizedTypeException",
        &["java/lang/RuntimeException"],
    ),
    ("java/lang/reflect/Type", &["java/lang/Object"]),
    (
        "java/lang/reflect/UndeclaredThrowableException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/math/BigDecimal",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    (
        "java/math/BigInteger",
        &["java/lang/Number", "java/lang/Comparable"],
    ),
    ("java/net/BindException", &["java/net/SocketException"]),
    ("java/net/ConnectException", &["java/net/SocketException"]),
    ("java/net/HttpURLConnection", &["java/net/URLConnection"]),
    ("java/net/Inet4Address", &["java/net/InetAddress"]),
    ("java/net/Inet6Address", &["java/net/InetAddress"]),
    (
        "java/net/InetAddress",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    ("java/net/MalformedURLException", &["java/io/IOException"]),
    (
        "java/net/NoRouteToHostException",
        &["java/net/SocketException"],
    ),
    ("java/net/ProtocolException", &["java/io/IOException"]),
    (
        "java/net/ServerSocket",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    (
        "java/net/Socket",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    ("java/net/SocketException", &["java/io/IOException"]),
    (
        "java/net/SocketTimeoutException",
        &["java/io/InterruptedIOException"],
    ),
    (
        "java/net/URI",
        &[
            "java/lang/Object",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    ("java/net/URISyntaxException", &["java/lang/Exception"]),
    (
        "java/net/URL",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    ("java/net/URLConnection", &["java/lang/Object"]),
    ("java/net/UnknownHostException", &["java/io/IOException"]),
    ("java/net/UnknownServiceException", &["java/io/IOException"]),
    ("java/nio/Buffer", &["java/lang/Object"]),
    (
        "java/nio/BufferOverflowException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/nio/BufferUnderflowException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/nio/ByteBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/CharBuffer",
        &[
            "java/nio/Buffer",
            "java/lang/Comparable",
            "java/lang/Appendable",
            "java/lang/CharSequence",
            "java/lang/Readable",
        ],
    ),
    (
        "java/nio/DoubleBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/FloatBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/IntBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/LongBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    ("java/nio/MappedByteBuffer", &["java/nio/ByteBuffer"]),
    (
        "java/nio/ShortBuffer",
        &["java/nio/Buffer", "java/lang/Comparable"],
    ),
    (
        "java/nio/channels/ByteChannel",
        &[
            "java/lang/Object",
            "java/nio/channels/ReadableByteChannel",
            "java/nio/channels/WritableByteChannel",
        ],
    ),
    (
        "java/nio/channels/Channel",
        &["java/lang/Object", "java/io/Closeable"],
    ),
    (
        "java/nio/channels/ClosedChannelException",
        &["java/io/IOException"],
    ),
    (
        "java/nio/channels/FileChannel",
        &[
            "java/nio/channels/spi/AbstractInterruptibleChannel",
            "java/nio/channels/SeekableByteChannel",
            "java/nio/channels/GatheringByteChannel",
            "java/nio/channels/ScatteringByteChannel",
        ],
    ),
    (
        "java/nio/channels/GatheringByteChannel",
        &["java/lang/Object", "java/nio/channels/WritableByteChannel"],
    ),
    (
        "java/nio/channels/InterruptibleChannel",
        &["java/lang/Object", "java/nio/channels/Channel"],
    ),
    (
        "java/nio/channels/ReadableByteChannel",
        &["java/lang/Object", "java/nio/channels/Channel"],
    ),
    (
        "java/nio/channels/ScatteringByteChannel",
        &["java/lang/Object", "java/nio/channels/ReadableByteChannel"],
    ),
    (
        "java/nio/channels/SeekableByteChannel",
        &["java/lang/Object", "java/nio/channels/ByteChannel"],
    ),
    (
        "java/nio/channels/WritableByteChannel",
        &["java/lang/Object", "java/nio/channels/Channel"],
    ),
    (
        "java/nio/channels/spi/AbstractInterruptibleChannel",
        &[
            "java/lang/Object",
            "java/nio/channels/Channel",
            "java/nio/channels/InterruptibleChannel",
        ],
    ),
    (
        "java/nio/charset/CharacterCodingException",
        &["java/io/IOException"],
    ),
    (
        "java/nio/charset/MalformedInputException",
        &["java/nio/charset/CharacterCodingException"],
    ),
    (
        "java/nio/charset/UnmappableCharacterException",
        &["java/nio/charset/CharacterCodingException"],
    ),
    (
        "java/nio/charset/UnsupportedCharsetException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/nio/file/AccessDeniedException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/DirectoryNotEmptyException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/FileAlreadyExistsException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/FileSystemException",
        &["java/io/IOException"],
    ),
    (
        "java/nio/file/InvalidPathException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/nio/file/NoSuchFileException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/NotDirectoryException",
        &["java/nio/file/FileSystemException"],
    ),
    (
        "java/nio/file/Path",
        &[
            "java/lang/Object",
            "java/lang/Comparable",
            "java/lang/Iterable",
            "java/nio/file/Watchable",
        ],
    ),
    ("java/nio/file/Watchable", &["java/lang/Object"]),
    (
        "java/security/GeneralSecurityException",
        &["java/lang/Exception"],
    ),
    (
        "java/security/InvalidKeyException",
        &["java/security/KeyException"],
    ),
    (
        "java/security/KeyException",
        &["java/security/GeneralSecurityException"],
    ),
    (
        "java/security/NoSuchAlgorithmException",
        &["java/security/GeneralSecurityException"],
    ),
    (
        "java/security/SignatureException",
        &["java/security/GeneralSecurityException"],
    ),
    (
        "java/security/cert/CertificateException",
        &["java/security/GeneralSecurityException"],
    ),
    ("java/sql/BatchUpdateException", &["java/sql/SQLException"]),
    (
        "java/sql/SQLException",
        &["java/lang/Exception", "java/lang/Iterable"],
    ),
    (
        "java/sql/SQLNonTransientException",
        &["java/sql/SQLException"],
    ),
    (
        "java/sql/SQLTimeoutException",
        &["java/sql/SQLTransientException"],
    ),
    ("java/sql/SQLTransientException", &["java/sql/SQLException"]),
    ("java/text/ParseException", &["java/lang/Exception"]),
    (
        "java/time/Duration",
        &[
            "java/lang/Object",
            "java/time/temporal/TemporalAmount",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/Instant",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/LocalDate",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/time/chrono/ChronoLocalDate",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/LocalDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/time/chrono/ChronoLocalDateTime",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/LocalTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/OffsetDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/OffsetTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/Period",
        &[
            "java/lang/Object",
            "java/time/chrono/ChronoPeriod",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/ZoneId",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/time/ZoneOffset",
        &[
            "java/time/ZoneId",
            "java/time/temporal/TemporalAccessor",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/ZonedDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/chrono/ChronoZonedDateTime",
            "java/io/Serializable",
        ],
    ),
    (
        "java/time/chrono/ChronoLocalDate",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/time/chrono/ChronoLocalDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/time/temporal/TemporalAdjuster",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/time/chrono/ChronoPeriod",
        &["java/lang/Object", "java/time/temporal/TemporalAmount"],
    ),
    (
        "java/time/chrono/ChronoZonedDateTime",
        &[
            "java/lang/Object",
            "java/time/temporal/Temporal",
            "java/lang/Comparable",
        ],
    ),
    (
        "java/time/temporal/Temporal",
        &["java/lang/Object", "java/time/temporal/TemporalAccessor"],
    ),
    ("java/time/temporal/TemporalAccessor", &["java/lang/Object"]),
    ("java/time/temporal/TemporalAdjuster", &["java/lang/Object"]),
    ("java/time/temporal/TemporalAmount", &["java/lang/Object"]),
    (
        "java/util/AbstractCollection",
        &["java/lang/Object", "java/util/Collection"],
    ),
    (
        "java/util/AbstractList",
        &["java/util/AbstractCollection", "java/util/List"],
    ),
    (
        "java/util/AbstractMap",
        &["java/lang/Object", "java/util/Map"],
    ),
    (
        "java/util/AbstractQueue",
        &["java/util/AbstractCollection", "java/util/Queue"],
    ),
    (
        "java/util/AbstractSequentialList",
        &["java/util/AbstractList"],
    ),
    (
        "java/util/AbstractSet",
        &["java/util/AbstractCollection", "java/util/Set"],
    ),
    (
        "java/util/ArrayDeque",
        &[
            "java/util/AbstractCollection",
            "java/util/Deque",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/ArrayList",
        &[
            "java/util/AbstractList",
            "java/util/List",
            "java/util/RandomAccess",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/Collection",
        &["java/lang/Object", "java/lang/Iterable"],
    ),
    ("java/util/Comparator", &["java/lang/Object"]),
    (
        "java/util/ConcurrentModificationException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/Deque",
        &[
            "java/lang/Object",
            "java/util/Queue",
            "java/util/SequencedCollection",
        ],
    ),
    ("java/util/Dictionary", &["java/lang/Object"]),
    (
        "java/util/EmptyStackException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/EnumMap",
        &[
            "java/util/AbstractMap",
            "java/io/Serializable",
            "java/lang/Cloneable",
        ],
    ),
    (
        "java/util/EnumSet",
        &[
            "java/util/AbstractSet",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    ("java/util/Enumeration", &["java/lang/Object"]),
    ("java/util/EventListener", &["java/lang/Object"]),
    (
        "java/util/HashMap",
        &[
            "java/util/AbstractMap",
            "java/util/Map",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/HashSet",
        &[
            "java/util/AbstractSet",
            "java/util/Set",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/Hashtable",
        &[
            "java/util/Dictionary",
            "java/util/Map",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/IdentityHashMap",
        &[
            "java/util/AbstractMap",
            "java/util/Map",
            "java/io/Serializable",
            "java/lang/Cloneable",
        ],
    ),
    (
        "java/util/InputMismatchException",
        &["java/util/NoSuchElementException"],
    ),
    ("java/util/Iterator", &["java/lang/Object"]),
    (
        "java/util/LinkedHashMap",
        &["java/util/HashMap", "java/util/SequencedMap"],
    ),
    (
        "java/util/LinkedHashSet",
        &[
            "java/util/HashSet",
            "java/util/SequencedSet",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/LinkedList",
        &[
            "java/util/AbstractSequentialList",
            "java/util/List",
            "java/util/Deque",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/List",
        &["java/lang/Object", "java/util/SequencedCollection"],
    ),
    (
        "java/util/ListIterator",
        &["java/lang/Object", "java/util/Iterator"],
    ),
    ("java/util/Map", &["java/lang/Object"]),
    (
        "java/util/MissingResourceException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/NavigableMap",
        &["java/lang/Object", "java/util/SortedMap"],
    ),
    (
        "java/util/NavigableSet",
        &["java/lang/Object", "java/util/SortedSet"],
    ),
    (
        "java/util/NoSuchElementException",
        &["java/lang/RuntimeException"],
    ),
    ("java/util/Optional", &["java/lang/Object"]),
    (
        "java/util/PriorityQueue",
        &["java/util/AbstractQueue", "java/io/Serializable"],
    ),
    ("java/util/Properties", &["java/util/Hashtable"]),
    (
        "java/util/Queue",
        &["java/lang/Object", "java/util/Collection"],
    ),
    ("java/util/RandomAccess", &["java/lang/Object"]),
    (
        "java/util/SequencedCollection",
        &["java/lang/Object", "java/util/Collection"],
    ),
    (
        "java/util/SequencedMap",
        &["java/lang/Object", "java/util/Map"],
    ),
    (
        "java/util/SequencedSet",
        &[
            "java/lang/Object",
            "java/util/SequencedCollection",
            "java/util/Set",
        ],
    ),
    (
        "java/util/Set",
        &["java/lang/Object", "java/util/Collection"],
    ),
    (
        "java/util/SortedMap",
        &["java/lang/Object", "java/util/SequencedMap"],
    ),
    (
        "java/util/SortedSet",
        &[
            "java/lang/Object",
            "java/util/Set",
            "java/util/SequencedSet",
        ],
    ),
    ("java/util/Stack", &["java/util/Vector"]),
    (
        "java/util/TooManyListenersException",
        &["java/lang/Exception"],
    ),
    (
        "java/util/TreeMap",
        &[
            "java/util/AbstractMap",
            "java/util/NavigableMap",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/TreeSet",
        &[
            "java/util/AbstractSet",
            "java/util/NavigableSet",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/Vector",
        &[
            "java/util/AbstractList",
            "java/util/List",
            "java/util/RandomAccess",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/WeakHashMap",
        &["java/util/AbstractMap", "java/util/Map"],
    ),
    (
        "java/util/concurrent/AbstractExecutorService",
        &["java/lang/Object", "java/util/concurrent/ExecutorService"],
    ),
    (
        "java/util/concurrent/ArrayBlockingQueue",
        &[
            "java/util/AbstractQueue",
            "java/util/concurrent/BlockingQueue",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/BlockingDeque",
        &[
            "java/lang/Object",
            "java/util/concurrent/BlockingQueue",
            "java/util/Deque",
        ],
    ),
    (
        "java/util/concurrent/BlockingQueue",
        &["java/lang/Object", "java/util/Queue"],
    ),
    (
        "java/util/concurrent/BrokenBarrierException",
        &["java/lang/Exception"],
    ),
    ("java/util/concurrent/Callable", &["java/lang/Object"]),
    (
        "java/util/concurrent/CancellationException",
        &["java/lang/IllegalStateException"],
    ),
    (
        "java/util/concurrent/CompletableFuture",
        &[
            "java/lang/Object",
            "java/util/concurrent/Future",
            "java/util/concurrent/CompletionStage",
        ],
    ),
    (
        "java/util/concurrent/CompletionException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/concurrent/CompletionStage",
        &["java/lang/Object"],
    ),
    (
        "java/util/concurrent/ConcurrentHashMap",
        &[
            "java/util/AbstractMap",
            "java/util/concurrent/ConcurrentMap",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentLinkedDeque",
        &[
            "java/util/AbstractCollection",
            "java/util/Deque",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentLinkedQueue",
        &[
            "java/util/AbstractQueue",
            "java/util/Queue",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentMap",
        &["java/lang/Object", "java/util/Map"],
    ),
    (
        "java/util/concurrent/ConcurrentNavigableMap",
        &[
            "java/lang/Object",
            "java/util/concurrent/ConcurrentMap",
            "java/util/NavigableMap",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentSkipListMap",
        &[
            "java/util/AbstractMap",
            "java/util/concurrent/ConcurrentNavigableMap",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/ConcurrentSkipListSet",
        &[
            "java/util/AbstractSet",
            "java/util/NavigableSet",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/CopyOnWriteArrayList",
        &[
            "java/lang/Object",
            "java/util/List",
            "java/util/RandomAccess",
            "java/lang/Cloneable",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/CopyOnWriteArraySet",
        &["java/util/AbstractSet", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/Delayed",
        &["java/lang/Object", "java/lang/Comparable"],
    ),
    (
        "java/util/concurrent/ExecutionException",
        &["java/lang/Exception"],
    ),
    ("java/util/concurrent/Executor", &["java/lang/Object"]),
    (
        "java/util/concurrent/ExecutorService",
        &[
            "java/lang/Object",
            "java/util/concurrent/Executor",
            "java/lang/AutoCloseable",
        ],
    ),
    (
        "java/util/concurrent/ForkJoinPool",
        &["java/util/concurrent/AbstractExecutorService"],
    ),
    ("java/util/concurrent/Future", &["java/lang/Object"]),
    (
        "java/util/concurrent/FutureTask",
        &["java/lang/Object", "java/util/concurrent/RunnableFuture"],
    ),
    (
        "java/util/concurrent/LinkedBlockingQueue",
        &[
            "java/util/AbstractQueue",
            "java/util/concurrent/BlockingQueue",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/RejectedExecutionException",
        &["java/lang/RuntimeException"],
    ),
    (
        "java/util/concurrent/RunnableFuture",
        &[
            "java/lang/Object",
            "java/lang/Runnable",
            "java/util/concurrent/Future",
        ],
    ),
    (
        "java/util/concurrent/RunnableScheduledFuture",
        &[
            "java/lang/Object",
            "java/util/concurrent/RunnableFuture",
            "java/util/concurrent/ScheduledFuture",
        ],
    ),
    (
        "java/util/concurrent/ScheduledExecutorService",
        &["java/lang/Object", "java/util/concurrent/ExecutorService"],
    ),
    (
        "java/util/concurrent/ScheduledFuture",
        &[
            "java/lang/Object",
            "java/util/concurrent/Delayed",
            "java/util/concurrent/Future",
        ],
    ),
    (
        "java/util/concurrent/ScheduledThreadPoolExecutor",
        &[
            "java/util/concurrent/ThreadPoolExecutor",
            "java/util/concurrent/ScheduledExecutorService",
        ],
    ),
    (
        "java/util/concurrent/ThreadPoolExecutor",
        &["java/util/concurrent/AbstractExecutorService"],
    ),
    (
        "java/util/concurrent/TimeoutException",
        &["java/lang/Exception"],
    ),
    (
        "java/util/concurrent/atomic/AtomicBoolean",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/atomic/AtomicInteger",
        &["java/lang/Number", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/atomic/AtomicLong",
        &["java/lang/Number", "java/io/Serializable"],
    ),
    (
        "java/util/concurrent/atomic/AtomicReference",
        &["java/lang/Object", "java/io/Serializable"],
    ),
    ("java/util/concurrent/locks/Lock", &["java/lang/Object"]),
    (
        "java/util/concurrent/locks/ReadWriteLock",
        &["java/lang/Object"],
    ),
    (
        "java/util/concurrent/locks/ReentrantLock",
        &[
            "java/lang/Object",
            "java/util/concurrent/locks/Lock",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/concurrent/locks/ReentrantReadWriteLock",
        &[
            "java/lang/Object",
            "java/util/concurrent/locks/ReadWriteLock",
            "java/io/Serializable",
        ],
    ),
    (
        "java/util/regex/PatternSyntaxException",
        &["java/lang/IllegalArgumentException"],
    ),
    (
        "java/util/zip/DataFormatException",
        &["java/lang/Exception"],
    ),
    ("java/util/zip/ZipException", &["java/io/IOException"]),
];

pub(crate) fn platform_parents(java_release: u16, name: &[u8]) -> Option<&'static [&'static str]> {
    let parents = match java_release {
        8 => JAVA8_DIRECT_PARENTS,
        23 => JAVA23_DIRECT_PARENTS,
        _ => return None,
    };
    let index = parents
        .binary_search_by(|(class, _)| class.as_bytes().cmp(name))
        .ok()?;
    Some(parents[index].1)
}

#[cfg(test)]
mod relation_ordering_tests {
    use super::reference_assignable;
    use crate::report::{ReferenceRelation, ReferenceRelationInput};

    fn site(
        bci: u32,
        relation: ReferenceRelation,
        source: &str,
        target: &str,
    ) -> ReferenceRelationInput {
        ReferenceRelationInput {
            relation,
            bci,
            source: source.to_owned(),
            target: target.to_owned(),
        }
    }

    /// N3 ordering adjudication: `List -> Collection` is a canonical-row pair, so the previous
    /// order — canonical rows consulted first — returned `true` before this exact site's own
    /// walk outcome was read, and the first assertion fails under it (F2's production-reachable
    /// conflict forms: a snapshot-shadowed platform name, an uncertain loader chain, a walk the
    /// environment declines all left the static cast standing against the environment's own
    /// answer). The reversed order pins the facts by strength: a matched negative refuses
    /// decisively, a matched positive carries the answer, and only a site no relation states
    /// falls to the static rows.
    #[test]
    fn matched_site_relation_decides_before_the_canonical_rows() {
        let missing = [site(
            17,
            ReferenceRelation::Missing,
            "java.util.List",
            "java.util.Collection",
        )];
        assert!(
            !reference_assignable(8, "java.util.List", "java.util.Collection", 17, &missing),
            "the walk's Missing at this exact site refuses the table-covered pair"
        );
        let proved = [site(
            17,
            ReferenceRelation::PlatformContract { java_release: 8 },
            "java.util.List",
            "java.util.Collection",
        )];
        assert!(reference_assignable(
            8,
            "java.util.List",
            "java.util.Collection",
            17,
            &proved
        ));
        // A site no relation states keeps the canonical floor: the walk outcome names BCI 17,
        // this query is BCI 21.
        assert!(reference_assignable(
            8,
            "java.util.List",
            "java.util.Collection",
            21,
            &missing
        ));
    }

    /// The canonical rows are release-8 receipts (`widening-row-sources`, the javap
    /// transcription of Corretto 1.8.0_432 `rt.jar`); no other release has one, so a caller
    /// with a live release context gates the floor on 8 and a release-23 site answers from the
    /// structural facts and the proved walk alone.
    #[test]
    fn the_canonical_floor_answers_release_8_only() {
        assert!(reference_assignable(
            8,
            "java.util.List",
            "java.util.Collection",
            3,
            &[]
        ));
        assert!(!reference_assignable(
            23,
            "java.util.List",
            "java.util.Collection",
            3,
            &[]
        ));
        // The structural head is release-independent.
        assert!(reference_assignable(
            23,
            "java.util.List",
            "java.util.List",
            3,
            &[]
        ));
    }

    #[test]
    fn platform_parent_tables_are_strictly_sorted_and_resolve_throwables() {
        for table in [super::JAVA8_DIRECT_PARENTS, super::JAVA23_DIRECT_PARENTS] {
            for pair in table.windows(2) {
                assert!(
                    pair[0].0.as_bytes() < pair[1].0.as_bytes(),
                    "platform parent table out of order: {:?} >= {:?}",
                    pair[0].0,
                    pair[1].0
                );
            }
        }
        for release in [8_u16, 23] {
            assert_eq!(
                super::platform_parents(release, b"java/io/IOException"),
                Some(&["java/lang/Exception"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/io/FileNotFoundException"),
                Some(&["java/io/IOException"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/nio/file/FileSystemException"),
                Some(&["java/io/IOException"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/sql/SQLException"),
                Some(&["java/lang/Exception", "java/lang/Iterable"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/text/ParseException"),
                Some(&["java/lang/Exception"][..])
            );
        }
    }

    #[test]
    fn platform_parent_tables_satisfy_closure_dag_depth_purity_and_release_isolation() {
        use std::collections::{BTreeMap, BTreeSet};

        const FORBIDDEN_PREFIXES: &[&str] = &["sun/", "com/sun/", "jdk/"];

        fn dfs_max_depth<'a>(
            node: &'a str,
            graph: &BTreeMap<&'a str, &'a [&'a str]>,
            visiting: &mut BTreeSet<&'a str>,
            memo: &mut BTreeMap<&'a str, usize>,
        ) -> usize {
            if let Some(&depth) = memo.get(node) {
                return depth;
            }
            assert!(
                visiting.insert(node),
                "cycle detected in platform parent table involving `{node}`"
            );
            let parents = graph
                .get(node)
                .copied()
                .unwrap_or_else(|| panic!("parent `{node}` missing from table"));
            let depth = if node == "java/lang/Object" {
                assert!(
                    parents.is_empty(),
                    "`java/lang/Object` must declare empty direct parents, got {parents:?}"
                );
                0
            } else {
                assert!(
                    !parents.is_empty(),
                    "non-Object node `{node}` must declare at least one direct parent"
                );
                parents
                    .iter()
                    .map(|parent| 1 + dfs_max_depth(parent, graph, visiting, memo))
                    .max()
                    .expect("non-empty parents")
            };
            visiting.remove(node);
            memo.insert(node, depth);
            depth
        }

        for (release, table) in [
            (8_u16, super::JAVA8_DIRECT_PARENTS),
            (23_u16, super::JAVA23_DIRECT_PARENTS),
        ] {
            // 1. Strictly sorted by raw UTF-8 bytes and duplicate-free.
            for pair in table.windows(2) {
                assert!(
                    pair[0].0.as_bytes() < pair[1].0.as_bytes(),
                    "JDK {release} table out of byte order or duplicate: {:?} >= {:?}",
                    pair[0].0,
                    pair[1].0
                );
            }

            // 2. Build lookup map, verify binary search, no forbidden internal prefixes,
            //    and no duplicate parents in a row.
            let mut graph = BTreeMap::new();
            for &(class, parents) in table {
                assert!(
                    !FORBIDDEN_PREFIXES
                        .iter()
                        .any(|prefix| class.starts_with(prefix)),
                    "JDK {release} table contains forbidden internal class `{class}`"
                );
                assert_eq!(
                    super::platform_parents(release, class.as_bytes()),
                    Some(parents),
                    "binary search failed for JDK {release} entry `{class}`"
                );
                let mut row_seen = BTreeSet::new();
                for &parent in parents {
                    assert!(
                        !FORBIDDEN_PREFIXES
                            .iter()
                            .any(|prefix| parent.starts_with(prefix)),
                        "JDK {release} row `{class}` references forbidden internal parent `{parent}`"
                    );
                    assert!(
                        row_seen.insert(parent),
                        "JDK {release} row `{class}` repeats direct parent `{parent}`"
                    );
                }
                assert!(
                    graph.insert(class, parents).is_none(),
                    "JDK {release} table duplicates key `{class}`"
                );
            }

            // 3. Total closure to `java/lang/Object => &[]`, DAG acyclicity, and max depth <= 7
            //    strictly below `SNAPSHOT_HIERARCHY_WALK_DEPTH`.
            assert_eq!(
                graph.get("java/lang/Object").copied(),
                Some(&[][..]),
                "JDK {release} table must terminate at `java/lang/Object => &[]`"
            );
            for (&class, &parents) in &graph {
                for &parent in parents {
                    assert!(
                        graph.contains_key(parent),
                        "JDK {release} row `{class}` references parent `{parent}` absent from table"
                    );
                }
            }
            let mut visiting = BTreeSet::new();
            let mut memo = BTreeMap::new();
            let mut max_depth = 0;
            for &class in graph.keys() {
                let depth = dfs_max_depth(class, &graph, &mut visiting, &mut memo);
                max_depth = max_depth.max(depth);
            }
            assert!(
                max_depth <= 7
                    && (max_depth as u64) < crate::source_proof::SNAPSHOT_HIERARCHY_WALK_DEPTH,
                "JDK {release} table max path depth {max_depth} must be <= 7 and < SNAPSHOT_HIERARCHY_WALK_DEPTH ({})",
                crate::source_proof::SNAPSHOT_HIERARCHY_WALK_DEPTH
            );
        }

        // 4. Shared core rows present in both JDK 8 and JDK 23.
        for release in [8_u16, 23] {
            assert_eq!(
                super::platform_parents(release, b"java/io/StringReader"),
                Some(&["java/io/Reader"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/io/StringWriter"),
                Some(&["java/io/Writer"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/io/ByteArrayInputStream"),
                Some(&["java/io/InputStream"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/math/BigInteger"),
                Some(&["java/lang/Number", "java/lang/Comparable"][..])
            );
            assert_eq!(
                super::platform_parents(release, b"java/util/concurrent/atomic/AtomicInteger"),
                Some(&["java/lang/Number", "java/io/Serializable"][..])
            );
            // Out-of-table controls remain absent in both releases.
            for absent in [
                b"java/util/Date".as_slice(),
                b"java/util/UUID",
                b"java/util/concurrent/atomic/DoubleAdder",
                b"java/lang/Thread$State",
                b"javax/swing/text/Segment",
            ] {
                assert_eq!(
                    super::platform_parents(release, absent),
                    None,
                    "JDK {release} should not synthesize out-of-table class `{}`",
                    String::from_utf8_lossy(absent)
                );
            }
        }

        // 5. Release 8 vs Release 23 version isolation (no cross-version bleed).
        for jdk23_only in [
            b"java/util/SequencedCollection".as_slice(),
            b"java/util/SequencedSet",
            b"java/util/SequencedMap",
            b"java/lang/invoke/TypeDescriptor",
            b"java/lang/invoke/TypeDescriptor$OfField",
            b"java/lang/constant/Constable",
            b"java/lang/constant/ConstantDesc",
        ] {
            assert_eq!(
                super::platform_parents(8, jdk23_only),
                None,
                "JDK 23-only type `{}` must not appear in JDK 8 table",
                String::from_utf8_lossy(jdk23_only)
            );
            assert!(
                super::platform_parents(23, jdk23_only).is_some(),
                "JDK 23 type `{}` must appear in JDK 23 table",
                String::from_utf8_lossy(jdk23_only)
            );
        }
        assert_eq!(
            super::platform_parents(8, b"java/util/List"),
            Some(&["java/lang/Object", "java/util/Collection"][..])
        );
        assert_eq!(
            super::platform_parents(23, b"java/util/List"),
            Some(&["java/lang/Object", "java/util/SequencedCollection"][..])
        );
        assert!(
            !super::platform_parents(8, b"java/lang/Class")
                .unwrap()
                .contains(&"java/lang/invoke/TypeDescriptor$OfField")
        );
        assert!(
            super::platform_parents(23, b"java/lang/Class")
                .unwrap()
                .contains(&"java/lang/invoke/TypeDescriptor$OfField")
        );
        assert!(
            !super::platform_parents(8, b"java/util/concurrent/ExecutorService")
                .unwrap()
                .contains(&"java/lang/AutoCloseable")
        );
        assert!(
            super::platform_parents(23, b"java/util/concurrent/ExecutorService")
                .unwrap()
                .contains(&"java/lang/AutoCloseable")
        );

        // Unpinned intermediate releases remain unserved by platform_parents.
        for release in [11_u16, 17, 21] {
            assert_eq!(
                super::platform_parents(release, b"java/io/StringReader"),
                None
            );
        }
    }
}

#[cfg(test)]
mod copy_domain_propagation_tests {
    use super::{collect_local_sources, propagate_copy_domains};
    use jarde_reader::budget::{Budget, Limits};
    use std::collections::{BTreeMap, BTreeSet};

    fn test_budget() -> Budget {
        Budget::new(Limits {
            ir_items: 10_000,
            ir_edges: 10_000,
            analysis_steps: 50_000,
            elapsed_millis: 30_000,
            ..Limits::default()
        })
    }

    fn max_array_rank(domain: &BTreeSet<String>) -> usize {
        domain
            .iter()
            .map(|ty| crate::names::peel_array_brackets(ty).1)
            .max()
            .unwrap_or(0)
    }

    /// Regression 1 (Slot-reuse cycle matching `SendMessage#appendHeaders`):
    /// `(8 --(1)--> 7)` + `(8 --(0)--> 7)` forms a nonzero-weight undirected cycle.
    /// Propagation must terminate immediately with a tiny bounded domain (max rank <= 2),
    /// never diverging to 255 array dimensions.
    #[test]
    fn slot_reuse_cycle_is_bounded_and_does_not_diverge() {
        let copies = vec![(8, 158, 1, 7, 164), (8, 348, 0, 7, 364)];
        let mut domains = BTreeMap::from([
            (
                7,
                BTreeSet::from(["java.lang.Object".to_owned(), "java.lang.String".to_owned()]),
            ),
            (
                8,
                BTreeSet::from([
                    "java.lang.Object".to_owned(),
                    "java.lang.String".to_owned(),
                    "java.lang.String[]".to_owned(),
                ]),
            ),
        ]);
        let mut budget = test_budget();
        propagate_copy_domains(&copies, &mut domains, &mut budget).expect("bounded propagation");
        for slot in [7, 8] {
            let domain = &domains[&slot];
            assert!(
                max_array_rank(domain) <= 2,
                "slot {slot} diverged: {domain:?}"
            );
            assert!(
                domain.len() <= 6,
                "slot {slot} exploded to {} entries: {domain:?}",
                domain.len()
            );
        }
        assert!(
            budget.usage().ir_items < 50,
            "ir_items must stay tiny, got {}",
            budget.usage().ir_items
        );
        assert!(
            budget.usage().analysis_steps < 500,
            "analysis_steps must stay tiny, got {}",
            budget.usage().analysis_steps
        );

        // Positive-weight self-loop `(8 --(1)--> 8)` must also be classified Inconsistent and
        // stay bounded instead of diverging to 255 dimensions.
        let self_loop = vec![(8, 10, 1, 8, 20)];
        let mut self_domains =
            BTreeMap::from([(8, BTreeSet::from(["java.lang.String[]".to_owned()]))]);
        let mut self_budget = test_budget();
        propagate_copy_domains(&self_loop, &mut self_domains, &mut self_budget)
            .expect("self-loop propagation terminates");
        assert!(
            max_array_rank(&self_domains[&8]) <= 2,
            "self-loop diverged: {:?}",
            self_domains[&8]
        );
        assert!(self_domains[&8].contains("java.lang.String"));
        assert!(self_domains[&8].contains("java.lang.String[]"));
        assert!(self_domains[&8].contains("java.lang.String[][]"));
    }

    /// Regression 2 (Fan-out on Consistent component):
    /// `A = null; B = A; C = A[0]; useString(C); return B.length;`
    /// Edges: `A(1) --(0)--> B(2)` and `A(1) --(1)--> C(3)`.
    #[test]
    fn consistent_fan_out_propagates_lifted_array_type_to_sibling() {
        let copies = vec![(1, 10, 0, 2, 12), (1, 20, 1, 3, 24)];
        let mut domains = BTreeMap::from([
            (1, BTreeSet::from(["java.lang.Object".to_owned()])),
            (2, BTreeSet::from(["java.lang.Object".to_owned()])),
            (3, BTreeSet::from(["java.lang.String".to_owned()])),
        ]);
        let mut budget = test_budget();
        propagate_copy_domains(&copies, &mut domains, &mut budget).expect("consistent fan-out");
        assert!(
            domains[&1].contains("java.lang.String[]"),
            "slot A missing String[]: {:?}",
            domains[&1]
        );
        assert!(
            domains[&2].contains("java.lang.String[]"),
            "slot B missing String[]: {:?}",
            domains[&2]
        );
    }

    /// Regression 3 (Zigzag on Consistent component, plus component isolation):
    /// `3 <--(1)-- 1 --(0)--> 2 <--(1)-- 4` must lift `"java.lang.String"` at slot 3
    /// to `"java.lang.String[][]"` at slot 4, even when an unrelated inconsistent slot-reuse
    /// component exists in the same method.
    #[test]
    fn consistent_zigzag_preserves_multi_hop_array_rank_with_component_isolation() {
        let copies = vec![
            // Consistent zigzag component: slots {1, 2, 3, 4}
            (1, 10, 1, 3, 12),
            (1, 20, 0, 2, 22),
            (4, 30, 1, 2, 32),
            // Separate inconsistent slot-reuse component: slots {7, 8}
            (8, 100, 1, 7, 104),
            (8, 200, 0, 7, 204),
        ];
        let mut domains = BTreeMap::from([
            (3, BTreeSet::from(["java.lang.String".to_owned()])),
            (7, BTreeSet::from(["java.lang.String".to_owned()])),
            (8, BTreeSet::from(["java.lang.String[]".to_owned()])),
        ]);
        let mut budget = test_budget();
        propagate_copy_domains(&copies, &mut domains, &mut budget)
            .expect("multi-component propagation");
        assert!(
            domains[&1].contains("java.lang.String[]"),
            "slot 1: {:?}",
            domains.get(&1)
        );
        assert!(
            domains[&2].contains("java.lang.String[]"),
            "slot 2: {:?}",
            domains.get(&2)
        );
        assert!(
            domains[&4].contains("java.lang.String[][]"),
            "slot 4 must receive String[][]: {:?}",
            domains.get(&4)
        );
        assert!(
            max_array_rank(&domains[&7]) <= 2 && max_array_rank(&domains[&8]) <= 2,
            "inconsistent component must remain bounded: 7={:?}, 8={:?}",
            domains[&7],
            domains[&8]
        );
    }

    /// Regression 4 (Inconsistent component with fan-out):
    /// `(8 --(1)--> 7)` + `(8 --(0)--> 7)` + `(8 --(0)--> 9)` + `(8 --(1)--> 10)`
    /// Phase 2 lifts `7` into `8`, and Phase 3 propagates lifted types along `8 --(0)--> 9`
    /// and forward peels without diverging.
    #[test]
    fn inconsistent_component_phase3_propagates_lift_to_fan_out_without_diverging() {
        let copies = vec![
            (8, 10, 1, 7, 12),
            (8, 20, 0, 7, 22),
            (8, 30, 0, 9, 32),
            (8, 40, 1, 10, 42),
        ];
        let mut domains = BTreeMap::from([
            (7, BTreeSet::from(["java.lang.String".to_owned()])),
            (8, BTreeSet::from(["java.lang.Object".to_owned()])),
            (9, BTreeSet::from(["java.lang.Object".to_owned()])),
        ]);
        let mut budget = test_budget();
        propagate_copy_domains(&copies, &mut domains, &mut budget)
            .expect("inconsistent fan-out propagation");
        assert!(
            domains[&9].contains("java.lang.String[]"),
            "Phase 3 must propagate String[] to fan-out slot 9: {:?}",
            domains[&9]
        );
        assert!(
            domains[&10].contains("java.lang.String"),
            "Phase 3 must forward-peel String[] to slot 10: {:?}",
            domains.get(&10)
        );
        for slot in [7, 8, 9, 10] {
            let domain = &domains[&slot];
            assert!(
                max_array_rank(domain) <= 1,
                "slot {slot} must stay bounded at rank <= 1: {domain:?}"
            );
        }
    }

    /// Regression 5 (`local_sources` active-path positive-cycle guard + polynomial diamond DAG):
    /// - Positive-weight cycles cut on the first back-edge instead of spinning 0..=255.
    /// - Deep diamond phi DAGs remain polynomial via `seen`.
    /// - Acyclic multi-projection DAGs still preserve every distinct simple projection.
    #[test]
    fn local_sources_cuts_positive_cycles_and_keeps_diamond_dags_polynomial() {
        // 5a: Stack-only positive cycle: 1 --(peel=1)--> 2, 2 --(peel=0)--> 1, 2 --(peel=0)--> 3(load)
        let reads = BTreeMap::from([(3_u32, (7_u16, 10_u32))]);
        let flows = BTreeMap::from([
            (1_u32, vec![(2_u32, 1_u8)]),
            (2_u32, vec![(1_u32, 0), (3_u32, 0)]),
        ]);
        let mut budget = test_budget();
        let origins =
            collect_local_sources(1_u32, &reads, &flows, &mut budget).expect("cycle terminates");
        assert_eq!(origins, BTreeSet::from([(7_u16, 10_u32, 1_u8)]));
        assert!(
            budget.usage().analysis_steps < 20,
            "positive cycle must cut immediately, took {} steps",
            budget.usage().analysis_steps
        );

        // 5b: Direct positive self-loop: 1 --(peel=1)--> 1 and 1 --(peel=0)--> 2(load)
        let self_reads = BTreeMap::from([(2_u32, (4_u16, 8_u32))]);
        let self_flows = BTreeMap::from([(1_u32, vec![(1_u32, 1_u8), (2_u32, 0)])]);
        let mut self_budget = test_budget();
        let self_origins = collect_local_sources(1_u32, &self_reads, &self_flows, &mut self_budget)
            .expect("self-loop terminates");
        assert_eq!(self_origins, BTreeSet::from([(4_u16, 8_u32, 0_u8)]));
        assert!(
            self_budget.usage().analysis_steps < 15,
            "self-loop must cut immediately, took {} steps",
            self_budget.usage().analysis_steps
        );

        // 5c: 40-deep diamond phi DAG (2^40 paths without `seen`): must stay O(N).
        let mut diamond_flows = BTreeMap::<u32, Vec<(u32, u8)>>::new();
        let levels = 40_u32;
        for level in 0..levels {
            let join = level * 3;
            let left = join + 1;
            let right = join + 2;
            let next_join = (level + 1) * 3;
            diamond_flows.insert(join, vec![(left, 0), (right, 0)]);
            diamond_flows.insert(left, vec![(next_join, 0)]);
            diamond_flows.insert(right, vec![(next_join, 0)]);
        }
        let leaf = levels * 3;
        let diamond_reads = BTreeMap::from([(leaf, (2_u16, 99_u32))]);
        let mut diamond_budget = test_budget();
        let diamond_origins =
            collect_local_sources(0_u32, &diamond_reads, &diamond_flows, &mut diamond_budget)
                .expect("diamond DAG finishes in polynomial time");
        assert_eq!(diamond_origins, BTreeSet::from([(2_u16, 99_u32, 0_u8)]));
        assert!(
            diamond_budget.usage().analysis_steps < 500,
            "40-deep diamond DAG must stay polynomial, took {} steps",
            diamond_budget.usage().analysis_steps
        );

        // 5d: Acyclic multi-projection DAG preserves both projections after unwinding active_path.
        let dag_reads = BTreeMap::from([(3_u32, (5_u16, 42_u32))]);
        let dag_flows = BTreeMap::from([
            (1_u32, vec![(2_u32, 0_u8), (2_u32, 1_u8)]),
            (2_u32, vec![(3_u32, 0_u8)]),
        ]);
        let mut dag_budget = test_budget();
        let dag_origins =
            collect_local_sources(1_u32, &dag_reads, &dag_flows, &mut dag_budget).expect("acyclic");
        assert_eq!(
            dag_origins,
            BTreeSet::from([(5_u16, 42_u32, 0_u8), (5_u16, 42_u32, 1_u8)])
        );
    }
}
