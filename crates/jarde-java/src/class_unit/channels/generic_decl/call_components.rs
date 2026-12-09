//! Same-class generic-call inventory, overload disambiguation, and connected-component
//! transaction proofs (S2b).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jarde_jvm::ir::NoBodyKind;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{CpEntryFacts, MemberHeader, attribute_facts};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{PhysicalDefinitionId, PhysicalMethodId};
use jarde_reader::signature::{TypeParameter, TypeParameterErasure};

use crate::ast::Type as JavaType;
use crate::class_unit::channels::generic_decl::declared_bodies::GenericPlanCommitter;
use crate::class_unit::plan::{
    CandidatePlan, Declaration, Dependency, Edit, Placement, ProjectionKind, RelatedUses, Slot,
    UseDisposition, UseScope, UseSite, method_bci_origin, method_signature_origin,
};
use crate::class_unit::source_model::{
    ClassSourceMethod, ClassSourceOutcome, GenericCallComponent, GenericCallDependency,
    GenericCallProjectionState, GenericDeclarationEdge, GenericDeclarationEdgeKind,
    GenericDeclarationNode, MemberAttributes, ResolvedInnerClass, SameClassBinding,
    SameClassBodyValueSite, SameClassFieldUse, SameClassGenericArgumentOrigin,
    SameClassGenericArgumentSource, SameClassGenericBodyReturnSource,
    SameClassGenericMethodContract, SameClassInvokeUse, SameClassOverloadCandidate,
    SameClassUseFacts, SignatureClassPool, SignatureProjection, declared_member_attributes,
    generic_call_components, generic_declaration_components, project_method_signature_with_state,
    prove_same_class_method_binding, same_class_generic_method_contract_from_signature,
    staged_same_class_generic_method_contract_with_state, unproved_same_class_this_delegate_bci,
};
use crate::class_unit::{
    EnumConstructorSignature, GenericMethodBodyProofs, GenericReturnCandidates,
    GenericSignatureDisposition, GenericSignatureDispositions,
};
use crate::declaration::method_descriptor;
use crate::generic_source_proof::{
    MemberUseScan, generic_call_ast_inventory_matches as ast_inventory_matches_core,
    generic_call_signature_needs_transaction as signature_needs_transaction_core,
    prove_generic_call_overload_site as prove_overload_site_core, prove_generic_call_site_from_ast,
    prove_generic_method_body,
    prove_raw_same_class_direct_return_incoming as prove_raw_direct_return_incoming_core,
    prove_raw_same_class_void_incoming as prove_raw_void_incoming_core,
    same_class_overload_candidates as same_class_overload_candidates_core,
};
use crate::init::InitRecord;
use crate::pass::SourceTarget;
use crate::report::{
    AnonymousAllocationScan, ClassSourceInvokeArgumentCast,
    ClassSourceInvokeArgumentPresentationCast, ClassSourceMethodAst, GenericConstructorCandidate,
    GenericReturnCandidate, GenericReturnValue, class_source_method_body_consumers,
    class_source_method_formal_names, emit_class_source_method_ast,
    project_class_source_generic_edits,
};
use crate::source_proof::enum_projection_stop_error;

/// Inputs for a later class-local call transaction, captured before ordinary per-member
/// publication can settle or refuse a Signature independently of its incoming invoke sites.
pub struct GenericCallProjectionInput {
    pub index: usize,
    pub attributes: MemberAttributes,
    pub projection_state: Option<GenericCallProjectionState>,
}

/// Optional test-fault action applied to the expected invoke inventory before matching an AST.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GenericCallInventoryFaultAction {
    DropOneExpected,
    DropAllExpected,
}

/// The number of parameters one method descriptor declares. Same-name overloads compete for a
/// call site exactly when their arities agree.
pub fn descriptor_arity(descriptor: &[u8]) -> Option<usize> {
    method_descriptor(descriptor, false, false).map(|signature| signature.parameters.len())
}

/// Only Signatures that mention a class or method binder need the same-class generic-call
/// transaction. Concrete parameterized declarations keep the ordinary/deferred projection path;
/// a constructor's own method binders likewise stay on its established constructor route.
pub fn generic_call_signature_needs_transaction_from_member(
    member: &MemberHeader,
    bytes: &[u8],
    pool: &[CpEntryFacts],
    budget: &mut Budget,
) -> Result<bool> {
    budget.poll()?;
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(member.attributes.len()).unwrap_or(u64::MAX),
    )?;
    let mut shells = member
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"Signature");
    let Some(shell) = shells.next() else {
        return Ok(false);
    };
    if shells.next().is_some() {
        return Ok(false);
    }
    let facts = match attribute_facts(bytes, std::slice::from_ref(shell), pool, budget) {
        Ok(facts) => facts,
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => return Err(error),
        Err(_) => return Ok(false),
    };
    let Some(signature) = facts.signature else {
        return Ok(false);
    };
    let parsed = match jarde_reader::signature::parse_method_signature(&signature.0, budget) {
        Ok(parsed) => parsed,
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => return Err(error),
        Err(_) => return Ok(false),
    };
    signature_needs_transaction_core(&member.name.raw().0, &parsed, budget)
}

fn generic_call_ast_inventory_matches_with_fault<FFault>(
    ast: &ClassSourceMethodAst,
    caller: &PhysicalMethodId,
    invokes: &[SameClassInvokeUse],
    class_internal: &[u8],
    inventory_fault: &mut FFault,
    budget: &mut Budget,
) -> Result<bool>
where
    FFault: FnMut(&[u8], &PhysicalMethodId) -> Option<GenericCallInventoryFaultAction>,
{
    ast_inventory_matches_core(
        ast,
        caller,
        invokes,
        class_internal,
        budget,
        |owner, caller, expected| {
            if let Some(action) = inventory_fault(owner, caller) {
                match action {
                    GenericCallInventoryFaultAction::DropOneExpected => {
                        expected.pop();
                    }
                    GenericCallInventoryFaultAction::DropAllExpected => {
                        expected.clear();
                    }
                }
            }
        },
    )
}

fn signature_disposition(
    dispositions: &GenericSignatureDispositions,
    method: &ClassSourceMethod,
) -> GenericSignatureDisposition {
    dispositions.of(&method.item.identity, method.item.index)
}

struct RawIncomingCaller<'a> {
    invoke: &'a SameClassInvokeUse,
    caller: &'a PhysicalMethodId,
    caller_header: &'a MemberHeader,
    caller_ast: &'a ClassSourceMethodAst,
    body_values: &'a [SameClassBodyValueSite],
}

struct RawIncomingScope<'a> {
    invokes: &'a [SameClassInvokeUse],
    method_headers: &'a [MemberHeader],
    class_internal: &'a [u8],
}

struct RawDirectReturnContext<'a> {
    callee: &'a SameClassGenericMethodContract,
    callee_record: &'a ClassSourceMethod,
    callee_candidate: Option<&'a GenericReturnCandidate>,
    callee_attributes: &'a MemberAttributes,
    caller_record: &'a ClassSourceMethod,
    dispositions: &'a GenericSignatureDispositions,
    class_superclass: Option<&'a [u8]>,
    class_scope: &'a [TypeParameterErasure],
    bytes: &'a [u8],
    pool: &'a [CpEntryFacts],
    caller_init_record: Option<&'a InitRecord>,
}

fn prove_raw_same_class_void_incoming<FFault>(
    caller: RawIncomingCaller<'_>,
    scope: RawIncomingScope<'_>,
    callee: &SameClassGenericMethodContract,
    inventory_fault: &mut FFault,
    budget: &mut Budget,
) -> Result<bool>
where
    FFault: FnMut(&[u8], &PhysicalMethodId) -> Option<GenericCallInventoryFaultAction>,
{
    let RawIncomingCaller {
        invoke,
        caller,
        caller_header,
        caller_ast,
        body_values,
    } = caller;
    let RawIncomingScope {
        invokes,
        method_headers,
        class_internal,
    } = scope;
    prove_raw_void_incoming_core(
        invoke,
        caller,
        caller_header,
        caller_ast,
        body_values,
        method_headers,
        callee,
        class_internal,
        budget,
        |budget| {
            generic_call_ast_inventory_matches_with_fault(
                caller_ast,
                caller,
                invokes,
                class_internal,
                inventory_fault,
                budget,
            )
        },
    )
}

fn prove_raw_same_class_direct_return_incoming<FFault>(
    caller: RawIncomingCaller<'_>,
    scope: RawIncomingScope<'_>,
    direct: RawDirectReturnContext<'_>,
    inventory_fault: &mut FFault,
    budget: &mut Budget,
) -> Result<bool>
where
    FFault: FnMut(&[u8], &PhysicalMethodId) -> Option<GenericCallInventoryFaultAction>,
{
    let RawIncomingCaller {
        invoke,
        caller,
        caller_header,
        caller_ast,
        body_values,
    } = caller;
    let RawIncomingScope {
        invokes,
        method_headers,
        class_internal,
    } = scope;
    let RawDirectReturnContext {
        callee,
        callee_record,
        callee_candidate,
        callee_attributes,
        caller_record,
        dispositions,
        class_superclass,
        class_scope,
        bytes,
        pool,
        caller_init_record,
    } = direct;
    let callee_no_body_declaration_leaf =
        matches!(callee_record.outcome, ClassSourceOutcome::NoBody)
            && callee_record.no_body_kind == Some(NoBodyKind::Abstract)
            && signature_disposition(dispositions, callee_record).is_projected()
            && callee_record.declaration.is_some()
            && callee_candidate.is_none()
            && callee_attributes.throws_raw.is_empty();
    let caller_signature_projected =
        signature_disposition(dispositions, caller_record).is_projected();
    prove_raw_direct_return_incoming_core(
        invoke,
        caller,
        caller_header,
        caller_ast,
        body_values,
        invokes,
        method_headers,
        callee,
        callee_no_body_declaration_leaf,
        callee_candidate,
        caller_signature_projected,
        class_internal,
        class_superclass,
        caller_init_record,
        budget,
        |budget| {
            generic_call_ast_inventory_matches_with_fault(
                caller_ast,
                caller,
                invokes,
                class_internal,
                inventory_fault,
                budget,
            )
        },
        |budget| {
            let caller_attributes =
                match declared_member_attributes(bytes, caller_header, pool, budget) {
                    Ok(attributes) => attributes,
                    Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                        return Err(error);
                    }
                    Err(_) => return Ok(None),
                };
            match same_class_generic_method_contract_from_signature(
                caller_record.item.identity.clone(),
                caller_header,
                &caller_attributes,
                bytes,
                pool,
                class_scope,
                budget,
            ) {
                Ok(contract) => Ok(contract),
                Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => Err(error),
                Err(_) => Ok(None),
            }
        },
    )
}

fn generic_call_cast_marker(
    cast: &ClassSourceInvokeArgumentCast,
    budget: &mut Budget,
) -> Result<String> {
    let JavaType::Reference(type_name) = &cast.ty else {
        return Err(Error::unsupported(
            "generic_call_cast_marker_non_reference",
            "a generic call marker requires the already-proved reference upcast type",
        ));
    };
    let digits = |mut value: u64| {
        let mut count = 1u64;
        while value >= 10 {
            value /= 10;
            count += 1;
        }
        count
    };
    let bytes = "// jarde: same-class call at BCI ".len() as u64
        + digits(u64::from(cast.call_bci))
        + " pins argument ".len() as u64
        + digits(u64::try_from(cast.argument_index).unwrap_or(u64::MAX))
        + " to source type `".len() as u64
        + u64::try_from(type_name.len()).unwrap_or(u64::MAX)
        + 1;
    budget.poll()?;
    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
    budget.charge(CountedBudgetDimension::OutputBytes, bytes)?;
    Ok(format!(
        "// jarde: same-class call at BCI {} pins argument {} to source type `{}`",
        cast.call_bci, cast.argument_index, type_name
    ))
}

fn generic_call_method_init_record(method: &ClassSourceMethod) -> Option<&InitRecord> {
    match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report.init.as_ref(),
        _ => None,
    }
}

/// The member's Signature attribute count: a unique shell means the member's own generic
/// declaration is stated and can govern overload resolution while its projection is pending.
fn header_signature_shell_count(header: &MemberHeader) -> usize {
    header
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"Signature")
        .count()
}

struct OverloadCallerSite<'a> {
    invoke: &'a SameClassInvokeUse,
    caller: &'a SameClassGenericMethodContract,
    caller_ast: &'a ClassSourceMethodAst,
    caller_header: &'a MemberHeader,
    constructor_candidate: Option<&'a GenericConstructorCandidate>,
    body_values: &'a [SameClassBodyValueSite],
    invokes: &'a [SameClassInvokeUse],
    nested_call_sources: &'a [SameClassGenericArgumentSource],
    class_parameters: &'a [TypeParameter],
    class_superclass: Option<&'a [u8]>,
    class_interfaces: &'a [Vec<u8>],
    inventory_complete: bool,
}

struct OverloadLookupState<'a> {
    methods: &'a [ClassSourceMethod],
    dispositions: &'a GenericSignatureDispositions,
    method_headers: &'a [MemberHeader],
    staged: &'a BTreeMap<usize, GenericCallProjectionState>,
    raw_inputs: &'a BTreeMap<usize, GenericCallProjectionInput>,
    component_pending: &'a BTreeSet<usize>,
    class_internal: &'a [u8],
    class_scope: &'a [TypeParameterErasure],
    bytes: &'a [u8],
    pool: &'a [CpEntryFacts],
}

fn prove_generic_call_overload_site(
    site: OverloadCallerSite<'_>,
    lookup: &OverloadLookupState<'_>,
    budget: &mut Budget,
) -> Result<Option<Vec<ClassSourceInvokeArgumentCast>>> {
    let OverloadCallerSite {
        invoke,
        caller,
        caller_ast,
        caller_header,
        constructor_candidate,
        body_values,
        invokes,
        nested_call_sources,
        class_parameters,
        class_superclass,
        class_interfaces,
        inventory_complete,
    } = site;
    let init_record = lookup
        .methods
        .iter()
        .find(|method| method.item.identity == caller.method)
        .and_then(generic_call_method_init_record)
        .or_else(|| constructor_candidate.map(|candidate| &candidate.init));
    prove_overload_site_core(
        invoke,
        caller,
        caller_ast,
        caller_header,
        init_record,
        body_values,
        invokes,
        nested_call_sources,
        lookup.class_internal,
        lookup.class_scope,
        class_parameters,
        class_superclass,
        class_interfaces,
        inventory_complete,
        lookup.methods.len() == lookup.method_headers.len(),
        budget,
        |budget| same_class_overload_candidates(lookup, &invoke.name, budget),
    )
}

fn same_class_overload_candidates(
    lookup: &OverloadLookupState<'_>,
    name: &[u8],
    budget: &mut Budget,
) -> Result<Option<Vec<SameClassOverloadCandidate>>> {
    let OverloadLookupState {
        methods,
        dispositions,
        method_headers,
        staged,
        raw_inputs,
        component_pending,
        class_internal,
        class_scope,
        bytes,
        pool,
    } = *lookup;
    same_class_overload_candidates_core(
        method_headers,
        name,
        class_internal,
        budget,
        |index| {
            let record = methods.get(index)?;
            let (projected, declaration_present) = if let Some(state) = staged.get(&index) {
                (
                    state.generic_signature.is_projected(),
                    state.declaration.is_some(),
                )
            } else if component_pending.contains(&index) {
                let state = raw_inputs.get(&index)?.projection_state.as_ref()?;
                (
                    state.generic_signature.is_projected()
                        || (!signature_disposition(dispositions, record).is_refused()
                            && header_signature_shell_count(&method_headers[index]) == 1),
                    state.declaration.is_some(),
                )
            } else {
                (
                    signature_disposition(dispositions, record).is_projected(),
                    record.declaration.is_some(),
                )
            };
            Some((&record.item.identity, projected, declaration_present))
        },
        |index, budget| {
            let Some(record) = methods.get(index) else {
                return Ok(None);
            };
            let header = &method_headers[index];
            let (projection, record_projected) = if let Some(state) = staged.get(&index) {
                (Some(state), true)
            } else if component_pending.contains(&index) {
                (
                    raw_inputs
                        .get(&index)
                        .and_then(|input| input.projection_state.as_ref()),
                    signature_disposition(dispositions, record).is_projected(),
                )
            } else {
                (
                    None,
                    signature_disposition(dispositions, record).is_projected(),
                )
            };
            let attributes = match declared_member_attributes(bytes, header, pool, budget) {
                Ok(attributes) => attributes,
                Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                    return Err(error);
                }
                Err(_) => return Ok(None),
            };
            let contract = match projection {
                Some(state) if state.generic_signature.is_projected() => {
                    staged_same_class_generic_method_contract_with_state(
                        record,
                        state,
                        header,
                        &attributes,
                        SignatureClassPool {
                            bytes,
                            pool,
                            class_scope,
                        },
                        budget,
                    )
                }
                other => {
                    let presented = match other {
                        Some(_) => {
                            component_pending.contains(&index)
                                && !signature_disposition(dispositions, record).is_refused()
                                && header_signature_shell_count(header) == 1
                        }
                        None => record_projected,
                    };
                    match presented {
                        true => same_class_generic_method_contract_from_signature(
                            record.item.identity.clone(),
                            header,
                            &attributes,
                            bytes,
                            pool,
                            class_scope,
                            budget,
                        ),
                        false => {
                            match other.and_then(|state| {
                                component_pending.contains(&index).then(|| {
                                    staged_same_class_generic_method_contract_with_state(
                                        record,
                                        state,
                                        header,
                                        &attributes,
                                        SignatureClassPool {
                                            bytes,
                                            pool,
                                            class_scope,
                                        },
                                        budget,
                                    )
                                })
                            }) {
                                Some(contract) => contract,
                                None => Ok(None),
                            }
                        }
                    }
                }
            };
            match contract {
                Ok(contract) => Ok(contract),
                Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => Err(error),
                Err(_) => Ok(None),
            }
        },
    )
}

/// Retained per-method AST bundle used when proving generic call components.
pub type GenericCallMethodAst = (
    PhysicalMethodId,
    ClassSourceMethodAst,
    Option<GenericConstructorCandidate>,
    Option<AnonymousAllocationScan>,
);

/// Immutable class-level context for projecting same-class generic call components.
pub struct GenericCallClassContext<'a> {
    pub definition: &'a PhysicalDefinitionId,
    pub class_internal: &'a [u8],
    pub class_scope: &'a [TypeParameterErasure],
    pub class_parameters: &'a [TypeParameter],
    pub class_signature_present: bool,
    pub class_flags: u16,
    pub class_superclass: Option<&'a [u8]>,
    pub class_interfaces: &'a [Vec<u8>],
    pub resolved_inner_classes: &'a [ResolvedInnerClass],
    pub physical_fields: &'a [MemberHeader],
    pub bytes: &'a [u8],
    pub pool: &'a [CpEntryFacts],
    pub source_target: SourceTarget,
}

/// Borrowed member facts and use inventories for generic call component projection.
pub struct GenericCallMemberInputs<'a> {
    pub generic_returns: &'a GenericReturnCandidates,
    pub method_headers: &'a [MemberHeader],
    pub invokes: &'a [SameClassInvokeUse],
    pub field_uses: &'a [SameClassFieldUse],
    pub member_use_scans: &'a [MemberUseScan],
    pub method_asts: &'a [GenericCallMethodAst],
    pub use_facts: SameClassUseFacts<'a>,
}

/// Mutable class-source tables updated atomically as generic call components commit.
pub struct GenericCallMutState<'a> {
    pub methods: &'a mut [ClassSourceMethod],
    pub body_proofs: &'a mut GenericMethodBodyProofs,
    pub dispositions: &'a mut GenericSignatureDispositions,
}

/// Publish connected same-class generic call candidates as one class-local transaction. Every
/// call into a member in a component is checked against its exact physical AST/SSA site before
/// any staged record is installed; any missing caller, opaque consumer, cycle, or failed final
/// Signature projection restores the component's pre-projection erased records.
pub fn project_generic_call_components<C, FFault>(
    mut inputs: Vec<GenericCallProjectionInput>,
    class: GenericCallClassContext<'_>,
    members: GenericCallMemberInputs<'_>,
    state: GenericCallMutState<'_>,
    committer: &mut C,
    mut inventory_fault: FFault,
    budget: &mut Budget,
) -> Result<()>
where
    C: GenericPlanCommitter,
    FFault: FnMut(&[u8], &PhysicalMethodId) -> Option<GenericCallInventoryFaultAction>,
{
    let GenericCallClassContext {
        definition,
        class_internal,
        class_scope,
        class_parameters,
        class_signature_present,
        class_flags,
        class_superclass,
        class_interfaces,
        resolved_inner_classes,
        physical_fields,
        bytes,
        pool,
        source_target,
    } = class;
    let GenericCallMemberInputs {
        generic_returns,
        method_headers,
        invokes,
        field_uses,
        member_use_scans,
        method_asts,
        use_facts,
    } = members;
    let GenericCallMutState {
        methods,
        body_proofs,
        dispositions,
    } = state;
    if inputs.is_empty() {
        return Ok(());
    }
    let preflight = budget.poll().and_then(|()| {
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(
                inputs
                    .len()
                    .saturating_add(invokes.len())
                    .saturating_add(method_asts.len()),
            )
            .unwrap_or(u64::MAX),
        )
    });
    if let Err(stop) = preflight {
        for input in &mut inputs {
            if input.index < methods.len() {
                if matches!(methods[input.index].outcome, ClassSourceOutcome::NoBody)
                    && methods[input.index].no_body_kind == Some(NoBodyKind::Abstract)
                    && signature_disposition(dispositions, &methods[input.index]).is_projected()
                    && methods[input.index].declaration.is_some()
                {
                    continue;
                }
                if signature_disposition(dispositions, &methods[input.index]).is_refused() {
                    continue;
                }
                if let Some(state) = input.projection_state.take() {
                    methods[input.index].install_generic_call_projection_state(state, dispositions);
                }
            }
        }
        return Err(stop);
    }
    let mut input_by_method = HashMap::new();
    let mut input_by_target = HashMap::new();
    for input in &inputs {
        if input.index >= methods.len() || input.index >= method_headers.len() {
            continue;
        }
        let Some(method) = methods.get(input.index) else {
            continue;
        };
        let identity = &method.item.identity;
        input_by_method.insert(identity, input.index);
        input_by_target.insert((&identity.name.0, &identity.descriptor.0), input.index);
    }
    let ast_members = method_asts
        .iter()
        .map(|(method, _, _, _)| method)
        .collect::<HashSet<_>>();
    let mut transaction_members = BTreeSet::new();
    for input in &inputs {
        if input.index < methods.len()
            && !signature_disposition(dispositions, &methods[input.index]).is_projected()
            && ast_members.contains(&&methods[input.index].item.identity)
        {
            transaction_members.insert(input.index);
        }
    }
    for invoke in invokes {
        if invoke.owner.as_slice() != class_internal {
            continue;
        }
        if let Some(index) = input_by_target.get(&(&invoke.name, &invoke.descriptor)) {
            transaction_members.insert(*index);
        }
        if let Some(index) = input_by_method.get(&&invoke.physical_caller) {
            transaction_members.insert(*index);
        }
    }
    drop(input_by_method);
    drop(input_by_target);
    drop(ast_members);
    if let Err(stop) = budget.poll() {
        for input in &mut inputs {
            if input.index < methods.len() {
                if matches!(methods[input.index].outcome, ClassSourceOutcome::NoBody)
                    && methods[input.index].no_body_kind == Some(NoBodyKind::Abstract)
                    && signature_disposition(dispositions, &methods[input.index]).is_projected()
                    && methods[input.index].declaration.is_some()
                {
                    continue;
                }
                if signature_disposition(dispositions, &methods[input.index]).is_refused() {
                    continue;
                }
                if let Some(state) = input.projection_state.take() {
                    methods[input.index].install_generic_call_projection_state(state, dispositions);
                }
            }
        }
        return Err(stop);
    }
    if !use_facts.complete {
        for input in &mut inputs {
            if transaction_members.contains(&input.index)
                && !(matches!(methods[input.index].outcome, ClassSourceOutcome::NoBody)
                    && methods[input.index].no_body_kind == Some(NoBodyKind::Abstract)
                    && signature_disposition(dispositions, &methods[input.index]).is_projected()
                    && methods[input.index].declaration.is_some())
                && !signature_disposition(dispositions, &methods[input.index]).is_refused()
                && let Some(state) = input.projection_state.take()
            {
                methods[input.index].install_generic_call_projection_state(state, dispositions);
            }
        }
        return Ok(());
    }
    let mut input_by_index = BTreeMap::new();
    for input in inputs {
        if input.index >= methods.len() || input.index >= method_headers.len() {
            continue;
        }
        input_by_index.insert(input.index, input);
    }
    let mut committed_members = BTreeSet::new();
    let transaction_result = (|| -> Result<()> {
        let candidates = input_by_index.keys().copied().collect::<Vec<_>>();
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(methods.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(u64::try_from(method_asts.len()).unwrap_or(u64::MAX)),
        )?;
        budget.charge(
            CountedBudgetDimension::IrItems,
            u64::try_from(method_asts.len()).unwrap_or(u64::MAX),
        )?;
        let mut method_indexes = HashMap::with_capacity(method_asts.len());
        for (identity, _, _, _) in method_asts {
            budget.poll()?;
            let mut index = None;
            for (method_index, method) in methods.iter().enumerate() {
                budget.poll()?;
                if method.item.identity == *identity {
                    index = Some(method_index);
                    break;
                }
            }
            if let Some(index) = index {
                method_indexes.entry(identity).or_insert(index);
            }
        }
        let index_for_method = |method: &PhysicalMethodId| method_indexes.get(&method).copied();
        let mut dependencies = Vec::new();
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(invokes.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(u64::try_from(input_by_index.len()).unwrap_or(u64::MAX)),
        )?;
        let mut couplings = Vec::new();
        for invoke in invokes {
            budget.poll()?;
            if invoke.owner.as_slice() != class_internal || invoke.name.starts_with(b"<") {
                continue;
            }
            let caller = index_for_method(&invoke.physical_caller)
                .filter(|caller| input_by_index.contains_key(caller));
            let arity = descriptor_arity(&invoke.descriptor);
            let competitors = input_by_index
                .keys()
                .copied()
                .filter(|index| {
                    let header = &method_headers[*index];
                    header.name.raw().0 == invoke.name
                        && descriptor_arity(&header.descriptor.raw().0) == arity
                })
                .collect::<Vec<_>>();
            let mut coupled = competitors.clone();
            if let Some(caller) = caller
                && !coupled.contains(&caller)
            {
                coupled.push(caller);
            }
            for (first, second) in coupled.iter().zip(coupled.iter().skip(1)) {
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                couplings.push(GenericDeclarationEdge {
                    a: GenericDeclarationNode::Method(*first),
                    b: GenericDeclarationNode::Method(*second),
                    kind: GenericDeclarationEdgeKind::SiblingOverload,
                });
            }
            for competitor in competitors {
                budget.poll()?;
                let header = &method_headers[competitor];
                if header.name.raw().0 != invoke.name
                    || header.descriptor.raw().0 != invoke.descriptor
                {
                    continue;
                }
                let Some(caller) = caller else {
                    continue;
                };
                let is_physical_self_call = methods[caller].item.identity.name.0 == invoke.name
                    && methods[caller].item.identity.descriptor.0 == invoke.descriptor;
                if competitor != caller || is_physical_self_call {
                    dependencies.push(GenericCallDependency {
                        caller,
                        callee: competitor,
                    });
                    couplings.push(GenericDeclarationEdge {
                        a: GenericDeclarationNode::Method(caller),
                        b: GenericDeclarationNode::Method(competitor),
                        kind: GenericDeclarationEdgeKind::DirectCall,
                    });
                }
            }
        }
        let candidate_nodes = candidates
            .iter()
            .map(|index| GenericDeclarationNode::Method(*index))
            .collect::<Vec<_>>();
        let groups = generic_declaration_components(&candidate_nodes, &couplings, budget)?;
        let mut components = Vec::new();
        for group in groups {
            budget.poll()?;
            let members = group
                .into_iter()
                .map(|node| match node {
                    GenericDeclarationNode::Method(index) => index,
                    other => unreachable!("call components only stage methods, got {other:?}"),
                })
                .collect::<Vec<_>>();
            let call_edges = dependencies
                .iter()
                .filter(|edge| members.contains(&edge.caller) && members.contains(&edge.callee))
                .copied()
                .collect::<Vec<_>>();
            let pieces = generic_call_components(&members, &call_edges, budget)?;
            let mut order = Vec::with_capacity(members.len());
            let mut closed = true;
            for piece in pieces {
                match piece.order {
                    Some(mut piece_order) => order.append(&mut piece_order),
                    None => {
                        closed = false;
                        break;
                    }
                }
            }
            components.push(GenericCallComponent {
                members,
                order: closed.then_some(order),
            });
        }
        let component_pending_set =
            |members: &[usize]| members.iter().copied().collect::<BTreeSet<usize>>();
        for component in components {
            budget.poll()?;
            let mut group_closed = component.order.is_some();
            let component_pending = component_pending_set(&component.members);
            macro_rules! reject_generic_call_component {
                () => {{
                    group_closed = false;
                }};
            }
            macro_rules! staged_generic_contract {
                ($record:expr, $state:expr, $header:expr, $attributes:expr) => {{
                    match staged_same_class_generic_method_contract_with_state(
                        $record,
                        $state,
                        $header,
                        $attributes,
                        SignatureClassPool {
                            bytes,
                            pool,
                            class_scope,
                        },
                        budget,
                    ) {
                        Ok(contract) => contract,
                        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                            return Err(error);
                        }
                        Err(_) => None,
                    }
                }};
            }
            macro_rules! published_generic_contract {
                ($index:expr) => {{
                    let index = $index;
                    let record = &methods[index];
                    if !signature_disposition(dispositions, record).is_projected()
                        || record.declaration.is_none()
                    {
                        None
                    } else {
                        let attributes = match declared_member_attributes(
                            bytes,
                            &method_headers[index],
                            pool,
                            budget,
                        ) {
                            Ok(attributes) => Some(attributes),
                            Err(
                                error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. }),
                            ) => {
                                return Err(error);
                            }
                            Err(_) => None,
                        };
                        if let Some(attributes) = attributes {
                            match same_class_generic_method_contract_from_signature(
                                record.item.identity.clone(),
                                &method_headers[index],
                                &attributes,
                                bytes,
                                pool,
                                class_scope,
                                budget,
                            ) {
                                Ok(contract) => contract,
                                Err(
                                    error
                                    @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. }),
                                ) => {
                                    return Err(error);
                                }
                                Err(_) => None,
                            }
                        } else {
                            None
                        }
                    }
                }};
            }

            let mut has_edge = false;
            for edge in &dependencies {
                budget.poll()?;
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                if component.members.binary_search(&edge.caller).is_ok()
                    && component.members.binary_search(&edge.callee).is_ok()
                {
                    has_edge = true;
                    break;
                }
            }
            if !has_edge {
                'target_invokes: for invoke in invokes {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if invoke.owner.as_slice() != class_internal {
                        continue;
                    }
                    for index in &component.members {
                        budget.poll()?;
                        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                        let header = &method_headers[*index];
                        if header.name.raw().0 == invoke.name
                            && descriptor_arity(&header.descriptor.raw().0)
                                == descriptor_arity(&invoke.descriptor)
                        {
                            has_edge = true;
                            break 'target_invokes;
                        }
                    }
                }
            }
            if !has_edge {
                for invoke in invokes {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if invoke.owner.as_slice() == class_internal
                        && !invoke.name.starts_with(b"<")
                        && index_for_method(&invoke.physical_caller)
                            .is_some_and(|caller| component.members.binary_search(&caller).is_ok())
                    {
                        has_edge = true;
                        break;
                    }
                }
            }
            if !has_edge {
                'member_asts: for index in &component.members {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if signature_disposition(dispositions, &methods[*index]).is_projected()
                        || !input_by_index.contains_key(index)
                    {
                        continue;
                    }
                    let identity = &methods[*index].item.identity;
                    for (method, _, _, _) in method_asts {
                        budget.poll()?;
                        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                        if method == identity {
                            has_edge = true;
                            break 'member_asts;
                        }
                    }
                }
            }
            if !has_edge {
                for index in &component.members {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    let list_body_candidate = generic_returns
                        .of(&methods[*index].item.identity, methods[*index].item.index)
                        .is_some_and(|candidate| {
                            matches!(
                                &candidate.value,
                                GenericReturnValue::CompleteBody {
                                    parameter_read_bcis,
                                    ..
                                } if !parameter_read_bcis.is_empty()
                            )
                        });
                    if list_body_candidate && input_by_index.contains_key(index) {
                        has_edge = true;
                        break;
                    }
                }
            }
            if !has_edge {
                continue;
            }
            let mut staged = BTreeMap::<usize, GenericCallProjectionState>::new();
            let mut staged_call_casts =
                BTreeMap::<usize, Vec<ClassSourceInvokeArgumentCast>>::new();
            let mut staged_presentation_removals =
                BTreeMap::<usize, Vec<ClassSourceInvokeArgumentPresentationCast>>::new();
            if group_closed {
                let order = component.order.as_deref().unwrap_or_default();
                if order.len() != component.members.len() {
                    reject_generic_call_component!();
                } else {
                    for index in order {
                        budget.poll()?;
                        budget.charge(
                            CountedBudgetDimension::AnalysisSteps,
                            u64::try_from(
                                method_asts
                                    .len()
                                    .saturating_add(member_use_scans.len())
                                    .saturating_add(invokes.len()),
                            )
                            .unwrap_or(u64::MAX),
                        )?;

                        let Some(input) = input_by_index.get(index) else {
                            reject_generic_call_component!();
                            break;
                        };
                        let record = &methods[*index];
                        if matches!(record.outcome, ClassSourceOutcome::NoBody)
                            && record.no_body_kind == Some(NoBodyKind::Abstract)
                            && signature_disposition(dispositions, record).is_projected()
                            && record.declaration.is_some()
                        {
                            let projection_state = record.generic_call_projection_state(
                                signature_disposition(dispositions, record),
                                budget,
                            )?;
                            if staged_generic_contract!(
                                record,
                                &projection_state,
                                &method_headers[*index],
                                &input.attributes
                            )
                            .is_none()
                            {
                                reject_generic_call_component!();
                                break;
                            }
                            staged.insert(*index, projection_state);
                            continue;
                        }
                        let Some(mut projection_state) = input
                            .projection_state
                            .as_ref()
                            .map(|state| state.clone_raw_for_stage(budget))
                            .transpose()?
                        else {
                            reject_generic_call_component!();
                            break;
                        };
                        let caller_contract =
                            match same_class_generic_method_contract_from_signature(
                                record.item.identity.clone(),
                                &method_headers[*index],
                                &input.attributes,
                                bytes,
                                pool,
                                class_scope,
                                budget,
                            ) {
                                Ok(contract) => contract,
                                Err(
                                    error
                                    @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. }),
                                ) => {
                                    return Err(error);
                                }
                                Err(_) => {
                                    reject_generic_call_component!();
                                    break;
                                }
                            };
                        let Some(caller_contract) = caller_contract else {
                            reject_generic_call_component!();
                            break;
                        };
                        let mut caller_ast = None;
                        let mut caller_constructor_candidate = None;
                        for (method, ast, constructor_candidate, _) in method_asts {
                            budget.poll()?;
                            if method == &record.item.identity {
                                caller_ast = Some(ast);
                                caller_constructor_candidate = constructor_candidate.as_ref();
                                break;
                            }
                        }
                        let (Some(caller_ast), caller_constructor_candidate) =
                            (caller_ast, caller_constructor_candidate)
                        else {
                            reject_generic_call_component!();
                            break;
                        };
                        if !generic_call_ast_inventory_matches_with_fault(
                            caller_ast,
                            &record.item.identity,
                            invokes,
                            class_internal,
                            &mut inventory_fault,
                            budget,
                        )? {
                            reject_generic_call_component!();
                            break;
                        }
                        let signature_candidate = generic_returns
                            .of(&record.item.identity, record.item.index)
                            .filter(|candidate| !candidate.is_static_member_creation());
                        let caller_init_record =
                            generic_call_method_init_record(record).or_else(|| {
                                caller_constructor_candidate
                                    .as_ref()
                                    .map(|candidate| &candidate.init)
                            });
                        let mut body_scan = None;
                        for scan in member_use_scans {
                            budget.poll()?;
                            if scan.member.as_ref() == Some(&record.item.identity) {
                                body_scan = Some(scan);
                                break;
                            }
                        }
                        let Some(body_scan) = body_scan else {
                            reject_generic_call_component!();
                            break;
                        };
                        let mut validated_return_calls = Vec::new();
                        let mut validated_call_bcis = Vec::new();
                        let mut validated_overload_call_bcis = Vec::new();
                        let mut call_casts = Vec::new();
                        let mut presentation_removals = Vec::new();
                        let mut nested_call_sources = Vec::new();
                        let mut caller_invokes = Vec::new();
                        for invoke in invokes {
                            budget.poll()?;
                            if invoke.physical_caller == record.item.identity
                                && invoke.owner.as_slice() == class_internal
                            {
                                caller_invokes.push(invoke);
                            }
                        }
                        caller_invokes.sort_by_key(|invoke| invoke.bci);

                        for invoke in caller_invokes {
                            budget.poll()?;
                            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                            if !invoke.name.starts_with(b"<") {
                                let overload_lookup = OverloadLookupState {
                                    methods,
                                    dispositions,
                                    method_headers,
                                    staged: &staged,
                                    raw_inputs: &input_by_index,
                                    component_pending: &component_pending,
                                    class_internal,
                                    class_scope,
                                    bytes,
                                    pool,
                                };
                                let overload_proof = prove_generic_call_overload_site(
                                    OverloadCallerSite {
                                        invoke,
                                        caller: &caller_contract,
                                        caller_ast,
                                        caller_header: &method_headers[*index],
                                        constructor_candidate: caller_constructor_candidate,
                                        body_values: &body_scan.body_values,
                                        invokes,
                                        nested_call_sources: &nested_call_sources,
                                        class_parameters,
                                        class_superclass,
                                        class_interfaces,
                                        inventory_complete: use_facts.complete,
                                    },
                                    &overload_lookup,
                                    budget,
                                )?;

                                let Some(casts) = overload_proof else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                call_casts.extend(casts);
                                validated_overload_call_bcis.push(invoke.bci);
                            }
                            let mut callee_index = None;
                            for callee in &component.members {
                                budget.poll()?;
                                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                                if method_headers[*callee].name.raw().0 == invoke.name
                                    && method_headers[*callee].descriptor.raw().0
                                        == invoke.descriptor
                                {
                                    callee_index = Some(*callee);
                                    break;
                                }
                            }
                            let callee_contract = if let Some(callee_index) = callee_index {
                                let Some(callee_record) = staged.get(&callee_index) else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                let Some(callee_input) = input_by_index.get(&callee_index) else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                staged_generic_contract!(
                                    &methods[callee_index],
                                    callee_record,
                                    &method_headers[callee_index],
                                    &callee_input.attributes
                                )
                            } else if invoke.name.starts_with(b"<") {
                                continue;
                            } else {
                                let mut published_index = None;
                                let mut duplicate = false;
                                for (candidate_index, header) in method_headers.iter().enumerate() {
                                    budget.poll()?;
                                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                                    if header.name.raw().0 == invoke.name
                                        && header.descriptor.raw().0 == invoke.descriptor
                                        && published_index.replace(candidate_index).is_some()
                                    {
                                        duplicate = true;
                                        break;
                                    }
                                }
                                if duplicate {
                                    reject_generic_call_component!();
                                    break;
                                }
                                let Some(published_index) = published_index else {
                                    continue;
                                };
                                if input_by_index.contains_key(&published_index) {
                                    reject_generic_call_component!();
                                    break;
                                }
                                let published_record = &methods[published_index];
                                if !signature_disposition(dispositions, published_record)
                                    .is_projected()
                                    || published_record.declaration.is_none()
                                {
                                    continue;
                                }
                                published_generic_contract!(published_index)
                            };
                            let Some(callee_contract) = callee_contract else {
                                reject_generic_call_component!();
                                break;
                            };
                            let Some(direct_return) = prove_generic_call_site_from_ast(
                                invoke,
                                &caller_contract,
                                &callee_contract,
                                caller_ast,
                                &method_headers[*index],
                                caller_init_record,
                                field_uses,
                                &body_scan.body_values,
                                class_internal,
                                class_superclass,
                                class_scope,
                                class_parameters,
                                physical_fields,
                                invokes,
                                &nested_call_sources,
                                budget,
                            )?
                            else {
                                reject_generic_call_component!();
                                break;
                            };
                            presentation_removals.extend(direct_return.presentation_removals);
                            validated_call_bcis.push(invoke.bci);
                            if direct_return.direct_return {
                                validated_return_calls.push(
                                    SameClassGenericBodyReturnSource::Call {
                                        bci: invoke.bci,
                                        opcode: invoke.opcode,
                                        owner: invoke.owner.clone(),
                                        name: invoke.name.clone(),
                                        descriptor: invoke.descriptor.clone(),
                                    },
                                );
                            }
                            if let Some(result_type) = direct_return.result_type {
                                nested_call_sources.push(SameClassGenericArgumentSource {
                                    caller: caller_contract.method.clone(),
                                    origin: SameClassGenericArgumentOrigin::NestedCall {
                                        bci: invoke.bci,
                                        opcode: invoke.opcode,
                                        owner: invoke.owner.clone(),
                                        name: invoke.name.clone(),
                                        descriptor: invoke.descriptor.clone(),
                                    },
                                    source_type: result_type,
                                    caller_method_parameters: caller_contract
                                        .method_parameters
                                        .clone(),
                                });
                            }
                        }
                        if !group_closed {
                            break;
                        }
                        {
                            let body_ast = caller_ast;
                            let body_summary = class_source_method_body_consumers(body_ast, budget)
                                .map_err(|stop| {
                                    enum_projection_stop_error(
                                        stop,
                                        "same-class generic method body proof",
                                        "generic_call_ast_missing",
                                    )
                                })?;
                            if let Some(body_summary) = body_summary {
                                let Some(formals) = class_source_method_formal_names(
                                    body_ast, budget,
                                )
                                .map_err(|stop| {
                                    enum_projection_stop_error(
                                        stop,
                                        "same-class generic method formals",
                                        "generic_call_ast_missing",
                                    )
                                })?
                                else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                let body_proof = prove_generic_method_body(
                                    &record.item.identity,
                                    &caller_contract,
                                    &formals,
                                    &body_summary,
                                    &body_scan.body_values,
                                    &body_scan.allocations,
                                    &validated_return_calls,
                                    &validated_call_bcis,
                                    &validated_overload_call_bcis,
                                    field_uses,
                                    invokes,
                                    physical_fields,
                                    class_internal,
                                    class_scope,
                                    class_parameters,
                                    caller_constructor_candidate,
                                    caller_init_record.or(body_summary.init_record.as_ref()),
                                    class_superclass,
                                    &method_headers[*index],
                                    budget,
                                )?;

                                projection_state.same_class_generic_body_proof = body_proof;
                                if !validated_return_calls.is_empty()
                                    && projection_state.same_class_generic_body_proof.is_none()
                                {
                                    reject_generic_call_component!();
                                    break;
                                }
                            } else if !validated_return_calls.is_empty() {
                                reject_generic_call_component!();
                                break;
                            }
                        }
                        let binding = prove_same_class_method_binding(
                            class_internal,
                            class_superclass,
                            class_interfaces,
                            method_headers,
                            *index,
                            &use_facts,
                            budget,
                        )?;
                        let binding = match binding {
                            SameClassBinding::OverloadPending
                                if projection_state
                                    .same_class_generic_body_proof
                                    .as_ref()
                                    .is_some_and(|proof| proof.method == record.item.identity)
                                    || (signature_candidate.is_some()
                                        || caller_constructor_candidate.is_some()) =>
                            {
                                SameClassBinding::Proven
                            }
                            binding => binding,
                        };
                        let this_delegate_bci = unproved_same_class_this_delegate_bci(
                            class_internal,
                            &method_headers[*index],
                            &use_facts,
                            budget,
                        )?;
                        let mut enum_constructor_signature = EnumConstructorSignature::default();
                        let projection = project_method_signature_with_state(
                            record,
                            &mut projection_state,
                            &mut enum_constructor_signature,
                            &method_headers[*index],
                            &input.attributes,
                            signature_candidate,
                            caller_constructor_candidate,
                            physical_fields,
                            bytes,
                            pool,
                            class_internal,
                            class_flags,
                            class_superclass,
                            class_interfaces,
                            class_scope,
                            class_signature_present,
                            resolved_inner_classes,
                            binding,
                            this_delegate_bci,
                            source_target,
                            budget,
                        )?;

                        if !projection_state.generic_signature.is_projected()
                            || projection == SignatureProjection::DeferredSameClass
                        {
                            reject_generic_call_component!();
                            break;
                        }
                        if !call_casts.is_empty() || !presentation_removals.is_empty() {
                            let original_ast = caller_ast;
                            let original_emitted =
                                emit_class_source_method_ast(original_ast, 4, budget).map_err(
                                    |stop| {
                                        enum_projection_stop_error(
                                            stop,
                                            "same-class overload source-body check",
                                            "generic_call_ast_missing",
                                        )
                                    },
                                )?;
                            let Some(projected_ast) = project_class_source_generic_edits(
                                original_ast,
                                &presentation_removals,
                                &call_casts,
                                budget,
                            )
                            .map_err(|stop| {
                                enum_projection_stop_error(
                                    stop,
                                    "same-class overload cast projection",
                                    "generic_call_ast_missing",
                                )
                            })?
                            else {
                                reject_generic_call_component!();
                                break;
                            };
                            let emitted = emit_class_source_method_ast(&projected_ast, 4, budget)
                                .map_err(|stop| {
                                enum_projection_stop_error(
                                    stop,
                                    "same-class overload cast emission",
                                    "generic_call_ast_missing",
                                )
                            })?;
                            budget.poll()?;
                            budget.charge(
                                CountedBudgetDimension::AnalysisSteps,
                                u64::try_from(call_casts.len()).unwrap_or(u64::MAX),
                            )?;
                            let markers = call_casts
                                .iter()
                                .map(|cast| generic_call_cast_marker(cast, budget))
                                .collect::<Result<Vec<_>>>()?;
                            if !projection_state.project_generic_call_arguments(
                                record,
                                &original_emitted,
                                &emitted,
                                &markers,
                                budget,
                            )? {
                                reject_generic_call_component!();
                                break;
                            }
                        }
                        staged_call_casts.insert(*index, call_casts);
                        staged_presentation_removals.insert(*index, presentation_removals);
                        staged.insert(*index, projection_state);
                    }
                }
            }
            if group_closed {
                for index in &component.members {
                    let Some(input) = input_by_index.get(index) else {
                        reject_generic_call_component!();
                        break;
                    };
                    let Some(record) = staged.get(index) else {
                        reject_generic_call_component!();
                        break;
                    };
                    if staged_generic_contract!(
                        &methods[*index],
                        record,
                        &method_headers[*index],
                        &input.attributes
                    )
                    .is_none()
                    {
                        reject_generic_call_component!();
                        break;
                    }
                }
            }
            if group_closed {
                for index in &component.members {
                    budget.poll()?;
                    budget.charge(
                        CountedBudgetDimension::AnalysisSteps,
                        u64::try_from(
                            method_asts
                                .len()
                                .saturating_add(member_use_scans.len())
                                .saturating_add(invokes.len()),
                        )
                        .unwrap_or(u64::MAX),
                    )?;
                    let Some(input) = input_by_index.get(index) else {
                        reject_generic_call_component!();
                        break;
                    };
                    let expected_method = &methods[*index].item.identity;
                    let Some(record) = staged.get(index) else {
                        reject_generic_call_component!();
                        break;
                    };
                    if matches!(methods[*index].outcome, ClassSourceOutcome::NoBody) {
                        continue;
                    }
                    let mut caller_ast = None;
                    let mut caller_constructor_candidate = None;
                    for (method, ast, constructor_candidate, _) in method_asts {
                        budget.poll()?;
                        if method == expected_method {
                            caller_ast = Some(ast);
                            caller_constructor_candidate = constructor_candidate.as_ref();
                            break;
                        }
                    }
                    let mut body_scan = None;
                    for scan in member_use_scans {
                        budget.poll()?;
                        if scan.member.as_ref() == Some(expected_method) {
                            body_scan = Some(scan);
                            break;
                        }
                    }
                    let (Some(caller_ast), Some(body_scan)) = (caller_ast, body_scan) else {
                        reject_generic_call_component!();
                        break;
                    };
                    let caller_init_record = generic_call_method_init_record(&methods[*index])
                        .or_else(|| {
                            caller_constructor_candidate
                                .as_ref()
                                .map(|candidate| &candidate.init)
                        });
                    let Some(caller_contract) = staged_generic_contract!(
                        &methods[*index],
                        record,
                        &method_headers[*index],
                        &input.attributes
                    ) else {
                        reject_generic_call_component!();
                        break;
                    };
                    let mut final_casts = Vec::new();
                    let mut final_presentation_removals = Vec::new();
                    let mut nested_call_sources = Vec::new();
                    let mut caller_invokes = Vec::new();
                    for invoke in invokes {
                        budget.poll()?;
                        if invoke.physical_caller == *expected_method
                            && invoke.owner.as_slice() == class_internal
                        {
                            caller_invokes.push(invoke);
                        }
                    }
                    caller_invokes.sort_by_key(|invoke| invoke.bci);
                    for invoke in caller_invokes {
                        budget.poll()?;
                        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                        if !invoke.name.starts_with(b"<") {
                            let overload_lookup = OverloadLookupState {
                                methods,
                                dispositions,
                                method_headers,
                                staged: &staged,
                                raw_inputs: &input_by_index,
                                component_pending: &component_pending,
                                class_internal,
                                class_scope,
                                bytes,
                                pool,
                            };
                            let Some(casts) = prove_generic_call_overload_site(
                                OverloadCallerSite {
                                    invoke,
                                    caller: &caller_contract,
                                    caller_ast,
                                    caller_header: &method_headers[*index],
                                    constructor_candidate: caller_constructor_candidate,
                                    body_values: &body_scan.body_values,
                                    invokes,
                                    nested_call_sources: &nested_call_sources,
                                    class_parameters,
                                    class_superclass,
                                    class_interfaces,
                                    inventory_complete: use_facts.complete,
                                },
                                &overload_lookup,
                                budget,
                            )?
                            else {
                                reject_generic_call_component!();
                                break;
                            };
                            final_casts.extend(casts);
                        }
                        let mut callee_index = None;
                        let mut duplicate = false;
                        for (candidate_index, header) in method_headers.iter().enumerate() {
                            budget.poll()?;
                            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                            if header.name.raw().0 == invoke.name
                                && header.descriptor.raw().0 == invoke.descriptor
                                && callee_index.replace(candidate_index).is_some()
                            {
                                duplicate = true;
                                break;
                            }
                        }
                        if duplicate {
                            reject_generic_call_component!();
                            break;
                        }
                        let Some(callee_index) = callee_index else {
                            continue;
                        };
                        let callee_contract =
                            if component.members.binary_search(&callee_index).is_ok() {
                                let Some(callee_input) = input_by_index.get(&callee_index) else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                let Some(callee_record) = staged.get(&callee_index) else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                let Some(callee_contract) = staged_generic_contract!(
                                    &methods[callee_index],
                                    callee_record,
                                    &method_headers[callee_index],
                                    &callee_input.attributes
                                ) else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                callee_contract
                            } else if invoke.name.starts_with(b"<") {
                                continue;
                            } else {
                                if input_by_index.contains_key(&callee_index) {
                                    reject_generic_call_component!();
                                    break;
                                }
                                let published_record = &methods[callee_index];
                                if !signature_disposition(dispositions, published_record)
                                    .is_projected()
                                    || published_record.declaration.is_none()
                                {
                                    continue;
                                }
                                let Some(callee_contract) =
                                    published_generic_contract!(callee_index)
                                else {
                                    reject_generic_call_component!();
                                    break;
                                };
                                callee_contract
                            };
                        let Some(proof) = prove_generic_call_site_from_ast(
                            invoke,
                            &caller_contract,
                            &callee_contract,
                            caller_ast,
                            &method_headers[*index],
                            caller_init_record,
                            field_uses,
                            &body_scan.body_values,
                            class_internal,
                            class_superclass,
                            class_scope,
                            class_parameters,
                            physical_fields,
                            invokes,
                            &nested_call_sources,
                            budget,
                        )?
                        else {
                            reject_generic_call_component!();
                            break;
                        };
                        final_presentation_removals.extend(proof.presentation_removals);
                        let mut return_source_matches = false;
                        if proof.direct_return
                            && let Some(body) = record.same_class_generic_body_proof.as_ref()
                        {
                            budget.charge(
                                CountedBudgetDimension::AnalysisSteps,
                                u64::try_from(body.return_sources.len()).unwrap_or(u64::MAX),
                            )?;
                            for source in &body.return_sources {
                                budget.poll()?;
                                if matches!(source,
                                    SameClassGenericBodyReturnSource::Call { bci, .. }
                                        if *bci == invoke.bci)
                                {
                                    return_source_matches = true;
                                    break;
                                }
                            }
                        }
                        if proof.direct_return && !return_source_matches {
                            reject_generic_call_component!();
                            break;
                        }
                        if let Some(result_type) = proof.result_type {
                            nested_call_sources.push(SameClassGenericArgumentSource {
                                caller: caller_contract.method.clone(),
                                origin: SameClassGenericArgumentOrigin::NestedCall {
                                    bci: invoke.bci,
                                    opcode: invoke.opcode,
                                    owner: invoke.owner.clone(),
                                    name: invoke.name.clone(),
                                    descriptor: invoke.descriptor.clone(),
                                },
                                source_type: result_type,
                                caller_method_parameters: caller_contract.method_parameters.clone(),
                            });
                        }
                    }
                    if !group_closed
                        || staged_call_casts.get(index) != Some(&final_casts)
                        || staged_presentation_removals.get(index)
                            != Some(&final_presentation_removals)
                    {
                        reject_generic_call_component!();
                        break;
                    }
                }
            }
            if group_closed {
                for invoke in invokes {
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if invoke.owner.as_slice() != class_internal {
                        continue;
                    }
                    let mut callee_index = None;
                    for index in &component.members {
                        budget.poll()?;
                        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                        if method_headers[*index].name.raw().0 == invoke.name
                            && method_headers[*index].descriptor.raw().0 == invoke.descriptor
                        {
                            callee_index = Some(*index);
                            break;
                        }
                    }
                    let Some(callee_index) = callee_index else {
                        continue;
                    };
                    let Some(caller_index) = index_for_method(&invoke.physical_caller) else {
                        reject_generic_call_component!();
                        break;
                    };
                    let (Some(callee_input), Some(callee_record)) =
                        (input_by_index.get(&callee_index), staged.get(&callee_index))
                    else {
                        reject_generic_call_component!();
                        break;
                    };
                    let Some(callee_contract) = staged_generic_contract!(
                        &methods[callee_index],
                        callee_record,
                        &method_headers[callee_index],
                        &callee_input.attributes
                    ) else {
                        reject_generic_call_component!();
                        break;
                    };
                    budget.poll()?;
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if component.members.binary_search(&caller_index).is_err() {
                        let expected_caller = &methods[caller_index].item.identity;
                        let mut caller_ast = None;
                        for (method, ast, _, _) in method_asts {
                            budget.poll()?;
                            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                            if method == expected_caller {
                                caller_ast = Some(ast);
                                break;
                            }
                        }
                        let mut caller_scan = None;
                        for scan in member_use_scans {
                            budget.poll()?;
                            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                            if scan.member.as_ref() == Some(expected_caller) {
                                caller_scan = Some(scan);
                                break;
                            }
                        }
                        let (Some(caller_ast), Some(caller_scan)) = (caller_ast, caller_scan)
                        else {
                            reject_generic_call_component!();
                            break;
                        };
                        let incoming_caller = RawIncomingCaller {
                            invoke,
                            caller: expected_caller,
                            caller_header: &method_headers[caller_index],
                            caller_ast,
                            body_values: &caller_scan.body_values,
                        };
                        let incoming_scope = RawIncomingScope {
                            invokes,
                            method_headers,
                            class_internal,
                        };
                        let incoming_proved = if callee_contract.result.is_none() {
                            prove_raw_same_class_void_incoming(
                                incoming_caller,
                                incoming_scope,
                                &callee_contract,
                                &mut inventory_fault,
                                budget,
                            )?
                        } else {
                            prove_raw_same_class_direct_return_incoming(
                                incoming_caller,
                                incoming_scope,
                                RawDirectReturnContext {
                                    callee: &callee_contract,
                                    callee_record: &methods[callee_index],
                                    callee_candidate: generic_returns.of(
                                        &methods[callee_index].item.identity,
                                        methods[callee_index].item.index,
                                    ),
                                    callee_attributes: &callee_input.attributes,
                                    caller_record: &methods[caller_index],
                                    dispositions,
                                    class_superclass,
                                    class_scope,
                                    bytes,
                                    pool,
                                    caller_init_record: generic_call_method_init_record(
                                        &methods[caller_index],
                                    ),
                                },
                                &mut inventory_fault,
                                budget,
                            )?
                        };
                        if !incoming_proved {
                            reject_generic_call_component!();
                            break;
                        }
                        continue;
                    }
                    let (Some(caller_input), Some(caller_record)) =
                        (input_by_index.get(&caller_index), staged.get(&caller_index))
                    else {
                        reject_generic_call_component!();
                        break;
                    };
                    if staged_generic_contract!(
                        &methods[caller_index],
                        caller_record,
                        &method_headers[caller_index],
                        &caller_input.attributes
                    )
                    .is_none()
                        || staged_generic_contract!(
                            &methods[callee_index],
                            callee_record,
                            &method_headers[callee_index],
                            &callee_input.attributes
                        )
                        .is_none()
                    {
                        reject_generic_call_component!();
                        break;
                    }
                }
            }
            if group_closed {
                let changed = staged
                    .iter()
                    .filter(|(index, state)| {
                        let method = &methods[**index];
                        method.declaration != state.declaration
                            || method.text != state.text
                            || method.markers != state.markers
                            || signature_disposition(dispositions, method)
                                != state.generic_signature
                            || body_proofs.of(&method.item.identity, method.item.index)
                                != state.same_class_generic_body_proof.as_ref()
                    })
                    .map(|(index, _)| *index)
                    .collect::<Vec<_>>();
                if !changed.is_empty() {
                    let mut edits = Vec::new();
                    let mut sites = Vec::new();
                    let mut preserved = Vec::new();
                    let mut preserved_keys = HashSet::new();
                    for invoke in invokes {
                        if invoke.owner.as_slice() != class_internal {
                            continue;
                        }
                        let arity = descriptor_arity(&invoke.descriptor);
                        let answers_component = component.members.iter().any(|index| {
                            let header = &method_headers[*index];
                            header.name.raw().0 == invoke.name
                                && descriptor_arity(&header.descriptor.raw().0) == arity
                        });
                        if !answers_component {
                            continue;
                        }
                        let caller_index = index_for_method(&invoke.physical_caller);
                        let rewritten = caller_index.is_some_and(|caller| {
                            changed.contains(&caller)
                                && staged
                                    .get(&caller)
                                    .is_some_and(|state| methods[caller].text != state.text)
                        });
                        sites.push(UseSite::MethodPoint {
                            caller: invoke.physical_caller.clone(),
                            bci: invoke.bci,
                            disposition: if rewritten {
                                UseDisposition::Rewritten
                            } else {
                                UseDisposition::VerifiedUnchanged
                            },
                        });
                        if let Some(caller) = caller_index
                            && !rewritten
                            && !committer
                                .plan()
                                .method_body_written(&invoke.physical_caller)
                        {
                            let slot = Slot::MethodBody {
                                id: invoke.physical_caller.clone(),
                                index: methods[caller].item.index,
                            };
                            if preserved_keys.insert(slot.key()) {
                                preserved.push(Dependency::SourceSpellingPreserved(slot));
                            }
                        }
                    }
                    for index in &component.members {
                        let header = &method_headers[*index];
                        let arity = descriptor_arity(&header.descriptor.raw().0);
                        for (sibling, sibling_header) in method_headers.iter().enumerate() {
                            budget.poll()?;
                            if sibling == *index
                                || sibling_header.name.raw().0 != header.name.raw().0
                                || descriptor_arity(&sibling_header.descriptor.raw().0) != arity
                                || component.members.binary_search(&sibling).is_ok()
                            {
                                continue;
                            }
                            let identity = &methods[sibling].item.identity;
                            if !committer.plan().method_declaration_written(identity) {
                                let slot = Slot::MethodDeclaration {
                                    id: identity.clone(),
                                    index: methods[sibling].item.index,
                                };
                                if preserved_keys.insert(slot.key()) {
                                    preserved.push(Dependency::SourceSpellingPreserved(slot));
                                }
                            }
                        }
                    }
                    for index in &changed {
                        let method = &methods[*index];
                        let state = &staged[index];
                        let mut origins = vec![method_signature_origin(&method.item.identity)];
                        for site in &sites {
                            if let UseSite::MethodPoint { caller, bci, .. } = site
                                && caller == &method.item.identity
                            {
                                origins.push(method_bci_origin(caller, *bci));
                            }
                        }
                        let declaration_changed = method.declaration != state.declaration
                            || signature_disposition(dispositions, method)
                                != state.generic_signature;
                        if declaration_changed {
                            edits.push(Edit::Write {
                                slot: Slot::MethodDeclaration {
                                    id: method.item.identity.clone(),
                                    index: method.item.index,
                                },
                                payload: (),
                                compose: None,
                                origins: origins.clone(),
                            });
                        }
                        let body_changed = staged_call_casts
                            .get(index)
                            .is_some_and(|casts| !casts.is_empty())
                            || staged_presentation_removals
                                .get(index)
                                .is_some_and(|removals| !removals.is_empty());
                        if body_changed {
                            edits.push(Edit::Write {
                                slot: Slot::MethodBody {
                                    id: method.item.identity.clone(),
                                    index: method.item.index,
                                },
                                payload: (),
                                compose: None,
                                origins,
                            });
                        }
                    }
                    let primary_index = changed[0];
                    let primary_method = &methods[primary_index];
                    let candidate = CandidatePlan {
                        channel: ProjectionKind::GenericCallComponent,
                        primary: Declaration::Method {
                            id: primary_method.item.identity.clone(),
                            index: primary_method.item.index,
                        },
                        uses: RelatedUses::Closed {
                            scope: UseScope::CurrentClass(definition.clone()),
                            sites,
                        },
                        effects: Vec::new(),
                        dependencies: preserved,
                        edits,
                        placement: Placement::MemberSlots,
                        require_closed_uses: true,
                    };
                    if !committer.commit(definition, candidate) {
                        group_closed = false;
                    }
                }
            }
            if group_closed {
                for (index, state) in staged {
                    methods[index].commit_generic_call_projection_state(
                        state,
                        body_proofs,
                        dispositions,
                    );
                }
                committed_members.extend(component.members.iter().copied());
            } else {
                budget.poll()?;
                budget.charge(
                    CountedBudgetDimension::AnalysisSteps,
                    u64::try_from(component.members.len()).unwrap_or(u64::MAX),
                )?;
                let mut rollback_records = Vec::with_capacity(component.members.len());
                for index in component.members {
                    if let Some(input) = input_by_index.get(&index) {
                        if matches!(methods[index].outcome, ClassSourceOutcome::NoBody)
                            && methods[index].no_body_kind == Some(NoBodyKind::Abstract)
                            && signature_disposition(dispositions, &methods[index]).is_projected()
                            && methods[index].declaration.is_some()
                        {
                            continue;
                        }
                        if signature_disposition(dispositions, &methods[index]).is_refused() {
                            committed_members.insert(index);
                            continue;
                        }
                        let Some(mut rollback) = input
                            .projection_state
                            .as_ref()
                            .map(|state| state.clone_raw_for_stage(budget))
                            .transpose()?
                        else {
                            continue;
                        };
                        rollback.refuse_generic(
                            &methods[index],
                            "same-class generic call dependency did not close over every incoming use",
                            budget,
                        )?;
                        rollback_records.push((index, rollback));
                    }
                }
                for (index, rollback) in rollback_records {
                    methods[index].install_generic_call_projection_state(rollback, dispositions);
                    committed_members.insert(index);
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = transaction_result {
        for index in &transaction_members {
            if committed_members.contains(index) {
                continue;
            }
            if matches!(methods[*index].outcome, ClassSourceOutcome::NoBody)
                && methods[*index].no_body_kind == Some(NoBodyKind::Abstract)
                && signature_disposition(dispositions, &methods[*index]).is_projected()
                && methods[*index].declaration.is_some()
            {
                continue;
            }
            if signature_disposition(dispositions, &methods[*index]).is_refused() {
                continue;
            }
            if let Some(input) = input_by_index.get_mut(index)
                && let Some(state) = input.projection_state.take()
            {
                methods[*index].install_generic_call_projection_state(state, dispositions);
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class_unit::channels::generic_decl::declared_bodies::attach_same_class_field_receivers;
    use crate::report::{
        ClassSourceCandidates, ClassSourceFieldReceiverSite, ClassSourceFieldReceiverSource,
        ClassSourceFieldWriteAccessor,
    };
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, SnapshotId,
    };

    #[test]
    fn descriptor_arity_counts_reference_primitive_and_array_parameters() {
        assert_eq!(descriptor_arity(b"()V"), Some(0));
        assert_eq!(descriptor_arity(b"(I[Ljava/lang/String;J)Z"), Some(3));
        assert_eq!(descriptor_arity(b"not-a-descriptor"), None);
    }

    #[test]
    fn attach_field_receivers_binds_unique_putfield_and_clears_accessor_setters() {
        let mut budget = Budget::new(Limits {
            analysis_steps: 10_000,
            ir_items: 10_000,
            elapsed_millis: 10_000,
            ..Limits::default()
        });
        let owner_def = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId("generic-decl-test".to_owned()),
            },
            variant: jarde_reader::model::PhysicalVariant::Base,
            class_bytes: ClassBytesId {
                digest: Digest("00".repeat(32)),
                length: 1,
            },
        };
        let direct_writer = PhysicalMethodId {
            owner: owner_def.clone(),
            name: JvmBytes(b"set".to_vec()),
            descriptor: JvmBytes(b"(Ljava/lang/Object;)V".to_vec()),
        };
        let setter_accessor = PhysicalMethodId {
            owner: owner_def,
            name: JvmBytes(b"access$002".to_vec()),
            descriptor: JvmBytes(b"(LOwner;Ljava/lang/Object;)Ljava/lang/Object;".to_vec()),
        };
        let candidates = ClassSourceCandidates {
            field_receivers: Some(vec![
                ClassSourceFieldReceiverSite {
                    method: direct_writer.clone(),
                    bci: 2,
                    owner: b"Owner".to_vec(),
                    name: b"value".to_vec(),
                    descriptor: b"Ljava/lang/Object;".to_vec(),
                    source: ClassSourceFieldReceiverSource::This,
                },
                ClassSourceFieldReceiverSite {
                    method: setter_accessor.clone(),
                    bci: 2,
                    owner: b"Owner".to_vec(),
                    name: b"value".to_vec(),
                    descriptor: b"Ljava/lang/Object;".to_vec(),
                    source: ClassSourceFieldReceiverSource::Parameter { slot: 0 },
                },
            ]),
            field_write_accessors: Some(vec![ClassSourceFieldWriteAccessor {
                callee: setter_accessor.clone(),
                owner: b"Owner".to_vec(),
                name: b"value".to_vec(),
                descriptor: b"Ljava/lang/Object;".to_vec(),
            }]),
            ..ClassSourceCandidates::default()
        };
        let mut uses = vec![
            SameClassFieldUse {
                caller: "set".to_owned(),
                physical_method: direct_writer,
                bci: 2,
                opcode: 0xb5,
                owner: b"Owner".to_vec(),
                name: b"value".to_vec(),
                descriptor: b"Ljava/lang/Object;".to_vec(),
                read_expressible: None,
                write_source: None,
                receiver_source: None,
                source_complete: true,
            },
            SameClassFieldUse {
                caller: "access$002".to_owned(),
                physical_method: setter_accessor,
                bci: 2,
                opcode: 0xb5,
                owner: b"Owner".to_vec(),
                name: b"value".to_vec(),
                descriptor: b"Ljava/lang/Object;".to_vec(),
                read_expressible: None,
                write_source: None,
                receiver_source: None,
                source_complete: true,
            },
        ];
        attach_same_class_field_receivers(&candidates, &mut uses, &mut budget).unwrap();
        assert_eq!(
            uses[0].receiver_source,
            Some(crate::class_unit::source_model::SameClassFieldReceiverSource::This)
        );
        assert_eq!(uses[1].receiver_source, None);
    }
}
