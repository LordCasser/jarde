//! Physical target proof for a Java 8 non-static member constructor.
//!
//! This module knows only the selected target class bytes. The facade selects those bytes from the
//! request's environment; a method recovery consumes the resulting narrow fact, never a class name
//! inferred from `$` or a constructor's first parameter alone.

use crate::class_unit::model::{
    ClassSourceAssemblyContext, MemberCallProof, OuterSuperBridgeProof, OuterSuperCallProof,
};
use crate::source_proof::MemberCaptureProof;
use jarde_jvm::method_ir::{Definition, MethodIr, Slot, SsaTable, ValueId};
use jarde_reader::budget::Budget;
use jarde_reader::budget::CountedBudgetDimension;
use jarde_reader::classfile::{
    ClassMemberFacts, CpEntryFacts, CpEntryKind, DescriptorKind, MethodCodeFacts, attribute_facts,
    class_constant_pool, cp_class_name, cp_entry, descriptor_facts, method_code_facts,
};
use jarde_reader::model::{JvmBytes, PhysicalDefinitionId, PhysicalMethodId};

/// Consume a successful `new@1` verdict only for the exact constructor in the proved family.
/// The rule has already closed the SSA instance, checked qualifier copies, sole consumer,
/// argument dependency/effect order and exception coverage. These physical anchors ensure that
/// its decision is about the selected child and can later be mapped without changing this body.
pub fn prove_family_call_site(
    caller: &PhysicalMethodId,
    ir: &MethodIr,
    record: &crate::init::NewRecord,
    constructor: &PhysicalMethodId,
    child_name: &[u8],
    root_definition: &PhysicalDefinitionId,
    root_name: &[u8],
) -> std::result::Result<MemberCallProof, String> {
    let refuse = |reason: &str| Err(reason.to_owned());
    // javac lowers an unqualified `new Inner()` in Outer to `new; dup; aload_0;
    // invokespecial; areturn`. The implicit current receiver is already non-null, so the
    // explicit discarded-null-check call used for a source-qualified expression is absent.
    // Admit only this entire, side-effect-free return body in the selected root definition.
    if caller.owner == *root_definition
        && caller.name.0 != b"<init>"
        && caller.name.0 != b"<clinit>"
        && ir
            .declaration()
            .is_some_and(|declaration| declaration.access_flags() & 0x0008 == 0)
        && caller.descriptor.0 == [b"()L".as_slice(), child_name, b";"].concat()
        && record.head == 0
        && let Some(code) = ir.code()
        && code.exception_handlers.is_empty()
        && code.exception_handler_count == 0
        && code.instructions.len() == 5
    {
        let [head, copy, receiver, call, returned] = code.instructions.as_slice() else {
            return refuse("implicit member return body has an incomplete instruction shape");
        };
        if head.opcode == 0xbb
            && head.bci == record.head
            && copy.opcode == 0x59
            && receiver.opcode == 0x2a
            && call.opcode == 0xb7
            && returned.opcode == 0xb0
            && matches!(cp_entry(ir.constant_pool(), call.constant_pool_index.unwrap_or(0)).ok().map(|entry| &entry.kind),
                Some(CpEntryKind::MethodRef { owner, name, descriptor, .. })
                    if owner.0 == child_name
                        && name.0 == constructor.name.0
                        && descriptor.0 == constructor.descriptor.0
                        && descriptor.0 == [b"(L".as_slice(), root_name, b";)V"].concat())
        {
            return Ok(MemberCallProof {
                caller: caller.clone(),
                allocation_bci: head.bci,
                copy_bci: copy.bci,
                qualifier_bci: receiver.bci,
                null_check_bci: receiver.bci,
                null_pop_bci: receiver.bci,
                constructor_bci: call.bci,
                constructor: constructor.clone(),
                ordinary_argument_bcis: Vec::new(),
            });
        }
    }
    if !record.presented {
        return Err(record.refusal.as_ref().map_or_else(
            || "new@1 refused the member allocation without a reason".to_owned(),
            |refusal| format!("{}: {}", refusal.code, refusal.message),
        ));
    }
    let (Some(code), Some(dup), Some(call_bci)) = (ir.code(), record.dup, record.constructor)
    else {
        return refuse("new@1 did not publish complete construction anchors");
    };
    let pool = ir.constant_pool();
    let Some(head_index) = code
        .instructions
        .iter()
        .position(|instruction| instruction.bci == record.head)
    else {
        return refuse("new@1 allocation BCI is absent from the physical method");
    };
    let Some([head, copy, qualifier, qualifier_copy, check, pop]) =
        code.instructions.get(head_index..head_index + 6)
    else {
        return refuse("member allocation lacks the contiguous checked qualifier");
    };
    if head.opcode != 0xbb
        || copy.opcode != 0x59
        || copy.bci != dup
        || qualifier_copy.opcode != 0x59
        || pop.opcode != 0x57
        || !cp_class_name(pool, head.constant_pool_index.unwrap_or(0))
            .is_ok_and(|name| name.0 == child_name)
    {
        return refuse("new@1 anchors do not identify the exact child allocation");
    }
    let Some(call) = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci == call_bci)
    else {
        return refuse("new@1 constructor BCI is absent from the physical method");
    };
    if call.opcode != 0xb7
        || !matches!(cp_entry(pool, call.constant_pool_index.unwrap_or(0)).ok().map(|entry| &entry.kind),
            Some(CpEntryKind::MethodRef { owner, name, descriptor, .. })
                if owner.0 == child_name
                    && name.0 == constructor.name.0 && descriptor.0 == constructor.descriptor.0)
    {
        return refuse("member call does not name the selected physical constructor");
    }
    let check_kind = match check.opcode {
        0xb8 => crate::facts::InvokeKind::Static,
        0xb6 => crate::facts::InvokeKind::Virtual,
        _ => return refuse("member call has no exact early discarded null check"),
    };
    if !matches!(cp_entry(pool, check.constant_pool_index.unwrap_or(0)).ok().map(|entry| &entry.kind),
    Some(CpEntryKind::MethodRef { owner, name, descriptor, .. })
        if crate::facts::is_discarded_null_check(
            check_kind,
            &owner.0,
            &name.0,
            &descriptor.0,
            // The pool entry is a `MethodRef`, never an interface-method
            // reference, so this projection states that fact directly.
            false,
        ))
    {
        return refuse("member call has no exact early discarded null check");
    }
    let Some((&first, ordinary)) = record.arguments.split_first() else {
        return refuse("new@1 did not identify the physical outer argument");
    };
    if first != qualifier_copy.bci
        || ordinary
            .iter()
            .any(|bci| *bci <= pop.bci || *bci >= call_bci)
    {
        return refuse("member call argument anchors do not follow the null check");
    }
    Ok(MemberCallProof {
        caller: caller.clone(),
        allocation_bci: record.head,
        copy_bci: dup,
        qualifier_bci: qualifier.bci,
        null_check_bci: check.bci,
        null_pop_bci: pop.bci,
        constructor_bci: call_bci,
        constructor: constructor.clone(),
        ordinary_argument_bcis: ordinary.to_vec(),
    })
}

pub use crate::member_capture::{
    AnonymousValConstructorPartition, CaptureReadReceiver, local_slot_single_write,
    partition_anonymous_val_constructor, prove_anonymous_capture, prove_family_capture,
    prove_instance_capture, prove_member_capture,
};
use crate::member_capture::{ssa_instruction, value_from_entry_load};

/// Prove a single, exact physical bridge. Requiring a straight-line body also rules out extra
/// effects, hidden exits and a handler whose coverage a source-level call could change.
pub fn prove_outer_super_bridge(
    outer: &ClassMemberFacts,
    superclass: &ClassMemberFacts,
    superclass_definition: &PhysicalDefinitionId,
    bridge: &PhysicalMethodId,
    ir: &MethodIr,
    budget: &mut Budget,
) -> Result<std::result::Result<OuterSuperBridgeProof, String>> {
    let Some(code) = ir.code() else {
        return Ok(Err("bridge bytecode is unavailable".to_owned()));
    };
    prove_outer_super_bridge_body(
        outer,
        superclass,
        superclass_definition,
        bridge,
        ir,
        code,
        budget,
    )
}

pub fn prove_outer_super_bridge_body(
    outer: &ClassMemberFacts,
    superclass: &ClassMemberFacts,
    superclass_definition: &PhysicalDefinitionId,
    bridge: &PhysicalMethodId,
    ir: &MethodIr,
    code: &MethodCodeFacts,
    budget: &mut Budget,
) -> Result<std::result::Result<OuterSuperBridgeProof, String>> {
    let refuse = |reason: &str| Ok(Err(reason.to_owned()));
    budget.poll()?;
    if outer.stopped_at.is_some()
        || outer.methods.len() as u64 != outer.method_count
        || bridge.name.0 == b"<init>"
        || bridge.name.0 == b"<clinit>"
    {
        return refuse("Outer method table or bridge identity is incomplete");
    }
    let definitions: Vec<_> = outer
        .methods
        .iter()
        .filter(|method| {
            method.name.raw().0 == bridge.name.0 && method.descriptor.raw().0 == bridge.descriptor.0
        })
        .collect();
    let [method] = definitions.as_slice() else {
        return refuse("bridge has no unique physical definition in selected Outer");
    };
    if !ir.declaration().is_some_and(|declaration| {
        declaration.identity() == bridge && declaration.class_name().0 == outer.this_class.raw().0
    }) || method.access_flags & (0x1000 | 0x0008) != 0x1008
        || method.access_flags & (0x0400 | 0x0100) != 0
    {
        return refuse("bridge is not the selected Outer synthetic static method");
    }
    let Some(super_name) = outer.super_class.as_ref() else {
        return refuse("Outer has no direct superclass");
    };
    if superclass.stopped_at.is_some()
        || superclass.methods.len() as u64 != superclass.method_count
        || superclass.this_class.raw().0 != super_name.raw().0
        || superclass.access_flags & 0x0200 != 0
    {
        return refuse("selected direct superclass definition is incomplete or mismatched");
    }
    let descriptor = &bridge.descriptor.0;
    let Ok(signature) = descriptor_facts(descriptor, DescriptorKind::Method) else {
        return refuse("bridge descriptor is invalid");
    };
    let Some((receiver, ordinary)) = signature.parameters().split_first() else {
        return refuse("bridge has no Outer receiver parameter");
    };
    if receiver.bytes(descriptor)
        != Some(
            [b"L".as_slice(), &outer.this_class.raw().0, b";"]
                .concat()
                .as_slice(),
        )
    {
        return refuse("bridge first parameter is not the selected Outer");
    }
    let Some(ssa) = ir.ssa() else {
        return refuse("bridge SSA is unavailable");
    };
    if code.stopped_at.is_some()
        || !code.exception_handlers.is_empty()
        || code.instructions.len() != ordinary.len() + 3
    {
        return refuse("bridge has an extra instruction, exit or exception handler");
    }
    let mut slot = 0u16;
    let mut load_values = Vec::with_capacity(ordinary.len() + 1);
    for (index, component) in signature.parameters().iter().enumerate() {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let instruction = &code.instructions[index];
        let Some(load) = ssa_instruction(ssa, instruction.bci) else {
            return refuse("bridge parameter load has no SSA instruction");
        };
        let Some(type_bytes) = component.bytes(descriptor) else {
            return refuse("bridge parameter descriptor span is invalid");
        };
        if !bridge_load_opcode(instruction.opcode, type_bytes)
            || load.reads().len() != 1
            || load.writes().len() != 1
            || load.reads()[0].0 != Slot::Local(slot)
            || !value_from_entry_load(ssa, load.writes()[0].1, Slot::Local(slot), instruction.bci)
        {
            return refuse("bridge does not load its receiver and parameters in descriptor order");
        }
        load_values.push(load.writes()[0].1);
        slot = slot.saturating_add(component.slots());
    }
    let invoke = &code.instructions[ordinary.len() + 1];
    let returns = &code.instructions[ordinary.len() + 2];
    if invoke.opcode != 0xb7
        || !bridge_return_opcode(
            returns.opcode,
            signature.result().and_then(|part| part.bytes(descriptor)),
        )
    {
        return refuse("bridge has no single matching invokespecial and return");
    }
    let Some(call) = ssa_instruction(ssa, invoke.bci) else {
        return refuse("bridge invokespecial has no SSA instruction");
    };
    if call.reads().len() != load_values.len()
        || call
            .reads()
            .iter()
            .map(|(_, value)| *value)
            .ne(load_values.iter().rev().copied())
    {
        return refuse("bridge invokespecial reorders or replaces parameters");
    }
    let Some(exit) = ssa_instruction(ssa, returns.bci) else {
        return refuse("bridge return has no SSA instruction");
    };
    if signature.result().is_some() {
        if call.writes().len() != 1
            || exit.reads().len() != 1
            || call.writes()[0].1 != exit.reads()[0].1
        {
            return refuse("bridge return is not the invokespecial result");
        }
    } else if !call.writes().is_empty() || !exit.reads().is_empty() {
        return refuse("void bridge has an unexpected return value");
    }
    let Some(index) = invoke.constant_pool_index else {
        return refuse("bridge invokespecial has no MethodRef");
    };
    let Ok(entry) = cp_entry(ir.constant_pool(), index) else {
        return refuse("bridge invokespecial MethodRef is unreadable");
    };
    let CpEntryKind::MethodRef {
        owner,
        name,
        descriptor: target_descriptor,
        ..
    } = &entry.kind
    else {
        return refuse("bridge invokespecial does not name a class method");
    };
    let mut expected_target = vec![b'('];
    for parameter in ordinary {
        let Some(bytes) = parameter.bytes(descriptor) else {
            return refuse("bridge target parameter descriptor span is invalid");
        };
        expected_target.extend_from_slice(bytes);
    }
    expected_target.push(b')');
    expected_target.extend_from_slice(
        signature
            .result()
            .and_then(|part| part.bytes(descriptor))
            .unwrap_or(b"V"),
    );
    if owner.0 != super_name.raw().0
        || name.0 == b"<init>"
        || name.0 == b"<clinit>"
        || target_descriptor.0 != expected_target
    {
        return refuse("bridge target is not the direct superclass method with ordered parameters");
    }
    let targets: Vec<_> = superclass
        .methods
        .iter()
        .filter(|method| {
            method.name.raw().0 == name.0 && method.descriptor.raw().0 == target_descriptor.0
        })
        .collect();
    let [target] = targets.as_slice() else {
        return refuse("direct superclass has no unique exact bridge target definition");
    };
    if target.access_flags & (0x0002 | 0x0008 | 0x0400) != 0 {
        return refuse("direct superclass target is private, static or abstract");
    }
    let outer_package = outer
        .this_class
        .raw()
        .0
        .rsplitn(2, |byte| *byte == b'/')
        .nth(1);
    let super_package = superclass
        .this_class
        .raw()
        .0
        .rsplitn(2, |byte| *byte == b'/')
        .nth(1);
    if target.access_flags & (0x0001 | 0x0004) == 0 && outer_package != super_package {
        return refuse("direct superclass target is not accessible from Outer source");
    }
    Ok(Ok(OuterSuperBridgeProof {
        bridge: bridge.clone(),
        outer_name: outer.this_class.raw().clone(),
        invoke_bci: invoke.bci,
        target_method: PhysicalMethodId {
            owner: superclass_definition.clone(),
            name: name.clone(),
            descriptor: target_descriptor.clone(),
        },
        target_owner: owner.clone(),
        target_name: name.clone(),
        target_descriptor: target_descriptor.clone(),
    }))
}

fn bridge_load_opcode(opcode: u8, ty: &[u8]) -> bool {
    let base = match ty.first().copied() {
        Some(b'J') => 0x16,
        Some(b'F') => 0x17,
        Some(b'D') => 0x18,
        Some(b'L' | b'[') => 0x19,
        Some(b'B' | b'C' | b'I' | b'S' | b'Z') => 0x15,
        _ => return false,
    };
    let implicit = match base {
        0x15 => 0x1a,
        0x16 => 0x1e,
        0x17 => 0x22,
        0x18 => 0x26,
        _ => 0x2a,
    };
    opcode == base || (implicit..=implicit + 3).contains(&opcode)
}

fn bridge_return_opcode(opcode: u8, ty: Option<&[u8]>) -> bool {
    match ty.and_then(|ty| ty.first().copied()) {
        None => opcode == 0xb1,
        Some(b'J') => opcode == 0xad,
        Some(b'F') => opcode == 0xae,
        Some(b'D') => opcode == 0xaf,
        Some(b'L' | b'[') => opcode == 0xb0,
        Some(b'B' | b'C' | b'I' | b'S' | b'Z') => opcode == 0xac,
        _ => false,
    }
}

/// Bind one `invokestatic` operand to the *value* read from the certified capture field.
/// SSA operands of an invocation are recorded in pop order, so the receiver is last.
pub fn prove_outer_super_call(
    caller: &PhysicalMethodId,
    ir: &MethodIr,
    capture: &MemberCaptureProof,
    bridge: &OuterSuperBridgeProof,
    call_bci: u32,
    budget: &mut Budget,
) -> Result<std::result::Result<OuterSuperCallProof, String>> {
    let refuse = |reason: &str| Ok(Err(reason.to_owned()));
    budget.poll()?;
    if !ir
        .declaration()
        .is_some_and(|declaration| declaration.identity() == caller)
        || caller.owner != capture.constructor.owner
    {
        return refuse("caller is not a method of the proved member definition");
    }
    let (Some(code), Some(ssa)) = (ir.code(), ir.ssa()) else {
        return refuse("caller code or SSA is unavailable");
    };
    if code.stopped_at.is_some() {
        return refuse("caller bytecode is incomplete");
    }
    let Some(instruction) = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci == call_bci)
    else {
        return refuse("bridge call BCI is absent from the physical caller");
    };
    if instruction.opcode != 0xb8
        || !matches!(instruction.constant_pool_index.and_then(|index| cp_entry(ir.constant_pool(), index).ok()).map(|entry| &entry.kind),
            Some(CpEntryKind::MethodRef { owner, name, descriptor, .. })
                if owner == &bridge.outer_name
                    && name == &bridge.bridge.name && descriptor == &bridge.bridge.descriptor)
    {
        return refuse("call does not name the exact static Outer bridge");
    }
    let Some(call) = ssa_instruction(ssa, call_bci) else {
        return refuse("bridge call has no SSA instruction");
    };
    let Ok(signature) = descriptor_facts(&bridge.bridge.descriptor.0, DescriptorKind::Method)
    else {
        return refuse("bridge descriptor cannot be parsed at call site");
    };
    if call.reads().len() != signature.parameters().len() {
        return refuse("bridge call SSA arity differs from its descriptor");
    }
    let Some(read_value) = call.reads().last().map(|(_, value)| *value) else {
        return refuse("bridge call has no receiver operand");
    };
    let Definition::Instruction {
        bci: capture_read_bci,
        ..
    } = ssa.value(read_value).def()
    else {
        return refuse("bridge receiver is not a direct capture SSA read");
    };
    if !capture.reads.iter().any(|read| {
        read.method == *caller
            && read.bci == *capture_read_bci
            && read.consumer_bcis.contains(&call_bci)
    }) {
        return refuse("bridge receiver comes from another Outer value, not the proved capture");
    }
    let Some(field_read) = ssa_instruction(ssa, *capture_read_bci) else {
        return refuse("capture read SSA instruction is missing");
    };
    if field_read.opcode() != 0xb4
        || field_read.writes().len() != 1
        || field_read.writes()[0].1 != read_value
        || *capture_read_bci >= call_bci
    {
        return refuse("bridge receiver is not the earlier captured Outer field value");
    }
    let mut argument_bcis = Vec::new();
    let mut argument_dependencies = std::collections::BTreeSet::new();
    let mut previous = *capture_read_bci;
    for (_, value) in call.reads().iter().rev().skip(1) {
        let Some(dependencies) =
            ordered_argument_dependencies(ssa, *value, *capture_read_bci, call_bci, budget)?
        else {
            return refuse("bridge argument has an unproved SSA dependency");
        };
        let Some((&first, &last)) = dependencies.first().zip(dependencies.last()) else {
            return refuse("bridge argument has no physical producer after capture");
        };
        if first <= previous
            || last >= call_bci
            || dependencies
                .iter()
                .any(|bci| !argument_dependencies.insert(*bci))
        {
            return refuse("bridge arguments have overlapping or reordered effects");
        }
        previous = last;
        argument_bcis.push(last);
    }
    let Some(read_index) = code
        .instructions
        .iter()
        .position(|instruction| instruction.bci == *capture_read_bci)
    else {
        return refuse("capture read is absent from caller bytecode");
    };
    let Some(call_index) = code
        .instructions
        .iter()
        .position(|instruction| instruction.bci == call_bci)
    else {
        return refuse("bridge call is absent from caller bytecode");
    };
    let Some(argument_instructions) = code.instructions.get(read_index + 1..call_index) else {
        return refuse("bridge argument instruction range is invalid");
    };
    if argument_instructions.len() != argument_dependencies.len()
        || argument_instructions.iter().any(|instruction| {
            !argument_dependencies.contains(&instruction.bci)
                || matches!(
                    instruction.opcode,
                    0x99..=0xa9 | 0xaa | 0xab | 0xc6 | 0xc7 | 0xc8 | 0xc9 | 0xbf
                )
        })
    {
        return refuse("bridge argument range contains an unrelated effect or control-flow exit");
    }
    // Moving the call into the source-level `Outer.super` expression must not move it across a
    // handler boundary. This also keeps any argument effect in the same exception region.
    for bci in std::iter::once(*capture_read_bci).chain(argument_dependencies.iter().copied()) {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if code.exception_handlers.iter().any(|handler| {
            (handler.start_bci <= bci && bci < handler.end_bci)
                != (handler.start_bci <= call_bci && call_bci < handler.end_bci)
        }) {
            return refuse("bridge expression crosses an exception handler boundary");
        }
    }
    Ok(Ok(OuterSuperCallProof {
        caller: caller.clone(),
        call_bci,
        capture_read_bci: *capture_read_bci,
        argument_bcis,
        bridge: bridge.clone(),
    }))
}

fn ordered_argument_dependencies(
    ssa: &SsaTable,
    value: ValueId,
    capture_bci: u32,
    call_bci: u32,
    budget: &mut Budget,
) -> Result<Option<std::collections::BTreeSet<u32>>> {
    let mut pending = vec![value];
    let mut seen = std::collections::HashSet::new();
    let mut dependencies = std::collections::BTreeSet::new();
    while let Some(value) = pending.pop() {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if !seen.insert(value) {
            continue;
        }
        match ssa.value(value).def() {
            Definition::Entry { .. } => {}
            Definition::Instruction { bci, .. } if *bci > capture_bci && *bci < call_bci => {
                let Some(instruction) = ssa_instruction(ssa, *bci) else {
                    return Ok(None);
                };
                dependencies.insert(*bci);
                pending.extend(instruction.reads().iter().map(|(_, input)| *input));
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(dependencies))
}

pub use crate::source_proof::{FamilyRootCandidate, FamilyRootScan};

pub fn scan_nested_enum_root(
    root: &[u8],
    nesting: &ClassSourceAssemblyContext,
    budget: &mut Budget,
) -> Result<FamilyRootScan> {
    crate::source_proof::scan_nested_enum_root(
        root,
        nesting.major_version,
        &nesting.resolved_inner_classes,
        budget,
    )
}

pub fn scan_nested_annotation_root(
    root: &[u8],
    nesting: &ClassSourceAssemblyContext,
    budget: &mut Budget,
) -> Result<FamilyRootScan> {
    crate::source_proof::scan_nested_annotation_root(
        root,
        nesting.major_version,
        &nesting.resolved_inner_classes,
        budget,
    )
}

const FAMILY_FORBIDDEN_FLAGS: u16 = 0x0200 | 0x2000 | 0x4000;
const FAMILY_VISIBILITY_FLAGS: u16 = 0x0001 | 0x0002 | 0x0004;

/// The one `InnerClasses` row flag shape a Java source member declaration states. A member
/// interface is what javac always writes for one — implicitly `static abstract` plus at most
/// one visibility bit, never `final` and never synthetic — and a class row never carries the
/// interface, annotation, enum or synthetic bits. The static member fold and the nested
/// generic header projection share this single predicate, so a row the fold would not write is
/// also a row whose header position stays unproved.
pub fn source_spellable_member_row(access_flags: u16) -> bool {
    let interface_row = access_flags & 0x0200 != 0;
    let source_spellable = if interface_row {
        access_flags & 0x0008 != 0
            && access_flags & (0x0010 | 0x1000) == 0
            && access_flags & !(FAMILY_VISIBILITY_FLAGS | 0x0008 | 0x0200 | 0x0400) == 0
    } else {
        access_flags & FAMILY_FORBIDDEN_FLAGS == 0
    };
    source_spellable
        && (access_flags & FAMILY_VISIBILITY_FLAGS).count_ones() <= 1
        && access_flags & (0x0010 | 0x0400) != (0x0010 | 0x0400)
}

/// Prove the nested source position of one `$`-named class from its **own** `InnerClasses`
/// self row: the row states a named member relation (`outer` present, no `EnclosingMethod`
/// identity), the source name joins (`outer + "$" + name` is exactly `this_class`), the row's
/// kind and flags are the one spellable member shape [`source_spellable_member_row`] admits,
/// and every source-level modifier bit the row states agrees with the class header's own
/// `access_flags` (the header may add `ACC_SUPER`; the row may add `ACC_STATIC`). This is the
/// same evidence the member fold requires of a child (`scan_family_root` on the owner's row,
/// [`child_relation_agrees`] on this self row); a `$` name with no such row — a synthetic or
/// top-level `$`-spelled class — keeps the unproved-header refusal.
///
/// `Ok(false)` states the position is not proved; a budget stop propagates as `Err`.
pub fn prove_nested_member_position(
    this_class: &[u8],
    access_flags: u16,
    nesting: &ClassSourceAssemblyContext,
    budget: &mut Budget,
) -> Result<bool> {
    const ACC_STATIC: u16 = 0x0008;
    const ACC_SUPER: u16 = 0x0020;
    if nesting.enclosing_method.is_some() {
        return Ok(false);
    }
    let mut self_row = None;
    for row in &nesting.resolved_inner_classes {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if row.class == this_class && self_row.replace(row).is_some() {
            return Ok(false);
        }
    }
    let Some(row) = self_row else {
        return Ok(false);
    };
    let (Some(outer), Some(name)) = (
        row.outer_class.as_deref(),
        row.inner_name.as_ref().map(|name| name.0.as_slice()),
    ) else {
        return Ok(false);
    };
    let (Some(outer_source), Some(simple)) = (
        JvmBytes(outer.to_vec()).to_unicode(),
        JvmBytes(name.to_vec()).to_unicode(),
    ) else {
        return Ok(false);
    };
    Ok(crate::names::is_java_identifier(&simple)
        && !outer.is_empty()
        && outer_source
            .split('/')
            .all(crate::names::is_java_identifier)
        && [outer, b"$", name].concat() == this_class
        && source_spellable_member_row(row.access_flags)
        && row.access_flags & !ACC_STATIC == access_flags & !(ACC_SUPER | ACC_STATIC))
}

/// Discover one direct named child, the bounded interface/abstract declaration pair, or the
/// direct static member family a fold projection renders as nested declarations.
/// No binary-name search is used: the class index in the row supplies the exact symbolic target.
pub fn scan_family_root(
    root: &[u8],
    nesting: &ClassSourceAssemblyContext,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<FamilyRootScan> {
    if nesting.enclosing_method.is_some() {
        return Ok(FamilyRootScan::Refused(
            "selected root has EnclosingMethod identity".to_owned(),
        ));
    }
    let mut candidate = None;
    let mut static_members = Vec::new();
    let mut declaration_pair = Vec::new();
    let mut static_names = Vec::new();
    let mut direct_rows = 0usize;
    for row in &nesting.inner_classes {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        // This slice writes one top-level source unit. A typed self row with an outer owner
        // proves that the selected root itself belongs to a larger family.
        if row.outer_class_index != 0
            && cp_class_name(pool, row.class_index).is_ok_and(|name| name.0 == root)
        {
            return Ok(FamilyRootScan::Refused(
                "selected root has an InnerClasses self row naming an outer class".to_owned(),
            ));
        }
        if row.outer_class_index == 0 {
            continue;
        }
        if cp_class_name(pool, row.outer_class_index).is_ok_and(|outer| outer.0 == root) {
            direct_rows += 1;
        }
        // Enum member rows are consumed by the class-source enum-family proof. They are outside
        // this ordinary construction/capture family and must not be admitted or reported as a
        // malformed ordinary member candidate.
        if row.access_flags & 0x4000 != 0 {
            continue;
        }
        // A canonical member annotation has its own small source projection. It is not an ordinary
        // construction/capture member and must not be reported as a malformed ordinary family.
        if row.access_flags & (0x0200 | 0x2000) == (0x0200 | 0x2000) {
            continue;
        }
        let Ok(outer) = cp_class_name(pool, row.outer_class_index) else {
            return Ok(FamilyRootScan::Refused(
                "InnerClasses outer class index is invalid".to_owned(),
            ));
        };
        if outer.0 != root {
            continue;
        }
        let Ok(child) = cp_class_name(pool, row.class_index) else {
            return Ok(FamilyRootScan::Refused(
                "direct member class index is invalid".to_owned(),
            ));
        };
        let Some(simple) = row.inner_name.as_ref().and_then(JvmBytes::to_unicode) else {
            return Ok(FamilyRootScan::Refused(
                "direct member has no scalar MUTF-8 source name".to_owned(),
            ));
        };
        // A member interface is what javac always writes for one: implicitly `static abstract`
        // plus at most one visibility bit, never `final` and never synthetic. A static row of
        // exactly that shape is source-spellable as a nested `static interface` declaration and
        // enters the same member family as a class row; every other interface row — a non-static
        // one, a final or synthetic one — stays a row this presentation cannot write.
        if !crate::names::is_java_identifier(&simple)
            || child.0 != [root, b"$", &JvmBytes::from_unicode(&simple).0].concat()
            || !source_spellable_member_row(row.access_flags)
        {
            return Ok(FamilyRootScan::Refused(
                "direct member is not a source-spellable named class".to_owned(),
            ));
        }
        let next = FamilyRootCandidate {
            child_name: child.0,
            simple_name: simple.to_owned(),
            access_flags: row.access_flags,
        };
        if row.access_flags == 0x0609 || row.access_flags == 0x0409 {
            declaration_pair.push(next.clone());
        }
        if row.access_flags & 0x0008 != 0 {
            static_names.push(next.child_name.clone());
            static_members.push(next);
            continue;
        }
        if candidate.replace(next).is_some() {
            return Ok(FamilyRootScan::Refused(
                "multiple direct member rows are outside the one-child family subset".to_owned(),
            ));
        }
    }
    if candidate
        .as_ref()
        .is_some_and(|selected| static_names.contains(&selected.child_name))
    {
        return Ok(FamilyRootScan::Refused(
            "selected member also has a conflicting static InnerClasses row".to_owned(),
        ));
    }
    if declaration_pair.len() == 2
        && direct_rows == 2
        && declaration_pair[0].child_name != declaration_pair[1].child_name
        && declaration_pair
            .iter()
            .any(|member| member.access_flags == 0x0609)
        && declaration_pair
            .iter()
            .any(|member| member.access_flags == 0x0409)
    {
        return Ok(FamilyRootScan::DeclarationPair([
            declaration_pair.remove(0),
            declaration_pair.remove(0),
        ]));
    }
    // The static rows are one member family now: a fold projection renders any number of them as
    // nested declarations. The selection gate below is the exact old one-child boundary, kept for
    // the one shape that still selects a single static child through [`FamilyRootScan::Candidate`]
    // — a mixed family's static rows travel the fold instead, where the sibling non-static
    // candidate is no reason to refuse them.
    if candidate.is_none()
        && static_members.len() == 1
        && static_members[0].access_flags & 0x0400 != 0
        && direct_rows != 1
    {
        return Ok(FamilyRootScan::Refused(
            "declaration-only static abstract member requires one direct child row".to_owned(),
        ));
    }
    if let Some(selected) = candidate {
        return Ok(if static_members.is_empty() {
            FamilyRootScan::Candidate(selected)
        } else {
            FamilyRootScan::StaticMembersWithInstance {
                statics: static_members,
                candidate: selected,
            }
        });
    }
    if static_members.len() >= 2 {
        return Ok(FamilyRootScan::StaticMembers(static_members));
    }
    Ok(static_members
        .pop()
        .map_or(FamilyRootScan::Absent, FamilyRootScan::Candidate))
}

/// The selected child must independently state the identical unique self relation.
pub fn child_relation_agrees(
    root: &[u8],
    candidate: &FamilyRootCandidate,
    child: &ClassMemberFacts,
    nesting: &ClassSourceAssemblyContext,
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<bool> {
    if child.stopped_at.is_some()
        || child.this_class.raw().0 != candidate.child_name
        || nesting.enclosing_method.is_some()
    {
        return Ok(false);
    }
    let mut self_row = None;
    for row in &nesting.inner_classes {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let Ok(name) = cp_class_name(pool, row.class_index) else {
            return Ok(false);
        };
        if name.0 == candidate.child_name && self_row.replace(row).is_some() {
            return Ok(false);
        }
    }
    let Some(row) = self_row else {
        return Ok(false);
    };
    Ok(row.outer_class_index != 0
        && cp_class_name(pool, row.outer_class_index).is_ok_and(|outer| outer.0 == root)
        && row
            .inner_name
            .as_ref()
            .is_some_and(|name| name == &JvmBytes::from_unicode(&candidate.simple_name))
        && row.access_flags == candidate.access_flags)
}
use jarde_reader::error::{Error, Result};
use jarde_reader::signature::{
    SignatureType, parse_class_signature, parse_method_signature, prove_class_signature_erasure,
    prove_method_signature_erasure_with_class_scope,
};

pub use crate::source_proof::{GenericOuterRelationProof, MemberInnerTarget};

fn refusal_or_stop<T>(error: Error) -> Result<Option<T>> {
    match error {
        Error::BudgetExceeded { .. } | Error::Cancelled { .. } => Err(error),
        _ => Ok(None),
    }
}

/// Prove one exact constructor in the target definition selected by the facade. `None` means one
/// structural premise was absent; a request-ending budget/cancellation remains an error.
pub fn prove_target(
    bytes: &[u8],
    target: &ClassMemberFacts,
    owner: &JvmBytes,
    descriptor: &JvmBytes,
    budget: &mut Budget,
) -> Result<Option<MemberInnerTarget>> {
    const ACC_PUBLIC: u16 = 0x0001;
    const ACC_STATIC: u16 = 0x0008;
    const ACC_INTERFACE: u16 = 0x0200;
    const ACC_ABSTRACT: u16 = 0x0400;
    const ACC_SYNTHETIC: u16 = 0x1000;
    const ACC_ANNOTATION: u16 = 0x2000;
    const ACC_ENUM: u16 = 0x4000;

    budget.poll()?;
    if target.stopped_at.is_some()
        || target.this_class.raw().0.as_slice() != owner.0.as_slice()
        || target.access_flags
            & (ACC_PUBLIC | ACC_INTERFACE | ACC_ABSTRACT | ACC_ANNOTATION | ACC_ENUM)
            != ACC_PUBLIC
    {
        return Ok(None);
    }
    let pool = match class_constant_pool(bytes, budget) {
        Ok(pool) => pool,
        Err(error) => return refusal_or_stop(error),
    };
    let nesting_shells: Vec<_> = target
        .attributes
        .iter()
        .filter(|attribute| {
            matches!(
                attribute.name.raw().0.as_slice(),
                b"InnerClasses" | b"EnclosingMethod"
            )
        })
        .cloned()
        .collect();
    let nesting = match attribute_facts(bytes, &nesting_shells, &pool, budget) {
        Ok(nesting) => nesting,
        Err(error) => return refusal_or_stop(error),
    };
    if nesting.enclosing_method.is_some() {
        return Ok(None);
    }
    let self_entries: Vec<_> = nesting
        .inner_classes
        .iter()
        .filter(|entry| {
            cp_class_name(&pool, entry.class_index).is_ok_and(|name| name.0 == owner.0.as_slice())
        })
        .collect();
    let [relation] = self_entries.as_slice() else {
        return Ok(None);
    };
    if relation.outer_class_index == 0
        || relation.access_flags & (ACC_PUBLIC | ACC_STATIC) != ACC_PUBLIC
    {
        return Ok(None);
    }
    let Ok(outer) = cp_class_name(&pool, relation.outer_class_index) else {
        return Ok(None);
    };
    let (Some(outer), Some(simple_name)) = (
        Some(outer.clone()),
        relation.inner_name.as_ref().and_then(JvmBytes::to_unicode),
    ) else {
        return Ok(None);
    };
    if !crate::names::is_java_identifier(&simple_name)
        || owner.0
            != [
                outer.0.as_slice(),
                b"$",
                JvmBytes::from_unicode(&simple_name).0.as_slice(),
            ]
            .concat()
        || descriptor.0 == b"()V"
        || !descriptor
            .0
            .starts_with(&[b"(L", outer.0.as_slice(), b";"].concat())
        || !descriptor.0.ends_with(b")V")
        || descriptor_facts(descriptor.0.as_slice(), DescriptorKind::Method).is_err()
    {
        return Ok(None);
    }

    let class_signature_shells: Vec<_> = target
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"Signature")
        .cloned()
        .collect();
    let class_type_annotations_present = target.attributes.iter().any(|attribute| {
        matches!(
            attribute.name.raw().0.as_slice(),
            b"RuntimeVisibleTypeAnnotations" | b"RuntimeInvisibleTypeAnnotations"
        )
    });
    let class_attributes = match attribute_facts(bytes, &class_signature_shells, &pool, budget) {
        Ok(attributes) => attributes,
        Err(error) => return refusal_or_stop(error),
    };
    let class_scope = match class_attributes.signature {
        None => None,
        Some(raw_signature) => {
            if class_type_annotations_present {
                return Ok(None);
            }
            let parsed = match parse_class_signature(&raw_signature.0, budget) {
                Ok(signature) => signature,
                Err(error) => return refusal_or_stop(error),
            };
            if parsed.type_parameters.len() != 1
                || JvmBytes(parsed.type_parameters[0].name.clone())
                    .to_unicode()
                    .is_none_or(|name| !crate::names::is_java_identifier(&name))
                || parsed.type_parameters[0]
                    .class_bound
                    .as_ref()
                    .is_none_or(|bound| {
                        !matches!(
                            bound,
                            SignatureType::Class(class)
                                if class.segments.len() == 1
                                    && class.segments[0].binary_name == b"java/lang/Object"
                                    && class.segments[0].arguments.is_empty()
                        )
                    })
                || !parsed.type_parameters[0].interface_bounds.is_empty()
                || !parsed.interfaces.is_empty()
                || !target.interfaces.is_empty()
                || parsed.superclass.segments.len() != 1
                || parsed.superclass.segments[0].binary_name != b"java/lang/Object"
                || !parsed.superclass.segments[0].arguments.is_empty()
            {
                return Ok(None);
            }
            let Some(superclass) = target.super_class.as_ref() else {
                return Ok(None);
            };
            let physical_interfaces: Vec<Vec<u8>> = target
                .interfaces
                .iter()
                .map(|interface| interface.raw().0.clone())
                .collect();
            let proof = match prove_class_signature_erasure(
                &parsed,
                &superclass.raw().0,
                &physical_interfaces,
                budget,
            ) {
                Ok(proof) => proof,
                Err(error) => return refusal_or_stop(error),
            };
            if proof.type_parameters.len() != 1
                || proof.type_parameters[0].name != parsed.type_parameters[0].name
                || proof.type_parameters[0].descriptor != b"Ljava/lang/Object;"
            {
                return Ok(None);
            }
            Some(proof.type_parameters)
        }
    };

    let constructors: Vec<_> = target
        .methods
        .iter()
        .filter(|method| {
            method.name.raw().0 == b"<init>" && method.descriptor.raw().0 == descriptor.0.as_slice()
        })
        .collect();
    let [constructor] = constructors.as_slice() else {
        return Ok(None);
    };
    if constructor.access_flags & ACC_PUBLIC == 0
        || constructor.access_flags & ACC_STATIC != 0
        || constructor
            .attributes
            .iter()
            .filter(|attribute| attribute.name.raw().0 == b"Code")
            .count()
            != 1
    {
        return Ok(None);
    }
    let constructor_signatures: Vec<_> = constructor
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"Signature")
        .cloned()
        .collect();
    let constructor_type_annotations_present = constructor.attributes.iter().any(|attribute| {
        matches!(
            attribute.name.raw().0.as_slice(),
            b"RuntimeVisibleTypeAnnotations" | b"RuntimeInvisibleTypeAnnotations"
        )
    });
    let constructor_attributes =
        match attribute_facts(bytes, &constructor_signatures, &pool, budget) {
            Ok(attributes) => attributes,
            Err(error) => return refusal_or_stop(error),
        };
    let outer_descriptor = [b"L", outer.0.as_slice(), b";"].concat();
    let generic_diamond = match (class_scope.as_deref(), constructor_attributes.signature) {
        (None, None) => false,
        (Some(class_scope), Some(raw_signature)) => {
            let all_constructors: Vec<_> = target
                .methods
                .iter()
                .filter(|method| method.name.raw().0 == b"<init>")
                .collect();
            if all_constructors.len() != 1 || constructor_type_annotations_present {
                return Ok(None);
            }
            let parsed = match parse_method_signature(&raw_signature.0, budget) {
                Ok(signature) => signature,
                Err(error) => return refusal_or_stop(error),
            };
            if !parsed.type_parameters.is_empty()
                || parsed.parameters.as_slice()
                    != [SignatureType::TypeVariable(class_scope[0].name.clone())]
                || parsed.result.is_some()
                || !parsed.throws.is_empty()
            {
                return Ok(None);
            }
            let physical = match descriptor_facts(descriptor.0.as_slice(), DescriptorKind::Method) {
                Ok(physical) => physical,
                Err(_) => return Ok(None),
            };
            let Some(first) = physical.parameters().first() else {
                return Ok(None);
            };
            if first.bytes(descriptor.0.as_slice()) != Some(outer_descriptor.as_slice()) {
                return Ok(None);
            }
            let mut source_descriptor = b"(".to_vec();
            for component in &physical.parameters()[1..] {
                let Some(bytes) = component.bytes(descriptor.0.as_slice()) else {
                    return Ok(None);
                };
                source_descriptor.extend_from_slice(bytes);
            }
            source_descriptor.extend_from_slice(b")V");
            let erasure = match prove_method_signature_erasure_with_class_scope(
                &parsed,
                &source_descriptor,
                &[],
                class_scope,
                budget,
            ) {
                Ok(erasure) => erasure,
                Err(error) => return refusal_or_stop(error),
            };
            if erasure.parameters.as_slice() != [b"Ljava/lang/Object;".to_vec()]
                || erasure.result.is_some()
            {
                return Ok(None);
            }
            true
        }
        _ => return Ok(None),
    };
    let source_type_parameter_count = class_scope.as_ref().map_or(0, Vec::len);
    let captures: Vec<_> = target
        .fields
        .iter()
        .filter(|field| {
            field.access_flags & ACC_SYNTHETIC != 0 && field.access_flags & ACC_STATIC == 0
        })
        .collect();
    let [capture] = captures.as_slice() else {
        return Ok(None);
    };
    if capture.descriptor.raw().0 != outer_descriptor.as_slice() {
        return Ok(None);
    }
    let code = match method_code_facts(bytes, constructor, budget) {
        Ok(code) => code,
        Err(error) => return refusal_or_stop(error),
    };
    if code.stopped_at.is_some() || code.instructions.len() < 3 {
        return Ok(None);
    }
    let prologue = &code.instructions[..3];
    if prologue[0].bci != 0
        || prologue[0].opcode != 0x2a // aload_0: uninitialized this
        || prologue[1].bci != 1
        || prologue[1].opcode != 0x2b // aload_1: physical first parameter
        || prologue[2].bci != 2
        || prologue[2].opcode != 0xb5 // putfield: capture on this
        || prologue[2].constant_pool_index.is_none()
    {
        return Ok(None);
    }
    let field_index = prologue[2].constant_pool_index.expect("checked above");
    let Ok(entry) = cp_entry(&pool, field_index) else {
        return Ok(None);
    };
    if !matches!(
        &entry.kind,
        CpEntryKind::FieldRef { owner: field_owner, name, descriptor: field_descriptor, .. }
            if field_owner.0 == owner.0.as_slice()
                && name.0 == capture.name.raw().0
                && field_descriptor.0 == outer_descriptor.as_slice()
    ) {
        return Ok(None);
    }
    let capture_field = capture.name.raw().clone();
    Ok(Some(MemberInnerTarget {
        owner: owner.to_owned(),
        outer: outer.to_owned(),
        simple_name: simple_name.to_owned(),
        constructor_descriptor: descriptor.to_owned(),
        capture_field: capture_field.clone(),
        generic_diamond,
        source_type_parameter_count,
    }))
}

/// A qualified Java creation must also resolve `Inner` through the selected outer class. The
/// target's self row alone does not make that member visible to `javac`: the outer's matching
/// InnerClasses row is a separate physical premise.
pub fn outer_relation_agrees(
    bytes: &[u8],
    outer_class: &ClassMemberFacts,
    target: &MemberInnerTarget,
    budget: &mut Budget,
) -> Result<Option<GenericOuterRelationProof>> {
    const ACC_PUBLIC: u16 = 0x0001;
    const ACC_PRIVATE: u16 = 0x0002;
    const ACC_PROTECTED: u16 = 0x0004;
    const ACC_STATIC: u16 = 0x0008;
    const ACC_INTERFACE: u16 = 0x0200;
    const ACC_ABSTRACT: u16 = 0x0400;
    const ACC_ANNOTATION: u16 = 0x2000;
    const ACC_ENUM: u16 = 0x4000;

    budget.poll()?;
    if outer_class.stopped_at.is_some()
        || outer_class.this_class.raw().0 != target.outer.0.as_slice()
        || outer_class.access_flags
            & (ACC_PUBLIC | ACC_INTERFACE | ACC_ABSTRACT | ACC_ANNOTATION | ACC_ENUM)
            != ACC_PUBLIC
    {
        return Ok(None);
    }
    let pool = match class_constant_pool(bytes, budget) {
        Ok(pool) => pool,
        Err(error) => return refusal_or_stop(error),
    };
    let shells: Vec<_> = outer_class
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"InnerClasses")
        .cloned()
        .collect();
    let mut nesting_shells: Vec<_> = shells;
    nesting_shells.extend(
        outer_class
            .attributes
            .iter()
            .filter(|attribute| attribute.name.raw().0 == b"EnclosingMethod")
            .cloned(),
    );
    let nesting = match attribute_facts(bytes, &nesting_shells, &pool, budget) {
        Ok(nesting) => nesting,
        Err(error) => return refusal_or_stop(error),
    };
    if nesting.enclosing_method.is_some() {
        return Ok(None);
    }

    let target_rows: Vec<_> = nesting
        .inner_classes
        .iter()
        .filter(|entry| {
            cp_class_name(&pool, entry.class_index)
                .is_ok_and(|name| name.0 == target.owner.0.as_slice())
        })
        .collect();
    let [target_row] = target_rows.as_slice() else {
        return Ok(None);
    };
    if target_row.outer_class_index == 0
        || target_row.access_flags & (ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED | ACC_STATIC)
            != ACC_PUBLIC
        || !cp_class_name(&pool, target_row.outer_class_index)
            .is_ok_and(|name| name.0 == target.outer.0.as_slice())
        || !target_row
            .inner_name
            .as_ref()
            .is_some_and(|name| name == &JvmBytes::from_unicode(&target.simple_name))
    {
        return Ok(None);
    }

    // `A<T>` is a public static member of its selected `Outer`. Its own row supplies the candidate
    // name; the reciprocal row on the selected `Outer` is checked by the facade below.
    let self_rows: Vec<_> = nesting
        .inner_classes
        .iter()
        .filter(|entry| {
            cp_class_name(&pool, entry.class_index)
                .is_ok_and(|name| name.0 == target.outer.0.as_slice())
        })
        .collect();
    if self_rows.is_empty() {
        // Keep the accepted non-generic `Outer.Inner` slice. A binary `$` by itself cannot prove
        // that the selected owner is a top-level source declaration, so this branch requires a
        // simple top-level binary name, no class Signature, and the exact reciprocal member row
        // already checked above.
        let Some(outer_text) = target.outer.to_unicode() else {
            return Ok(None);
        };
        let owner_simple_name = outer_text.rsplit('/').next().unwrap_or_default();
        if owner_simple_name.is_empty()
            || owner_simple_name.contains('$')
            || !crate::names::is_java_identifier(owner_simple_name)
            || outer_class
                .attributes
                .iter()
                .any(|attribute| attribute.name.raw().0 == b"Signature")
        {
            return Ok(None);
        }
        return Ok(Some(GenericOuterRelationProof {
            enclosing: target.outer.clone(),
            simple_name: String::new(),
            type_parameter_count: 0,
            top_level_non_generic_owner: true,
        }));
    }
    let [self_row] = self_rows.as_slice() else {
        return Ok(None);
    };
    if self_row.outer_class_index == 0
        || self_row.access_flags & (ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED | ACC_STATIC)
            != (ACC_PUBLIC | ACC_STATIC)
    {
        return Ok(None);
    }
    let Ok(enclosing_class) = cp_class_name(&pool, self_row.outer_class_index) else {
        return Ok(None);
    };
    let (Some(enclosing), Some(simple_name)) = (
        Some(enclosing_class.clone()),
        self_row.inner_name.as_ref().and_then(JvmBytes::to_unicode),
    ) else {
        return Ok(None);
    };
    if !crate::names::is_java_identifier(&simple_name)
        || target.outer.0
            != [
                enclosing.0.as_slice(),
                b"$",
                JvmBytes::from_unicode(&simple_name).0.as_slice(),
            ]
            .concat()
    {
        return Ok(None);
    }

    let signatures: Vec<_> = outer_class
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"Signature")
        .cloned()
        .collect();
    if signatures.len() != 1
        || outer_class.attributes.iter().any(|attribute| {
            matches!(
                attribute.name.raw().0.as_slice(),
                b"RuntimeVisibleTypeAnnotations" | b"RuntimeInvisibleTypeAnnotations"
            )
        })
    {
        return Ok(None);
    }
    let signature = match attribute_facts(bytes, &signatures, &pool, budget) {
        Ok(attributes) => attributes.signature,
        Err(error) => return refusal_or_stop(error),
    };
    let Some(signature) = signature else {
        return Ok(None);
    };
    let parsed = match parse_class_signature(&signature.0, budget) {
        Ok(signature) => signature,
        Err(error) => return refusal_or_stop(error),
    };
    if parsed.type_parameters.len() != 1
        || JvmBytes(parsed.type_parameters[0].name.clone())
            .to_unicode()
            .is_none_or(|name| !crate::names::is_java_identifier(&name))
        || !matches!(
            parsed.type_parameters[0].class_bound.as_ref(),
            Some(SignatureType::Class(class))
                if class.segments.len() == 1
                    && class.segments[0].binary_name == b"java/lang/Object"
                    && class.segments[0].arguments.is_empty()
        )
        || !parsed.type_parameters[0].interface_bounds.is_empty()
        || !parsed.interfaces.is_empty()
        || !outer_class.interfaces.is_empty()
        || parsed.superclass.segments.len() != 1
        || parsed.superclass.segments[0].binary_name != b"java/lang/Object"
        || !parsed.superclass.segments[0].arguments.is_empty()
    {
        return Ok(None);
    }
    let Some(superclass) = outer_class.super_class.as_ref() else {
        return Ok(None);
    };
    let physical_interfaces: Vec<Vec<u8>> = outer_class
        .interfaces
        .iter()
        .map(|interface| interface.raw().0.clone())
        .collect();
    let proof = match prove_class_signature_erasure(
        &parsed,
        &superclass.raw().0,
        &physical_interfaces,
        budget,
    ) {
        Ok(proof) => proof,
        Err(error) => return refusal_or_stop(error),
    };
    if proof.type_parameters.len() != 1
        || proof.type_parameters[0].name != parsed.type_parameters[0].name
        || proof.type_parameters[0].descriptor != b"Ljava/lang/Object;"
    {
        return Ok(None);
    }
    Ok(Some(GenericOuterRelationProof {
        enclosing,
        simple_name: simple_name.to_owned(),
        type_parameter_count: 1,
        top_level_non_generic_owner: false,
    }))
}

/// Prove the reciprocal row on `Outer` needed to spell the selected `Outer.A<T>` source path.
/// This first slice accepts one non-generic top-level enclosing class; another member edge needs a
/// separate path proof.
pub fn enclosing_relation_agrees(
    bytes: &[u8],
    enclosing_class: &ClassMemberFacts,
    generic_outer: &GenericOuterRelationProof,
    budget: &mut Budget,
) -> Result<bool> {
    const ACC_PUBLIC: u16 = 0x0001;
    const ACC_PRIVATE: u16 = 0x0002;
    const ACC_PROTECTED: u16 = 0x0004;
    const ACC_STATIC: u16 = 0x0008;
    const ACC_INTERFACE: u16 = 0x0200;
    const ACC_ABSTRACT: u16 = 0x0400;
    const ACC_ANNOTATION: u16 = 0x2000;
    const ACC_ENUM: u16 = 0x4000;

    budget.poll()?;
    if enclosing_class.stopped_at.is_some()
        || enclosing_class.this_class.raw().0 != generic_outer.enclosing.0.as_slice()
        || enclosing_class.access_flags
            & (ACC_PUBLIC | ACC_INTERFACE | ACC_ABSTRACT | ACC_ANNOTATION | ACC_ENUM)
            != ACC_PUBLIC
        || enclosing_class
            .attributes
            .iter()
            .any(|attribute| attribute.name.raw().0 == b"Signature")
    {
        return Ok(false);
    }
    let pool = match class_constant_pool(bytes, budget) {
        Ok(pool) => pool,
        Err(error) => return refusal_or_stop(error).map(|_: Option<()>| false),
    };
    let shells: Vec<_> = enclosing_class
        .attributes
        .iter()
        .filter(|attribute| {
            matches!(
                attribute.name.raw().0.as_slice(),
                b"InnerClasses" | b"EnclosingMethod"
            )
        })
        .cloned()
        .collect();
    let nesting = match attribute_facts(bytes, &shells, &pool, budget) {
        Ok(nesting) => nesting,
        Err(error) => return refusal_or_stop(error).map(|_: Option<()>| false),
    };
    if nesting.enclosing_method.is_some()
        || nesting.inner_classes.iter().any(|entry| {
            cp_class_name(&pool, entry.class_index)
                .is_ok_and(|name| name.0 == generic_outer.enclosing.0.as_slice())
        })
    {
        return Ok(false);
    }
    if generic_outer.top_level_non_generic_owner {
        let Some(enclosing_text) = generic_outer.enclosing.to_unicode() else {
            return Ok(false);
        };
        let owner_simple_name = enclosing_text.rsplit('/').next().unwrap_or_default();
        return Ok(generic_outer.simple_name.is_empty()
            && generic_outer.type_parameter_count == 0
            && !owner_simple_name.is_empty()
            && !owner_simple_name.contains('$')
            && crate::names::is_java_identifier(owner_simple_name));
    }
    let member = [
        generic_outer.enclosing.0.as_slice(),
        b"$",
        JvmBytes::from_unicode(&generic_outer.simple_name)
            .0
            .as_slice(),
    ]
    .concat();
    let rows: Vec<_> = nesting
        .inner_classes
        .iter()
        .filter(|entry| {
            cp_class_name(&pool, entry.class_index).is_ok_and(|name| name.0 == member.as_slice())
        })
        .collect();
    let [row] = rows.as_slice() else {
        return Ok(false);
    };
    Ok(row.outer_class_index != 0
        && row.access_flags & (ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED | ACC_STATIC)
            == (ACC_PUBLIC | ACC_STATIC)
        && cp_class_name(&pool, row.outer_class_index)
            .is_ok_and(|name| name.0 == generic_outer.enclosing.0.as_slice())
        && row
            .inner_name
            .as_ref()
            .is_some_and(|name| name == &JvmBytes::from_unicode(&generic_outer.simple_name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_load_and_return_opcodes_follow_jvm_parameter_categories() {
        for (descriptor, generic, implicit, returns) in [
            (b"I".as_slice(), 0x15, 0x1a, 0xac),
            (b"J", 0x16, 0x1e, 0xad),
            (b"F", 0x17, 0x22, 0xae),
            (b"D", 0x18, 0x26, 0xaf),
            (b"Ljava/lang/Object;", 0x19, 0x2a, 0xb0),
            (b"[I", 0x19, 0x2a, 0xb0),
        ] {
            assert!(bridge_load_opcode(generic, descriptor));
            for opcode in implicit..=implicit + 3 {
                assert!(bridge_load_opcode(opcode, descriptor));
            }
            assert!(bridge_return_opcode(returns, Some(descriptor)));
        }
        assert!(bridge_return_opcode(0xb1, None));
        assert!(!bridge_load_opcode(0x2a, b"I"));
        assert!(!bridge_return_opcode(0xb1, Some(b"I")));
    }
}
