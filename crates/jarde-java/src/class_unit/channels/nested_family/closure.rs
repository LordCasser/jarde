//! Scope-wide external-use closure, owner reference census, and fold access-bridge proofs.

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::resolver::ResolvedMemberRef;
use jarde_reader::budget::{Budget, BudgetDimension, CountedBudgetDimension};
use jarde_reader::classfile::{CpEntryKind, DescriptorKind, cp_entry, descriptor_facts};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ArchiveNameBytes, ContainerId, ContainerOrigin, ExecutionReport, JvmBytes, Location,
    MemberBodyEvidence, MemberKey, OriginMember, PhysicalDefinitionId, PhysicalMethodId, SymbolRef,
    TerminationReason,
};
use jarde_reader::view::{LoadRoot, MultiReleasePolicy};

use crate::class_unit::channels::generic_decl::MemberUseScan;
use crate::class_unit::channels::nested_family::{MemberFoldPlan, NestedFamilyQueryPort};
use crate::class_unit::channels::synthetic_hide::{
    access_bridge_may_hide, environment_is_closed_jar,
};
use crate::class_unit::source_model::{
    ClassSourceMethod, ClassSourceReport, MemberCallProof, MemberCaptureProof,
};
use crate::class_unit::{ends_the_request, merge_execution};
use crate::names::written_name;
use crate::port::{
    CensusConsumer, CensusOperation, CensusOwnerTarget, ClassScopeCensusPort, OwnerCensusOutcome,
};

const ROOT_CONTAINER: &str = "root";

/// Extra census edge carried when closing a two-level nested anonymous class whose inner child
/// captures its immediate anonymous parent.
pub struct AnonymousDescendantCaptureXrefs<'a> {
    pub definition: &'a PhysicalDefinitionId,
    pub parent_name: &'a [u8],
    pub parent_method: &'a PhysicalMethodId,
    pub field_descriptor: &'a [u8],
    pub constructor_descriptor: &'a [u8],
}

/// Which anonymous projection path and site shape owns an owner census, as the ring 2
/// containment discriminant (the `AnonymousSiteShape` pattern): a child-body self-invocation —
/// a method symbol owned by the anonymous child itself, from inside the child's own body — is
/// admitted only for [`AnonymousOwnerCensusPath::DirectSuperclassDirectReturn`] and
/// [`AnonymousOwnerCensusPath::DirectSuperclassDoubleBrace`]. Every other path keeps the census's
/// exact acceptance set so a widening on one slice can never open another slice's acceptance set
/// as a side effect.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AnonymousOwnerCensusPath {
    DirectSuperclassDirectReturn,
    /// The direct-superclass path at the **double-brace allocation point** (change
    /// `recover-double-brace-allocation-site`).
    DirectSuperclassDoubleBrace,
    Unwidened,
}

/// One proved javac access bridge a member fold hides: a synthetic static root method whose
/// body is exactly one instance-field read of its own class, with every physical invocation
/// censused to a family method the fold's own text re-spells.
#[derive(Clone)]
pub struct AccessBridgeProof {
    pub method: PhysicalMethodId,
    pub source_field_name: String,
    pub field_index: u64,
    pub read_bci: u32,
    pub call_sites: Vec<(PhysicalMethodId, u32)>,
}

/// Outcome of scanning every `Code`-bearing family method for access-bridge use closure.
pub enum AccessBridgeUseScans {
    Ready(Vec<MemberUseScan>),
    Incomplete,
}

/// Whether a class-source method record declares a physical `Code` attribute.
pub fn method_declares_code(method: &ClassSourceMethod) -> bool {
    matches!(method.item.body, MemberBodyEvidence::CodeAttribute { .. })
}

/// Map a request-ending access-bridge member-use scan execution report back to a reader error.
pub fn access_bridge_scan_stop(execution: &ExecutionReport, budget: &Budget) -> Error {
    match execution {
        ExecutionReport::Cancelled { .. } => Error::Cancelled {
            reason: "access bridge member-use scan was cancelled".to_owned(),
        },
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded { dimension },
            ..
        }
        | ExecutionReport::Failed {
            reason: TerminationReason::BudgetExceeded { dimension },
            ..
        } => {
            let (limit, consumed) =
                if let Ok(counted) = CountedBudgetDimension::try_from(*dimension) {
                    (
                        budget.limits().counted_limit(counted),
                        budget.usage().counted_usage(counted),
                    )
                } else {
                    match dimension {
                        BudgetDimension::NestedDepth => {
                            (budget.limits().nested_depth, budget.usage().nested_depth)
                        }
                        BudgetDimension::DependencyDepth => (
                            budget.limits().dependency_depth,
                            budget.usage().dependency_depth,
                        ),
                        BudgetDimension::ElapsedMillis => (
                            budget.limits().elapsed_millis,
                            budget.usage().elapsed_millis,
                        ),
                        _ => (0, 0),
                    }
                };
            Error::BudgetExceeded {
                dimension: *dimension,
                limit,
                consumed,
                requested: limit.saturating_sub(consumed).saturating_add(1),
            }
        }
        ExecutionReport::Complete { .. }
        | ExecutionReport::Partial { .. }
        | ExecutionReport::Failed { .. } => Error::Cancelled {
            reason: "access bridge member-use scan stopped the request".to_owned(),
        },
    }
}

/// Prove that the whole selected input closes over `child_name` with only the single construction,
/// typed nesting rows, proved capture accesses, and permitted self-invocations.
#[allow(clippy::too_many_arguments)]
pub fn prove_anonymous_owner_xrefs<P: NestedFamilyQueryPort>(
    port: &mut P,
    root: &PhysicalDefinitionId,
    child: &PhysicalDefinitionId,
    caller: &PhysicalMethodId,
    allocation_bci: u32,
    constructor_bci: u32,
    child_name: &[u8],
    capture_descriptor: &[u8],
    constructor_descriptor: &[u8],
    capture: Option<&MemberCaptureProof>,
    descendant_capture: Option<&AnonymousDescendantCaptureXrefs<'_>>,
    census_path: AnonymousOwnerCensusPath,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> std::result::Result<(), P::Failure> {
    let mut stopped = None;
    let result = prove_anonymous_owner_xrefs_with_stop(
        port,
        root,
        child,
        caller,
        allocation_bci,
        constructor_bci,
        child_name,
        capture_descriptor,
        constructor_descriptor,
        capture,
        descendant_capture,
        census_path,
        execution,
        budget,
        Some(&mut stopped),
    );
    match stopped {
        Some(stop) => Err(stop),
        None => result.map_err(P::Failure::from),
    }
}

/// Implementation of [`prove_anonymous_owner_xrefs`] retaining any request-ending stop report
/// separately in `stopped`.
#[allow(clippy::too_many_arguments)]
pub fn prove_anonymous_owner_xrefs_with_stop<P: NestedFamilyQueryPort>(
    port: &mut P,
    root: &PhysicalDefinitionId,
    child: &PhysicalDefinitionId,
    caller: &PhysicalMethodId,
    allocation_bci: u32,
    constructor_bci: u32,
    child_name: &[u8],
    capture_descriptor: &[u8],
    constructor_descriptor: &[u8],
    capture: Option<&MemberCaptureProof>,
    descendant_capture: Option<&AnonymousDescendantCaptureXrefs<'_>>,
    mut census_path: AnonymousOwnerCensusPath,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
    mut stopped: Option<&mut Option<P::Failure>>,
) -> Result<()> {
    let scans = match port.census_owner_references(child, child_name, &mut census_path, budget)? {
        OwnerCensusOutcome::ScopeUnscannable => {
            return Err(Error::unsupported(
                "anonymous_interface_xref_scope_incomplete",
                "the selected input contains an owner range the XRef scanner cannot close",
            ));
        }
        OwnerCensusOutcome::SnapshotMissing { scans } => {
            for scan in scans {
                merge_execution(execution, scan.execution);
            }
            return Err(Error::unsupported(
                "anonymous_interface_xref_snapshot_missing",
                "a selected input snapshot was not provided to the owner scan",
            ));
        }
        OwnerCensusOutcome::Scanned { scans } => scans,
    };
    let mut allocation_uses = 0;
    let mut constructor_uses = 0;
    let mut nesting_uses = 0;
    let mut descendant_field_descriptors = 0;
    let mut descendant_constructor_descriptors = 0;
    let mut descendant_enclosing_classes = 0;
    let mut descendant_enclosing_methods = 0;
    for scan in &scans {
        merge_execution(execution, scan.execution.clone());
        if let Some(stopped) = stopped.as_deref_mut()
            && ends_the_request(&scan.execution)
        {
            *stopped =
                Some(port.failure_from_report(scan.execution.clone(), scan.diagnostics.clone()));
        }
        if !scan.is_complete() {
            return Err(Error::unsupported(
                "anonymous_interface_xref_incomplete",
                "the selected input owner scan is incomplete or contains unknown candidates",
            ));
        }
        for item in &scan.hits {
            let allowed_code = match (&item.location, &item.target) {
                (
                    Location::Code { method, bci },
                    CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                ) if method == caller
                    && *bci == allocation_bci
                    && owner.0 == child_name
                    && item.operation == CensusOperation::New
                    && item.consumer == Some(CensusConsumer::Type)
                    && item.evidence_bci == Some(*bci)
                    && item.evidence_opcode == Some(0xbb) =>
                {
                    allocation_uses += 1;
                    true
                }
                (
                    Location::Code { method, bci },
                    CensusOwnerTarget::Symbol(SymbolRef::Method {
                        owner,
                        name,
                        descriptor,
                    }),
                ) if method == caller
                    && *bci == constructor_bci
                    && owner.0 == child_name
                    && name.0 == b"<init>"
                    && descriptor.0 == constructor_descriptor
                    && item.operation == CensusOperation::InvokeSpecial
                    && item.consumer == Some(CensusConsumer::Invocation)
                    && item.evidence_bci == Some(*bci)
                    && item.evidence_opcode == Some(0xb7) =>
                {
                    constructor_uses += 1;
                    true
                }
                (
                    Location::Code { method, bci },
                    CensusOwnerTarget::Symbol(SymbolRef::Field {
                        owner,
                        name,
                        descriptor,
                    }),
                ) if capture.is_some_and(|proof| {
                    owner.0 == child_name
                        && name.0 == proof.field_name.0.as_slice()
                        && descriptor.0 == capture_descriptor
                        && ((method == &proof.constructor
                            && *bci == proof.write_bci
                            && item.operation == CensusOperation::PutField
                            && item.evidence_opcode == Some(0xb5))
                            || proof.reads.iter().any(|read| {
                                read.method == *method
                                    && read.bci == *bci
                                    && item.operation == CensusOperation::GetField
                                    && item.evidence_opcode == Some(0xb4)
                            }))
                }) =>
                {
                    true
                }
                _ => false,
            };
            let allowed_descendant_capture =
                match (&item.location, &item.target, item.operation, item.consumer) {
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                        CensusOperation::FieldDescriptor,
                        Some(CensusConsumer::Type),
                    ) if descendant_capture.is_some_and(|edge| {
                        definition == edge.definition
                            && owner.0 == edge.parent_name
                            && edge.field_descriptor
                                == [b"L".as_slice(), edge.parent_name, b";"].concat()
                    }) =>
                    {
                        descendant_field_descriptors += 1;
                        true
                    }
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                        CensusOperation::MethodDescriptor,
                        Some(CensusConsumer::Type),
                    ) if descendant_capture.is_some_and(|edge| {
                        definition == edge.definition
                            && owner.0 == edge.parent_name
                            && descriptor_facts(edge.constructor_descriptor, DescriptorKind::Method)
                                .is_ok_and(|facts| {
                                    facts.parameters().iter().any(|part| {
                                        part.bytes(edge.constructor_descriptor)
                                            == Some(edge.field_descriptor)
                                    })
                                })
                    }) =>
                    {
                        descendant_constructor_descriptors += 1;
                        true
                    }
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                        CensusOperation::EnclosingMethod,
                        Some(CensusConsumer::InnerNest),
                    ) if descendant_capture.is_some_and(|edge| {
                        definition == edge.definition && owner.0 == edge.parent_name
                    }) =>
                    {
                        descendant_enclosing_classes += 1;
                        true
                    }
                    (
                        Location::ClassOffset { definition, .. },
                        CensusOwnerTarget::Symbol(SymbolRef::Method {
                            owner,
                            name,
                            descriptor,
                        }),
                        CensusOperation::EnclosingMethod,
                        Some(CensusConsumer::InnerNest),
                    ) if descendant_capture.is_some_and(|edge| {
                        definition == edge.definition
                            && owner.0 == edge.parent_name
                            && name.0 == edge.parent_method.name.0
                            && descriptor.0 == edge.parent_method.descriptor.0
                    }) =>
                    {
                        descendant_enclosing_methods += 1;
                        true
                    }
                    _ => false,
                };
            let allowed_nesting = matches!(
                (&item.location, &item.target),
                (
                    Location::ClassOffset { definition, .. },
                    CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                ) if (definition == root || definition == child)
                    && owner.0 == child_name
                    && item.operation == CensusOperation::InnerClass
                    && item.consumer == Some(CensusConsumer::InnerNest)
            ) || matches!(
                (&item.location, &item.target),
                (
                    Location::ClassOffset { definition, .. },
                    CensusOwnerTarget::Symbol(SymbolRef::Class { owner }),
                ) if descendant_capture.is_some_and(|edge| {
                    definition == edge.definition && owner.0 == edge.parent_name
                }) && item.operation == CensusOperation::InnerClass
                    && item.consumer == Some(CensusConsumer::InnerNest)
            );
            let allowed_child_self_invocation = matches!(
                census_path,
                AnonymousOwnerCensusPath::DirectSuperclassDirectReturn
                    | AnonymousOwnerCensusPath::DirectSuperclassDoubleBrace
            ) && matches!(
                (&item.location, &item.target, item.operation),
                (
                    Location::Code { method, .. },
                    CensusOwnerTarget::Symbol(SymbolRef::Method { owner, .. }),
                    CensusOperation::InvokeVirtual,
                ) if method.owner == *child && owner.0 == child_name
            );
            if allowed_nesting {
                nesting_uses += 1;
            }
            if !item.exact
                || !(allowed_code
                    || allowed_nesting
                    || allowed_descendant_capture
                    || allowed_child_self_invocation)
            {
                let location = match &item.location {
                    Location::Code { method, bci } => {
                        format!(
                            "{}{}@{bci}",
                            String::from_utf8_lossy(&method.name.0),
                            String::from_utf8_lossy(&method.descriptor.0)
                        )
                    }
                    other => format!("{other:?}"),
                };
                return Err(Error::unsupported(
                    "anonymous_interface_child_additional_use",
                    format!(
                        "the anonymous class has an unapproved selected-input owner use at {location}: {:?} {:?}",
                        item.operation, item.target
                    ),
                ));
            }
        }
    }
    let expected_nesting_uses = if descendant_capture.is_some() { 3 } else { 2 };
    if allocation_uses != 1
        || constructor_uses != 1
        || nesting_uses != expected_nesting_uses
        || (descendant_capture.is_some()
            && (descendant_field_descriptors != 1
                || descendant_constructor_descriptors != 1
                || descendant_enclosing_classes != 1
                || descendant_enclosing_methods != 1))
    {
        return Err(Error::unsupported(
            "anonymous_interface_xref_not_unique",
            "the selected input does not contain exactly one construction and two typed self rows",
        ));
    }
    port.on_owner_census_accepted(child);
    Ok(())
}

/// Prove the javac access bridges of one root a member fold may hide: synthetic static
/// `access$NNN` methods whose bodies are exactly one instance-field read of the root's own
/// class.
pub fn prove_fold_access_bridges<P: NestedFamilyQueryPort>(
    port: &mut P,
    root: &ClassSourceReport,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<Vec<AccessBridgeProof>, String>> {
    let Some(declaration) = root.declaration.as_ref() else {
        return Ok(Err("access bridge proof has no root declaration".to_owned()));
    };
    let root_binary = declaration.item.declaration.this_class.raw().0.clone();
    let mut bridges = Vec::new();
    for method in &root.methods {
        budget.poll()?;
        if method.item.access_flags & (0x1000 | 0x0008) != 0x1008 {
            continue;
        }
        let Ok(name) = std::str::from_utf8(&method.item.identity.name.0) else {
            continue;
        };
        let Some(number) = name.strip_prefix("access$") else {
            continue;
        };
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let descriptor = &method.item.identity.descriptor.0;
        let Ok(parsed) = descriptor_facts(descriptor, DescriptorKind::Method) else {
            continue;
        };
        let parameters = parsed.parameters();
        let outer_descriptor = [b"L".as_slice(), &root_binary, b";"].concat();
        if parameters.len() != 1
            || parameters[0].bytes(descriptor) != Some(outer_descriptor.as_slice())
        {
            continue;
        }
        let Some(result) = parsed.result() else {
            continue;
        };
        let Some(result_type) = result.bytes(descriptor) else {
            continue;
        };
        let analyzed = port.analyze_method_ir(&method.item.identity, budget)?;
        merge_execution(execution, analyzed.report().execution.clone());
        if analyzed.report().method != method.item.identity
            || !matches!(
                analyzed.report().execution,
                ExecutionReport::Complete { .. }
            )
        {
            return Ok(Err(format!(
                "access bridge {name} did not complete its method analysis"
            )));
        }
        let Some(code) = analyzed.ir().code() else {
            // A bridge without bytecode declares nothing this fold can hide.
            continue;
        };
        let instructions = &code.instructions;
        if code.stopped_at.is_some()
            || !code.exception_handlers.is_empty()
            || instructions.len() != 3
            || instructions[0].opcode != 0x2a
            || instructions[1].opcode != 0xb4
        {
            continue;
        }
        let expected_return = match result_type.first() {
            Some(b'I') => Some(0xac),
            Some(b'J') => Some(0xad),
            Some(b'F') => Some(0xae),
            Some(b'D') => Some(0xaf),
            Some(b'L') | Some(b'[') => Some(0xb0),
            _ => None,
        };
        if instructions[2].opcode != expected_return.unwrap_or(0x00) {
            continue;
        }
        let pool = analyzed.ir().constant_pool();
        let Some(field_index) = instructions[1].constant_pool_index else {
            continue;
        };
        let Ok(entry) = cp_entry(pool, field_index) else {
            continue;
        };
        let CpEntryKind::FieldRef {
            owner,
            name: field_name,
            descriptor: field_descriptor,
            ..
        } = &entry.kind
        else {
            continue;
        };
        if owner.0 != root_binary || field_descriptor.0 != result_type {
            continue;
        }
        let Some(field) = root.fields.iter().find(|field| {
            matches!(&field.item.identity.member,
                MemberKey::Field { name, descriptor }
                    if name.0 == field_name.0 && descriptor.0 == field_descriptor.0)
        }) else {
            continue;
        };
        if field.item.access_flags & 0x0008 != 0 {
            continue;
        }
        let Some(read_bci) = instructions.get(1).map(|instruction| instruction.bci) else {
            continue;
        };
        bridges.push(AccessBridgeProof {
            method: method.item.identity.clone(),
            source_field_name: written_name(&field_name.0).0,
            field_index: field.item.index,
            read_bci,
            call_sites: Vec::new(),
        });
    }
    Ok(Ok(bridges))
}

/// Close the whole fold family over the selected physical scope: every construction of an
/// instance child, every capture-field access and every hidden-bridge invocation must sit in a
/// family method this fold's own text presents.
pub fn prove_fold_external_use_census<P: NestedFamilyQueryPort, C: ClassScopeCensusPort>(
    port: &mut P,
    census_port: &mut C,
    root: &ClassSourceReport,
    plan: &mut MemberFoldPlan,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<(), String>> {
    // The same selected-scope closure the narrow member family requires: an explicit classpath
    // or extra snapshot can hide a consumer this scan never sees.
    if !environment_is_closed_jar(port.snapshot_count(), port.environment()) {
        return Ok(Err(
            "fold external-use census cannot prove the whole selected scope".to_owned(),
        ));
    }
    let Some(root_declaration) = root.declaration.as_ref() else {
        return Ok(Err("fold census has no root declaration".to_owned()));
    };
    let root_binary = &root_declaration.item.declaration.this_class.raw().0;
    let outer_descriptor = [b"L".as_slice(), root_binary, b";"].concat();
    let family_method = |method: &PhysicalMethodId| {
        method.owner == root.class
            || plan
                .members
                .iter()
                .any(|member| member.relation.child == method.owner)
    };
    let mut constructor_sites = Vec::new();
    let mut bridge_sites: Vec<Vec<(PhysicalMethodId, u32)>> = vec![Vec::new(); plan.bridges.len()];
    let mut external_bridges: Vec<usize> = Vec::new();
    // One query per censused member identity: the capture field of every instance child, its
    // constructor, and every bridge the fold hides.
    let mut queries: Vec<(String, SymbolRef, PhysicalDefinitionId, Option<usize>)> = Vec::new();
    for instance in &plan.instances {
        let Some(child_binary) = plan
            .members
            .iter()
            .find(|member| member.relation.child == instance.relation.child)
            .and_then(|member| member.child.declaration.as_ref())
            .map(|declaration| declaration.item.declaration.this_class.raw().0.clone())
        else {
            return Ok(Err(
                "fold census has no physical child declaration".to_owned()
            ));
        };
        queries.push((
            "capture field".to_owned(),
            SymbolRef::Field {
                owner: JvmBytes(child_binary.clone()),
                name: instance.capture.field_name.clone(),
                descriptor: JvmBytes(outer_descriptor.clone()),
            },
            instance.relation.child.clone(),
            None,
        ));
        queries.push((
            "member constructor".to_owned(),
            SymbolRef::Method {
                owner: JvmBytes(child_binary),
                name: JvmBytes(b"<init>".to_vec()),
                descriptor: JvmBytes(instance.capture.constructor.descriptor.0.clone()),
            },
            instance.relation.child.clone(),
            None,
        ));
    }
    for (index, bridge) in plan.bridges.iter().enumerate() {
        queries.push((
            "access bridge".to_owned(),
            SymbolRef::Method {
                owner: JvmBytes(root_binary.clone()),
                name: JvmBytes(bridge.method.name.0.clone()),
                descriptor: JvmBytes(bridge.method.descriptor.0.clone()),
            },
            root.class.clone(),
            Some(index),
        ));
    }
    const FOLD_CONSUMERS: [CensusConsumer; 4] = [
        CensusConsumer::Field,
        CensusConsumer::Invocation,
        CensusConsumer::Constant,
        CensusConsumer::Bootstrap,
    ];
    let loader = port.environment().runtime.load_domain.loader.clone();
    for (kind, member, definition, bridge_index) in queries {
        budget.poll()?;
        let declaration = ResolvedMemberRef {
            loader: loader.clone(),
            definition,
            member,
        };
        let scanned =
            census_port.census_declaration_references(&declaration, &FOLD_CONSUMERS, budget)?;
        merge_execution(execution, scanned.execution);
        if !scanned.complete {
            return Ok(Err(format!(
                "{kind} external-use census is incomplete in the selected scope"
            )));
        }
        for item in &scanned.hits {
            let allowed = match (&kind[..], item.consumer, item.operation) {
                ("capture field", CensusConsumer::Field, CensusOperation::PutField) => {
                    plan.instances.iter().any(|instance| {
                        item.origin.members.as_slice()
                            == [OriginMember::MethodPoint {
                                method: instance.capture.constructor.clone(),
                                bci: instance.capture.write_bci,
                            }]
                    })
                }
                ("capture field", CensusConsumer::Field, CensusOperation::GetField) => {
                    plan.instances.iter().any(|instance| {
                        instance.capture.reads.iter().any(|read| {
                            item.origin.members.as_slice()
                                == [OriginMember::MethodPoint {
                                    method: read.method.clone(),
                                    bci: read.bci,
                                }]
                        })
                    })
                }
                (
                    "member constructor",
                    CensusConsumer::Invocation,
                    CensusOperation::InvokeSpecial,
                ) => item
                    .origin
                    .members
                    .first()
                    .is_some_and(|member| match member {
                        OriginMember::MethodPoint { method, .. } => family_method(method),
                        _ => false,
                    }),
                ("access bridge", CensusConsumer::Invocation, CensusOperation::InvokeStatic) => {
                    // An out-of-family bridge caller only costs the bridge its hiding: the
                    // declaration stays, and every call site keeps the call it had.
                    let inside = item
                        .origin
                        .members
                        .first()
                        .is_some_and(|member| match member {
                            OriginMember::MethodPoint { method, .. } => family_method(method),
                            _ => false,
                        });
                    if !inside {
                        external_bridges.extend(bridge_index);
                    }
                    if let [OriginMember::MethodPoint { method, bci }] =
                        item.origin.members.as_slice()
                        && inside
                        && let Some(index) = bridge_index
                    {
                        bridge_sites[index].push((method.clone(), *bci));
                    }
                    true
                }
                ("access bridge", CensusConsumer::Constant | CensusConsumer::Bootstrap, _) => {
                    // A method-handle or constant consumer references the bridge as data: the
                    // declaration stays for it exactly as an out-of-family caller's would.
                    external_bridges.extend(bridge_index);
                    true
                }
                _ => false,
            };
            if !allowed {
                return Ok(Err(format!(
                    "{kind} has a physical consumer outside the folded family"
                )));
            }
            if let [OriginMember::MethodPoint { method, bci }] = item.origin.members.as_slice()
                && kind == "member constructor"
            {
                constructor_sites.push((method.clone(), *bci));
            }
        }
    }
    plan.constructor_sites = constructor_sites;
    external_bridges.sort_unstable();
    external_bridges.dedup();
    for (bridge, sites) in plan.bridges.iter_mut().zip(bridge_sites) {
        bridge.call_sites = sites;
    }
    // The bridges whose consumers all closed inside the family (and the uncalled ones nothing
    // references) are the hidden set; the rest keep their declarations.
    let mut bridges = std::mem::take(&mut plan.bridges);
    plan.bridges = bridges
        .drain(..)
        .enumerate()
        .filter(|(index, _)| !external_bridges.contains(index))
        .map(|(_, bridge)| bridge)
        .collect();
    // A census that saw no external reference is not a member-use scan. Hide a remaining bridge
    // only when every Code method was scanned and no call of that bridge sits outside its sites.
    if !plan.bridges.is_empty() {
        let mut identities = Vec::new();
        identities.extend(
            root.methods
                .iter()
                .filter(|method| method_declares_code(method))
                .map(|method| method.item.identity.clone()),
        );
        for member in &plan.members {
            identities.extend(
                member
                    .child
                    .methods
                    .iter()
                    .filter(|method| method_declares_code(method))
                    .map(|method| method.item.identity.clone()),
            );
        }
        match port.collect_access_bridge_use_scans(&identities, budget)? {
            AccessBridgeUseScans::Incomplete => plan.bridges.clear(),
            AccessBridgeUseScans::Ready(scans) => {
                plan.bridges.retain(|bridge| {
                    access_bridge_may_hide(&scans, root_binary, &bridge.method, &bridge.call_sites)
                });
            }
        }
    }
    Ok(Ok(()))
}

/// Hiding a capture field and constructor argument changes the source unit's public surface.
/// Only the exact bytecode points already certified by the capture and call proofs may consume
/// those declarations.
#[allow(clippy::too_many_arguments)]
pub fn prove_member_family_external_use_closure<C: ClassScopeCensusPort>(
    snapshot_count: usize,
    environment: &ResolutionEnvironment,
    root: &ClassSourceReport,
    child: &ClassSourceReport,
    capture: &MemberCaptureProof,
    calls: &[MemberCallProof],
    census_port: &mut C,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<(), String>> {
    // A declaration scan covers one selected scope. An explicit classpath or additional
    // snapshot can make another physical consumer visible without being in that scan.
    if snapshot_count != 1
        || environment.domains.len() != 1
        || !environment.providers.is_empty()
        || environment.runtime.load_domain.roots.len() != 1
        || environment.runtime.load_domain.roots[0]
            != (LoadRoot::Container {
                origin: ContainerOrigin {
                    snapshot: environment.runtime.physical.snapshot.clone(),
                    root_container: ContainerId(ROOT_CONTAINER.to_owned()),
                    steps: Vec::new(),
                },
                prefix: ArchiveNameBytes(Vec::new()),
            })
        || !matches!(
            environment.runtime.profile.multi_release,
            MultiReleasePolicy::Disabled
        )
        || root.class.snapshot() != &environment.runtime.physical.snapshot
        || child.class.snapshot() != &environment.runtime.physical.snapshot
    {
        return Ok(Err(
            "external-use closure cannot prove every visible classpath, snapshot or multi-release scope"
                .to_owned(),
        ));
    }
    let Some(field) = child
        .fields
        .iter()
        .find(|field| field.item.index == capture.field_index)
    else {
        return Ok(Err("capture field has no physical declaration".to_owned()));
    };
    let Some(root_binary) = root
        .declaration
        .as_ref()
        .map(|declaration| &declaration.item.declaration.this_class.raw().0)
    else {
        return Ok(Err("root has no physical declaration".to_owned()));
    };
    let Some(child_binary) = child
        .declaration
        .as_ref()
        .map(|declaration| &declaration.item.declaration.this_class.raw().0)
    else {
        return Ok(Err("member has no physical declaration".to_owned()));
    };
    let MemberKey::Field { name, descriptor } = &field.item.identity.member else {
        return Ok(Err(
            "capture field has no physical field identity".to_owned()
        ));
    };
    if name.0 != capture.field_name.0.as_slice()
        || descriptor.0 != [b"L".as_slice(), root_binary, b";"].concat()
        || field.item.identity.owner != child.class
    {
        return Ok(Err(
            "capture field identity does not match the proved family".to_owned(),
        ));
    }
    const FIELD_CONSUMERS: [CensusConsumer; 3] = [
        CensusConsumer::Field,
        CensusConsumer::Constant,
        CensusConsumer::Bootstrap,
    ];
    const CTOR_CONSUMERS: [CensusConsumer; 3] = [
        CensusConsumer::Invocation,
        CensusConsumer::Constant,
        CensusConsumer::Bootstrap,
    ];
    let field_decl = ResolvedMemberRef {
        loader: environment.runtime.load_domain.loader.clone(),
        definition: child.class.clone(),
        member: SymbolRef::Field {
            owner: JvmBytes(child_binary.clone()),
            name: name.clone(),
            descriptor: descriptor.clone(),
        },
    };
    let constructor_decl = ResolvedMemberRef {
        loader: environment.runtime.load_domain.loader.clone(),
        definition: child.class.clone(),
        member: SymbolRef::Method {
            owner: JvmBytes(child_binary.clone()),
            name: JvmBytes(b"<init>".to_vec()),
            descriptor: capture.constructor.descriptor.clone(),
        },
    };
    for (kind, declaration, consumers) in [
        ("capture field", field_decl, FIELD_CONSUMERS.as_slice()),
        (
            "member constructor",
            constructor_decl,
            CTOR_CONSUMERS.as_slice(),
        ),
    ] {
        budget.poll()?;
        let scanned = census_port.census_declaration_references(&declaration, consumers, budget)?;
        merge_execution(execution, scanned.execution);
        if !scanned.complete {
            return Ok(Err(format!(
                "{kind} external-use closure is incomplete in selected physical scope"
            )));
        }
        for item in &scanned.hits {
            let allowed = match (
                kind,
                item.consumer,
                item.operation,
                item.origin.members.as_slice(),
            ) {
                (
                    "capture field",
                    CensusConsumer::Field,
                    CensusOperation::PutField,
                    [OriginMember::MethodPoint { method, bci }],
                ) => method == &capture.constructor && *bci == capture.write_bci,
                (
                    "capture field",
                    CensusConsumer::Field,
                    CensusOperation::GetField,
                    [OriginMember::MethodPoint { method, bci }],
                ) => capture
                    .reads
                    .iter()
                    .any(|read| &read.method == method && read.bci == *bci),
                (
                    "member constructor",
                    CensusConsumer::Invocation,
                    CensusOperation::InvokeSpecial,
                    [OriginMember::MethodPoint { method, bci }],
                ) => calls.iter().any(|call| {
                    &call.caller == method
                        && call.constructor_bci == *bci
                        && call.constructor == capture.constructor
                }),
                _ => false,
            };
            if !allowed {
                let origin = item.origin.members.first().map_or_else(
                    || "unknown physical origin".to_owned(),
                    |member| {
                        let definition = match member {
                            OriginMember::MethodPoint { method, .. } => &method.owner,
                            OriginMember::ClassRange { definition, .. }
                            | OriginMember::ClassFile { definition } => definition,
                        };
                        let entry = definition.entry().map_or_else(
                            || "standalone class".to_owned(),
                            |entry| String::from_utf8_lossy(&entry.raw_name.0).into_owned(),
                        );
                        format!("{entry} {member:?}")
                    },
                );
                return Ok(Err(format!(
                    "{kind} has an unproved physical consumer at {origin}"
                )));
            }
        }
    }
    Ok(Ok(()))
}
