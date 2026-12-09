//! Member-inner target resolution, static member target proofs, and nested-record nest closure.

use std::collections::BTreeSet;

use jarde_jvm::method_ir::MethodIr;
use jarde_reader::budget::{Budget, BudgetDimension, CountedBudgetDimension};
use jarde_reader::classfile::{
    ClassMemberFacts, CpEntryKind, class_constant_pool, cp_class_name, cp_entry,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId, TerminationReason,
};

use crate::artifact::ArtifactDependency;
use crate::class_unit::channels::nested_family::{
    FamilyRootCandidate, MemberInnerTarget, NestedFamilyQueryPort, child_relation_agrees,
    enclosing_relation_agrees, note_recovery_dependency, outer_relation_agrees, prove_target,
    recovery_facts,
};
use crate::class_unit::channels::record_unit::{ProvedRecord, RecordNesting};
use crate::class_unit::ends_the_request;
use crate::class_unit::model::ClassSourceAssemblyContext;
use crate::class_unit::source_model::read_class_source_assembly_context;
use crate::pass::SourceTarget;
use crate::report::{
    ClassSourceOptions, MemberInnerTargetInput, RecoveryRequest, StaticMemberTargetInput,
    recover_for_class_source,
};
use crate::source_proof::{
    member_inner_source_type_path, source_type_path_segment, static_member_constructor_header,
    static_member_constructor_recovery_is_supported, static_member_constructor_shape_is_supported,
    static_member_root_source_name, static_member_target_child_is_supported,
    static_member_target_root_is_supported,
};

/// Opaque class-level static-member target proof carried from root preparation into member-family
/// preparation and projection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StaticMemberTarget(pub(crate) StaticMemberTargetInput);

impl StaticMemberTarget {
    pub(crate) fn inner(&self) -> &StaticMemberTargetInput {
        &self.0
    }
}

/// Attach an already-proved class-level [`StaticMemberTarget`] to a method [`RecoveryRequest`].
pub fn attach_static_member_target<'a>(
    request: RecoveryRequest<'a>,
    target: &'a StaticMemberTarget,
) -> RecoveryRequest<'a> {
    request.with_static_member_target(&target.0)
}

/// Verify depth-1 bidirectional `InnerClasses` + `NestHost`/`NestMembers` closure (JVMS §4.7.28/29
/// & §5.4.4) between an enclosing `class`/`interface` root and a proved static nested `record`.
pub fn nested_record_nest_closure_agrees(
    root_name: &[u8],
    root_nesting: &ClassSourceAssemblyContext,
    candidate: &FamilyRootCandidate,
    child_nesting: &ClassSourceAssemblyContext,
    proved: &ProvedRecord,
) -> bool {
    let RecordNesting::StaticMember {
        outer_class,
        simple_name,
        nest_host,
        member_access_flags,
    } = &proved.nesting
    else {
        return false;
    };
    fn package(name: &[u8]) -> &[u8] {
        name.iter()
            .rposition(|&byte| byte == b'/')
            .map_or(&[][..], |pos| &name[..pos])
    }
    root_nesting.nest_host.is_none()
        && root_nesting.nest_members.as_ref().is_some_and(|members| {
            members
                .iter()
                .any(|member| member.0 == candidate.child_name)
        })
        && child_nesting
            .nest_host
            .as_ref()
            .is_some_and(|host| host.0 == root_name)
        && child_nesting.nest_members.is_none()
        && package(root_name) == package(&candidate.child_name)
        && outer_class.0 == root_name
        && nest_host.0 == root_name
        && simple_name == &candidate.simple_name
        && *member_access_flags == candidate.access_flags
}

/// Scan a method's bytecode for `$`-named allocated constructor targets eligible for member-inner
/// target proof.
pub fn class_source_member_inner_candidates(
    ir: &MethodIr,
    budget: &mut Budget,
) -> Result<Vec<(JvmBytes, JvmBytes)>> {
    let Some(code) = ir.code() else {
        return Ok(Vec::new());
    };
    let pool = ir.constant_pool();
    let mut allocated = BTreeSet::new();
    for instruction in &code.instructions {
        budget.poll()?;
        if instruction.opcode == 0xbb
            && let Some(index) = instruction.constant_pool_index
            && let Ok(name) = cp_class_name(pool, index)
        {
            allocated.insert(name.0);
        }
    }
    let mut candidates = BTreeSet::new();
    for instruction in &code.instructions {
        budget.poll()?;
        if instruction.opcode != 0xb7 {
            continue;
        }
        let Some(index) = instruction.constant_pool_index else {
            continue;
        };
        let Ok(entry) = cp_entry(pool, index) else {
            continue;
        };
        let CpEntryKind::MethodRef {
            owner,
            name,
            descriptor,
            ..
        } = &entry.kind
        else {
            continue;
        };
        if name.0 != b"<init>" || !allocated.contains(&owner.0) || !owner.0.contains(&b'$') {
            continue;
        }
        candidates.insert((owner.0.clone(), descriptor.0.clone()));
    }
    Ok(candidates
        .into_iter()
        .map(|(owner, descriptor)| (JvmBytes(owner), JvmBytes(descriptor)))
        .collect())
}

/// A caller row, when present for the exact target, must agree with the selected target's proof.
/// Absence is not a contradiction: Java verification does not require the caller to duplicate the
/// member declaration's InnerClasses attribute.
pub fn caller_member_relation_agrees(
    ir: &MethodIr,
    caller: &ClassSourceAssemblyContext,
    proof: &MemberInnerTarget,
    budget: &mut Budget,
) -> Result<bool> {
    let pool = ir.constant_pool();
    let mut match_entry = None;
    for entry in &caller.inner_classes {
        budget.poll()?;
        if !cp_class_name(pool, entry.class_index).is_ok_and(|name| name == proof.owner) {
            continue;
        }
        if match_entry.replace(entry).is_some() {
            return Ok(false);
        }
    }
    let Some(entry) = match_entry else {
        return Ok(true);
    };
    if entry.outer_class_index == 0 || entry.access_flags & (0x0001 | 0x0008) != 0x0001 {
        return Ok(false);
    }
    Ok(
        cp_class_name(pool, entry.outer_class_index).is_ok_and(|outer| outer == proof.outer)
            && entry
                .inner_name
                .as_ref()
                .is_some_and(|name| name == &JvmBytes::from_unicode(&proof.simple_name)),
    )
}

/// Convert a request-ending member-inner target resolution execution report into the corresponding
/// reader stop error.
pub fn member_inner_resolution_stop(
    execution: &ExecutionReport,
    budget: &mut Budget,
) -> Result<()> {
    match execution {
        ExecutionReport::Cancelled { .. } => Err(Error::Cancelled {
            reason: "member constructor target resolution was cancelled".to_owned(),
        }),
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded { dimension },
            ..
        }
        | ExecutionReport::Failed {
            reason: TerminationReason::BudgetExceeded { dimension },
            ..
        } => {
            if let Ok(counted) = CountedBudgetDimension::try_from(*dimension)
                && let Err(error) = budget.charge(counted, 1)
            {
                return Err(error);
            }
            use BudgetDimension as D;
            let limits = budget.limits();
            let usage = budget.usage();
            let (limit, consumed) = match dimension {
                D::InputBytes => (limits.input_bytes, usage.input_bytes),
                D::ArchiveEntries => (limits.archive_entries, usage.archive_entries),
                D::EntryBytes => (limits.entry_bytes, usage.entry_bytes),
                D::ReadBytes => (limits.read_bytes, usage.read_bytes),
                D::ClassBytes => (limits.class_bytes, usage.class_bytes),
                D::AttributeBytes => (limits.attribute_bytes, usage.attribute_bytes),
                D::CodeBytes => (limits.code_bytes, usage.code_bytes),
                D::ResultItems => (limits.result_items, usage.result_items),
                D::OutputBytes => (limits.output_bytes, usage.output_bytes),
                D::ClassHeaders => (limits.class_headers, usage.class_headers),
                D::MethodBodies => (limits.method_bodies, usage.method_bodies),
                D::IrItems => (limits.ir_items, usage.ir_items),
                D::IrEdges => (limits.ir_edges, usage.ir_edges),
                D::AnalysisSteps => (limits.analysis_steps, usage.analysis_steps),
                D::NormalizationClones => (limits.normalization_clones, usage.normalization_clones),
                D::NestedDepth => (limits.nested_depth, usage.nested_depth),
                D::DependencyDepth => (limits.dependency_depth, usage.dependency_depth),
                D::ElapsedMillis => (limits.elapsed_millis, usage.elapsed_millis),
            };
            Err(Error::BudgetExceeded {
                dimension: *dimension,
                limit,
                consumed,
                requested: 1,
            })
        }
        _ => Ok(()),
    }
}

/// Resolve and prove every member-inner constructor target allocated by `ir`, recording all
/// selected dependency inputs in `dependencies`.
pub fn read_class_source_member_inner_targets<P: NestedFamilyQueryPort>(
    port: &mut P,
    enclosing: &PhysicalMethodId,
    ir: &MethodIr,
    caller: &ClassSourceAssemblyContext,
    dependencies: &mut Vec<ArtifactDependency>,
    budget: &mut Budget,
) -> Result<Vec<MemberInnerTargetInput>> {
    let mut targets = Vec::new();
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    for (owner, descriptor) in class_source_member_inner_candidates(ir, budget)? {
        let resolved = port.resolve_dependency_binding(
            Some(enclosing),
            &owner.0,
            &mut execution,
            dependencies,
            budget,
        )?;
        member_inner_resolution_stop(&execution, budget)?;
        let Some((definition, read)) = resolved else {
            continue;
        };
        let Some(proof) = prove_target(
            port.read_bytes(&read),
            port.read_facts(&read),
            &owner,
            &descriptor,
            budget,
        )?
        else {
            continue;
        };
        if !caller_member_relation_agrees(ir, caller, &proof, budget)? {
            continue;
        }
        // A generic enclosing declaration brings type variables into the member's source scope
        // even when this target declares no Signature of its own. This first slice does not project
        // that scope, so confirm the selected outer definition before handing the target fact over.
        let outer_read = port.resolve_dependency_binding(
            Some(enclosing),
            &proof.outer.0,
            &mut execution,
            dependencies,
            budget,
        )?;
        member_inner_resolution_stop(&execution, budget)?;
        let Some((outer_definition, outer_read)) = outer_read else {
            continue;
        };
        let Some(generic_outer) = outer_relation_agrees(
            port.read_bytes(&outer_read),
            port.read_facts(&outer_read),
            &proof,
            budget,
        )?
        else {
            continue;
        };
        let enclosing_read = port.resolve_dependency_binding(
            Some(enclosing),
            &generic_outer.enclosing.0,
            &mut execution,
            dependencies,
            budget,
        )?;
        member_inner_resolution_stop(&execution, budget)?;
        let Some((enclosing_definition, enclosing_read)) = enclosing_read else {
            continue;
        };
        if !enclosing_relation_agrees(
            port.read_bytes(&enclosing_read),
            port.read_facts(&enclosing_read),
            &generic_outer,
            budget,
        )? {
            continue;
        }
        let Some(source_type_path) = member_inner_source_type_path(
            &definition,
            &proof,
            &outer_definition,
            &generic_outer,
            &enclosing_definition,
            port.read_facts(&enclosing_read),
        ) else {
            continue;
        };
        targets.push(MemberInnerTargetInput {
            definition,
            owner: proof.owner,
            outer: proof.outer,
            simple_name: proof.simple_name,
            constructor_descriptor: proof.constructor_descriptor,
            capture_field: proof.capture_field,
            generic_diamond: proof.generic_diamond,
            source_type_path,
        });
    }
    Ok(targets)
}

/// Borrowed inputs for proving one class-level static member target before member recovery.
pub struct StaticFamilyTargetInput<'a> {
    pub source_target: SourceTarget,
    pub root_definition: &'a PhysicalDefinitionId,
    pub root_name: &'a [u8],
    pub root: &'a ClassMemberFacts,
    pub candidate: &'a FamilyRootCandidate,
}

/// Prove one class-level static member target from `root` and `candidate` before member recovery.
pub fn prove_static_family_target<P: NestedFamilyQueryPort>(
    port: &mut P,
    input: StaticFamilyTargetInput<'_>,
    budget: &mut Budget,
    dependencies: &mut Vec<ArtifactDependency>,
) -> Result<Option<StaticMemberTarget>> {
    let StaticFamilyTargetInput {
        source_target,
        root_definition,
        root_name,
        root,
        candidate,
    } = input;
    if !static_member_target_root_is_supported(candidate.access_flags, &root.attributes) {
        return Ok(None);
    }
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let Some((definition, read)) = port.resolve_dependency_binding(
        None,
        &candidate.child_name,
        &mut execution,
        dependencies,
        budget,
    )?
    else {
        return Ok(None);
    };
    let read_bytes = port.read_bytes(&read);
    let read_facts = port.read_facts(&read);
    let pool = class_constant_pool(read_bytes, budget)?;
    let shells: Vec<_> = read_facts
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
    let nesting = read_class_source_assembly_context(read_bytes, &shells, &pool, budget)?;
    if !child_relation_agrees(root_name, candidate, read_facts, &nesting, &pool, budget)?
        || read_facts
            .attributes
            .iter()
            .any(|attribute| attribute.name.raw().0 == b"Record")
        || !static_member_target_child_is_supported(&read_facts.fields, &read_facts.attributes)
        || read_facts.methods.len() as u64 != read_facts.method_count
    {
        return Ok(None);
    }
    let Some(constructor) = static_member_constructor_header(&read_facts.methods) else {
        return Ok(None);
    };
    let method = PhysicalMethodId {
        owner: definition.clone(),
        name: constructor.name.raw().clone(),
        descriptor: constructor.descriptor.raw().clone(),
    };
    let analyzed = port.analyze_method_ir(&method, budget)?;
    if !ends_the_request(&analyzed.report().execution) {
        for dependency in &analyzed.report().reads {
            note_recovery_dependency(
                dependencies,
                &dependency.loader,
                &dependency.definition,
                budget,
            )?;
        }
    }
    let Some(code) = analyzed.ir().code() else {
        return Ok(None);
    };
    if analyzed.report().method != method
        || !matches!(
            analyzed.report().execution,
            ExecutionReport::Complete { .. }
        )
        || !static_member_constructor_shape_is_supported(analyzed.ir())
    {
        return Ok(None);
    }
    let facts = recovery_facts(analyzed.ir().declaration(), Some(code), &method);
    let request = RecoveryRequest::new(
        analyzed.ir(),
        &facts,
        source_target,
        port.environment().runtime.profile.clone(),
    );
    let constructor_recovery = recover_for_class_source(
        &request,
        budget,
        ClassSourceOptions {
            prove_generic_return: true,
            ..Default::default()
        },
        None,
    );
    if !static_member_constructor_recovery_is_supported(&constructor_recovery) {
        return Ok(None);
    }
    let Some(root_source) = static_member_root_source_name(root_name, &candidate.child_name) else {
        return Ok(None);
    };
    Ok(Some(StaticMemberTarget(StaticMemberTargetInput {
        definition: definition.clone(),
        constructor: method,
        owner: JvmBytes(candidate.child_name.clone()),
        outer: JvmBytes(root_name.to_vec()),
        simple_name: candidate.simple_name.clone(),
        constructor_descriptor: JvmBytes(b"()V".to_vec()),
        source_type_path: vec![
            source_type_path_segment(
                root_definition,
                &JvmBytes(root_name.to_vec()),
                root_source.clone(),
                0,
                None,
                true,
            ),
            source_type_path_segment(
                &definition,
                &JvmBytes(candidate.child_name.clone()),
                format!("{root_source}.{}", candidate.simple_name),
                0,
                Some(JvmBytes(root_name.to_vec())),
                true,
            ),
        ],
    })))
}
