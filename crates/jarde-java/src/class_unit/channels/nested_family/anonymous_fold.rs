//! Anonymous interface, nested anonymous interface, and direct-superclass folding channels.

use jarde_jvm::method_ir::{Definition, Slot as IrSlot};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    ClassMemberFacts, DescriptorKind, class_constant_pool, descriptor_facts,
};
use jarde_reader::error::Error;
use jarde_reader::model::{ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId};

use crate::ast::{ConstructorTarget, Type as JavaType};
use crate::class_unit::channels::nested_family::{
    AnonymousDescendantCaptureXrefs, AnonymousOwnerCensusPath, ClassUnitPreparationPort,
    NestedFamilyQueryPort, RetainedMethodAst, charge_item, derived_origin_seeds,
    projection_conflict_reason, prove_anonymous_owner_xrefs,
};
use crate::class_unit::merge_execution;
use crate::class_unit::model::ClassSourceAssemblyContext;
use crate::class_unit::plan::{
    ClassModificationPlan, Placement, ProjectionKind, record_post_commit_conflict,
};
use crate::class_unit::source_model::{
    ClassSourceAnonymousInterfaceProjection, ClassSourceMemberFamily, ClassSourceMethod,
    ClassSourceNestedAnnotationFamily, ClassSourceNestedEnumFamily, ClassSourceOutcome,
    ClassSourceReport, MemberCaptureProof, MemberFamilyPhysicalAnchor,
    read_class_source_assembly_context, replayed_method_declaration_range,
    source_range_for_method_projection,
};
use crate::facts::{ACC_ANNOTATION, ACC_INTERFACE};
use crate::member_capture::{
    AnonymousValConstructorPartition, CaptureReadReceiver, local_slot_single_write,
    partition_anonymous_val_constructor, prove_anonymous_capture,
};
use crate::names::source_class_name;
use crate::report::{
    AnonymousSiteShape, CapturedParameterReadInput, ClassSourceMethodAst,
    class_source_anonymous_argument_local, class_source_anonymous_child_name,
    class_source_anonymous_constructor_initializer_bci, class_source_anonymous_outer_argument_bci,
    class_source_anonymous_return_site, class_source_method_first_instruction_bci,
    class_source_single_parameter_name, emit_class_source_anonymous_constructor_initializer,
    emit_class_source_anonymous_return, emit_class_source_anonymous_return_at,
    emit_class_source_method_ast, project_class_source_captured_parameter_reads,
};
use crate::source_proof::{
    ProvedNestedAnonymousSite, anonymous_interface_capture_candidate,
    anonymous_interface_is_superclass,
    complete_anonymous_method as source_proof_complete_anonymous_method, emit_anonymous_interface,
    enum_projection_stop_error, internal_package, prepare_anonymous_interface_site,
    prove_anonymous_interface_contract, proved_nested_anonymous_site,
    qualify_anonymous_interface_child, qualify_anonymous_interface_constructor,
    qualify_anonymous_interface_methods, qualify_anonymous_interface_nesting,
    require_anonymous_interface_allocation_closed, require_anonymous_interface_direct_return,
    spellable_source_type,
};

/// The proved mixed-form facts one superclass projection carries beside its `MemberCaptureProof`:
/// the constructor's parameter-role partition and the captured field identity.
pub struct AnonymousSuperValCapture {
    pub proof: MemberCaptureProof,
    pub partition: AnonymousValConstructorPartition,
    pub field_name: JvmBytes,
    pub field_descriptor: Vec<u8>,
}

/// The allocation-site facts the mixed emission needs: which argument hides, and which root
/// local (assigned exactly once, effectively final) replaces every proved capture read.
pub struct AnonymousSuperCaptureSite {
    pub argument_bci: u32,
    pub slot: u16,
    pub local_name: String,
    pub presented: Option<JavaType>,
}

/// The single-field javac local-capture shape the superclass projection may keep beside real
/// constructor arguments: one synthetic final instance field with a `val$` name.
pub fn anonymous_val_capture_field(child: &ClassMemberFacts) -> Option<(Vec<u8>, Vec<u8>)> {
    if child.stopped_at.is_some()
        || child.fields.len() != 1
        || child.fields.len() as u64 != child.field_count
    {
        return None;
    }
    let field = &child.fields[0];
    if field.access_flags & (0x1000 | 0x0010 | 0x0008) != 0x1010
        || !field.name.raw().0.starts_with(b"val$")
    {
        return None;
    }
    Some((field.name.raw().0.clone(), field.descriptor.raw().0.clone()))
}

/// Whether one recovered method record satisfies the complete structured-body criterion for
/// anonymous-class folding.
pub fn complete_anonymous_method(method: &ClassSourceMethod) -> bool {
    source_proof_complete_anonymous_method(match &method.outcome {
        ClassSourceOutcome::Recovered { report, analysis } => {
            Some((report.as_ref(), &analysis.execution))
        }
        _ => None,
    })
}

/// Whether one allocation's class name is the pool form of an anonymous child of `root`: the
/// root's own name, `$`, and an anonymous ordinal.
pub fn anonymous_child_name(root: &[u8], child: &[u8]) -> bool {
    class_source_anonymous_child_name(root, child)
}

/// Prove the mixed-form capture: the `val$` proof closes the child's field identity, single
/// constructor write and every read, and the role partition splits the constructor's physical
/// parameters into superclass arguments and trailing capture stores.
#[allow(clippy::too_many_arguments)]
pub fn prove_anonymous_super_val_capture<P: NestedFamilyQueryPort>(
    port: &mut P,
    child_definition: &PhysicalDefinitionId,
    child_facts: &ClassMemberFacts,
    outer_name: &[u8],
    field_name: &[u8],
    field_descriptor: &[u8],
    constructor_descriptor: &[u8],
    receiver: CaptureReadReceiver,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> std::result::Result<AnonymousSuperValCapture, P::Failure> {
    let Some(proof) = prove_anonymous_capture(
        child_definition,
        outer_name,
        child_facts,
        receiver,
        budget,
        |id, budget| port.analyze_capture_method_ir(id, execution, budget),
    )?
    else {
        return Err(Error::unsupported(
            "anonymous_super_capture_unproved",
            "the child's synthetic capture does not close under the proved val shape",
        )
        .into());
    };
    if proof.constructor.descriptor.0 != constructor_descriptor
        || proof.field_name.0.as_slice() != field_name
    {
        return Err(Error::unsupported(
            "anonymous_super_capture_unproved",
            "the proved capture does not bind the selected field and constructor",
        )
        .into());
    }
    let constructor_id = PhysicalMethodId {
        owner: child_definition.clone(),
        name: JvmBytes(b"<init>".to_vec()),
        descriptor: JvmBytes(constructor_descriptor.to_vec()),
    };
    let analyzed = port.analyze_capture_method_ir(&constructor_id, execution, budget)?;
    if analyzed.report().method != constructor_id
        || !matches!(
            analyzed.report().execution,
            ExecutionReport::Complete { .. }
        )
    {
        return Err(Error::unsupported(
            "anonymous_super_capture_ir_incomplete",
            "the constructor SSA analysis did not complete",
        )
        .into());
    }
    let partition = match partition_anonymous_val_constructor(
        child_facts,
        field_name,
        field_descriptor,
        analyzed.ir(),
        constructor_descriptor,
        budget,
    )? {
        Ok(partition) => partition,
        Err(reason) => {
            return Err(
                Error::unsupported("anonymous_super_parameter_partition_unproved", reason).into(),
            );
        }
    };
    Ok(AnonymousSuperValCapture {
        proof,
        partition,
        field_name: JvmBytes(field_name.to_vec()),
        field_descriptor: field_descriptor.to_vec(),
    })
}

/// Project one anonymous interface (or delegate to nested anonymous interface / direct superclass)
/// allocation into `root` and commit through `port`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_class_source_anonymous_interface<P: ClassUnitPreparationPort>(
    port: &mut P,
    root: &mut ClassSourceReport,
    root_asts: &[RetainedMethodAst],
    sites: &[(
        PhysicalMethodId,
        u32,
        u32,
        JvmBytes,
        String,
        AnonymousSiteShape,
    )],
    root_nesting: &ClassSourceAssemblyContext,
    plan: &mut ClassModificationPlan,
    budget: &mut Budget,
) -> std::result::Result<(), P::Failure> {
    port.on_capture_stop_prefix("anonymous", root, None);
    port.on_owner_census_prefix("anonymous", root, None);
    port.on_anonymous_interface_start(root);
    let overridden_nesting = port.override_anonymous_root_nesting(root_nesting);
    let root_nesting = overridden_nesting.as_ref().unwrap_or(root_nesting);
    let (
        (root_method, root_bci, constructor_bci, allocation_class, allocation_type, site_shape),
        root_name,
        root_ast,
        root_row_flags,
    ) = prepare_anonymous_interface_site(
        sites,
        root.declaration
            .as_ref()
            .map(|d| &d.item.declaration.this_class),
        root_nesting.major_version,
        &root_nesting.resolved_inner_classes,
        root_asts,
    )?;
    let child_name = allocation_class.0.as_slice();
    let mut child_execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let Some((child_definition, child_read)) = port.resolve_dependency_read_raw(
        Some(root_method),
        child_name,
        &mut child_execution,
        budget,
    )?
    else {
        return Err(Error::unsupported(
            "anonymous_child_unresolved",
            "the selected interface allocation does not resolve to one child definition",
        )
        .into());
    };
    let child_facts = port.override_anonymous_child_facts(port.read_facts(&child_read).clone());
    if anonymous_interface_is_superclass(&child_facts) {
        return project_class_source_anonymous_super(
            port,
            root,
            root_method,
            *root_bci,
            *constructor_bci,
            allocation_class,
            allocation_type,
            *site_shape,
            root_ast,
            root_asts,
            root_nesting,
            child_definition,
            child_read,
            child_execution,
            plan,
            budget,
        );
    }
    require_anonymous_interface_direct_return(site_shape)?;
    let child_bytes = port.read_bytes(&child_read).to_vec();
    let pool = class_constant_pool(&child_bytes, budget)?;
    let child_shells: Vec<_> = child_facts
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
    let child_nesting = port.override_anonymous_child_nesting(read_class_source_assembly_context(
        &child_bytes,
        &child_shells,
        &pool,
        budget,
    )?);
    qualify_anonymous_interface_nesting(
        allocation_class.0.as_slice(),
        &root_name,
        root_method,
        root_row_flags,
        child_nesting.major_version,
        &child_nesting.resolved_inner_classes,
        child_nesting
            .resolved_enclosing_method
            .as_ref()
            .map(|e| (e.class.as_slice(), e.method.as_ref())),
    )?;
    let capture_proof = if anonymous_interface_capture_candidate(&child_facts) {
        prove_anonymous_capture(
            &child_definition,
            &root_name,
            &child_facts,
            CaptureReadReceiver::EntryThis,
            budget,
            |id, budget| port.analyze_capture_method_ir(id, &mut child_execution, budget),
        )?
    } else {
        None
    };
    let (capture_descriptor, interface_name, interface_source_name, captured_root_parameter) =
        qualify_anonymous_interface_child(
            &child_facts,
            &child_bytes,
            &root_name,
            root_method,
            root_bci,
            constructor_bci,
            allocation_class,
            root_ast,
            root_asts,
            capture_proof.as_ref(),
            || {
                root.methods
                    .iter()
                    .find(|m| m.item.identity == *root_method)
                    .map(|m| m.item.access_flags)
            },
        )?;
    prove_anonymous_interface_contract(
        &child_facts,
        &root_name,
        &interface_name,
        budget,
        |name, budget| {
            port.resolve_dependency_read_raw(Some(root_method), name, &mut child_execution, budget)
                .map(|value| {
                    value.map(|(_, read)| {
                        (
                            port.read_facts(&read).clone(),
                            port.read_bytes(&read).to_vec(),
                        )
                    })
                })
        },
        |(facts, _)| facts,
        |(_, bytes)| bytes,
    )?;
    qualify_anonymous_interface_constructor(&child_facts, capture_proof.as_ref())?;
    charge_item(budget)?;
    let prepared_child = port.prepare_child_class(
        &child_definition,
        child_read,
        super::ChildClassPreparationOptions {
            include_class_item: true,
            execution: child_execution,
            diagnostics: Vec::new(),
            retain_asts: true,
        },
        budget,
    )?;
    let (child, child_asts) =
        port.override_anonymous_prepared(prepared_child.report, prepared_child.method_asts);
    let mut child_execution = child.execution.clone();
    qualify_anonymous_interface_methods(
        &child.execution,
        child.methods.len(),
        &child_facts,
        &child_asts,
        child.methods.iter().map(|m| {
            (
                m.declaration.as_deref(),
                match &m.outcome {
                    ClassSourceOutcome::Recovered { report, analysis } => {
                        Some((report.as_ref(), &analysis.execution))
                    }
                    _ => None,
                },
            )
        }),
    )?;
    let nested_site = proved_nested_anonymous_site(
        child.methods.len(),
        &child_asts,
        &child_facts,
        &child_definition,
        budget,
    )?;
    if let Some(nested_site) = nested_site {
        return project_class_source_nested_anonymous_interface(
            port,
            root,
            root_method,
            *root_bci,
            *constructor_bci,
            allocation_type,
            root_ast,
            &root_name,
            child_name,
            &child_definition,
            &child_facts,
            &child_nesting,
            &child,
            &interface_name,
            nested_site,
            plan,
            budget,
        );
    }
    require_anonymous_interface_allocation_closed(&child_asts)?;
    prove_anonymous_owner_xrefs(
        port,
        &root.class,
        &child_definition,
        root_method,
        *root_bci,
        *constructor_bci,
        child_name,
        capture_descriptor.as_deref().unwrap_or_default(),
        capture_proof.as_ref().map_or(b"()V".as_slice(), |proof| {
            proof.constructor.descriptor.0.as_slice()
        }),
        capture_proof.as_ref(),
        None,
        AnonymousOwnerCensusPath::Unwidened,
        &mut child_execution,
        budget,
    )?;
    port.on_anonymous_interface_emit(budget);
    let body = emit_anonymous_interface(
        &child.methods,
        |m| &m.item.identity,
        |m, body| m.anonymous_projection_text(body),
        &child_asts,
        &child_facts,
        &child_definition,
        &root_name,
        root_ast,
        root_bci,
        allocation_type,
        &interface_source_name,
        capture_proof.as_ref(),
        capture_descriptor.as_deref(),
        captured_root_parameter.as_ref(),
        budget,
    )?;
    let Some(method_index) = root
        .methods
        .iter()
        .position(|method| method.item.identity == *root_method)
    else {
        return Err(Error::unsupported(
            "anonymous_root_method_missing",
            "the selected physical root method is absent from its class report",
        )
        .into());
    };
    let anchors = vec![
        MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: root.class.clone(),
        },
        MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: child_definition.clone(),
        },
        MemberFamilyPhysicalAnchor::MethodPoint {
            method: root_method.clone(),
            bci: *root_bci,
        },
    ];
    let Some(projected_method) =
        root.methods[method_index].anonymous_return_projection(&body, anchors)
    else {
        return Err(Error::unsupported(
            "anonymous_root_method_unspellable",
            "the root method declaration cannot wrap the emitted anonymous expression",
        )
        .into());
    };
    let Some(old) = source_range_for_method_projection(root, root.methods[method_index].item.index)
    else {
        return Err(Error::unsupported(
            "anonymous_root_writer_rejected",
            "the class-source writer cannot reproduce the root around this method projection",
        )
        .into());
    };
    let base = plan.ensure_text_bound(&root.text);
    if plan.text() != Some(root.text.as_str()) {
        root.usage = budget.usage();
        return Ok(());
    }
    let origins = derived_origin_seeds(&projected_method.derived);
    let placement = Placement::LocalReplacement {
        base,
        old,
        text: projected_method.text.clone(),
        derived: projected_method.derived,
    };
    if let Err(conflict) = port.commit_anonymous_projection(
        plan,
        ProjectionKind::AnonymousInterface,
        root,
        method_index,
        root_method,
        *root_bci,
        *constructor_bci,
        &[child_definition],
        projected_method.text,
        placement,
        origins,
        true,
    ) {
        record_post_commit_conflict(plan, root, &conflict, budget);
        root.anonymous_interface_projection = ClassSourceAnonymousInterfaceProjection::Refused {
            reason: projection_conflict_reason(&conflict),
        };
    }
    root.usage = budget.usage();
    Ok(())
}

/// Project a two-level nested anonymous interface allocation into `root` and commit through `port`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_class_source_nested_anonymous_interface<P: ClassUnitPreparationPort>(
    port: &mut P,
    root: &mut ClassSourceReport,
    root_method: &PhysicalMethodId,
    root_allocation_bci: u32,
    root_constructor_bci: u32,
    root_allocation_type: &str,
    root_ast: &ClassSourceMethodAst,
    root_name: &[u8],
    parent_name: &[u8],
    parent_definition: &PhysicalDefinitionId,
    parent_facts: &ClassMemberFacts,
    parent_nesting: &ClassSourceAssemblyContext,
    parent_report: &ClassSourceReport,
    parent_interface: &[u8],
    site: ProvedNestedAnonymousSite<'_>,
    plan: &mut ClassModificationPlan,
    budget: &mut Budget,
) -> std::result::Result<(), P::Failure> {
    if !matches!(root.member_family, ClassSourceMemberFamily::Absent)
        || !matches!(root.nested_enum_family, ClassSourceNestedEnumFamily::Absent)
        || !matches!(
            root.nested_annotation_family,
            ClassSourceNestedAnnotationFamily::Absent
        )
        || parent_facts.interfaces.len() != 1
        || parent_facts.interfaces[0].raw().0.as_slice() != parent_interface
        || parent_facts.field_count != 0
        || !parent_facts.fields.is_empty()
        || parent_facts.methods.len() != 2
        || !parent_report.fields.is_empty()
        || parent_report.methods.len() != parent_facts.methods.len()
        || !matches!(parent_report.execution, ExecutionReport::Complete { .. })
        || site.method.owner != *parent_definition
        || !root.methods.iter().any(|method| {
            method.item.identity == *root_method && method.item.access_flags & 0x0008 != 0
        })
    {
        return Err(Error::unsupported(
            "anonymous_nested_family_unproved",
            "the frozen two-level case requires an unprojected static root and a field-free complete parent",
        )
        .into());
    }
    let parent_name_bytes = parent_name;
    let grandchild_name = site.allocation_class.0.as_slice();
    let parent_rows: Vec<_> = parent_nesting
        .resolved_inner_classes
        .iter()
        .filter(|row| row.class == grandchild_name)
        .collect();
    if parent_rows.len() != 1
        || parent_rows[0].outer_class.is_some()
        || parent_rows[0].inner_name.is_some()
    {
        return Err(Error::unsupported(
            "anonymous_nested_typed_nesting_unproved",
            "the parent does not type a unique anonymous child row for the selected allocation",
        )
        .into());
    }
    let root_method_facts = root
        .methods
        .iter()
        .find(|method| method.item.identity == *root_method)
        .ok_or_else(|| {
            Error::unsupported("anonymous_root_method_missing", "the root method is absent")
        })?;
    if root_method_facts.item.access_flags & 0x0008 == 0
        || root_method_facts.item.descriptor.raw().0
            != [b"()L".as_slice(), parent_interface, b";"].concat()
        || parent_facts.this_class.raw().0.as_slice() != parent_name
    {
        return Err(Error::unsupported(
            "anonymous_nested_root_contract_unproved",
            "the selected root method is not the exact static, zero-argument Factory return",
        )
        .into());
    }
    let parent_method_record = parent_report
        .methods
        .iter()
        .find(|method| method.item.identity == *site.method)
        .ok_or_else(|| {
            Error::unsupported(
                "anonymous_nested_parent_method_missing",
                "the selected parent implementation is absent from its physical report",
            )
        })?;
    if parent_method_record.item.access_flags & 0x0001 == 0
        || parent_method_record.item.access_flags & (0x0008 | 0x0040 | 0x1000) != 0
        || parent_method_record.item.descriptor.raw().0.get(..3) != Some(b"()L".as_slice())
        || !parent_method_record.item.descriptor.raw().0.ends_with(b";")
    {
        return Err(Error::unsupported(
            "anonymous_nested_parent_method_contract_unproved",
            "the selected parent method is not one source implementation of the Factory contract",
        )
        .into());
    }
    let interface_method_count = parent_facts
        .methods
        .iter()
        .filter(|method| method.name.raw().0 != b"<init>")
        .count();
    if interface_method_count != 1 {
        return Err(Error::unsupported(
            "anonymous_nested_parent_method_ambiguous",
            "the parent class contains another method beside its sole interface implementation",
        )
        .into());
    }

    let mut nested_execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let Some((grandchild_definition, grandchild_read)) = port.resolve_dependency_read_raw(
        Some(site.method),
        grandchild_name,
        &mut nested_execution,
        budget,
    )?
    else {
        return Err(Error::unsupported(
            "anonymous_nested_child_unresolved",
            "the exact nested allocation does not resolve to one physical child definition",
        )
        .into());
    };
    let grandchild_facts = port.read_facts(&grandchild_read).clone();
    let grandchild_bytes = port.read_bytes(&grandchild_read).to_vec();
    let pool = class_constant_pool(&grandchild_bytes, budget)?;
    let shells: Vec<_> = grandchild_facts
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
    let grandchild_nesting =
        read_class_source_assembly_context(&grandchild_bytes, &shells, &pool, budget)?;
    let inner_rows: Vec<_> = grandchild_nesting
        .resolved_inner_classes
        .iter()
        .filter(|row| row.class == grandchild_name)
        .collect();
    if grandchild_facts.stopped_at.is_some()
        || grandchild_facts.fields.len() as u64 != grandchild_facts.field_count
        || grandchild_facts.methods.len() as u64 != grandchild_facts.method_count
        || grandchild_facts.methods.len() != 2
        || grandchild_facts.fields.len() != 1
        || grandchild_facts
            .super_class
            .as_ref()
            .map(|name| name.raw().0.as_slice())
            != Some(b"java/lang/Object")
        || grandchild_facts.interfaces.len() != 1
        || grandchild_facts.access_flags & ACC_INTERFACE != 0
        || inner_rows.len() != 1
        || inner_rows[0].outer_class.is_some()
        || inner_rows[0].inner_name.is_some()
        || grandchild_nesting
            .major_version
            .is_none_or(|version| version > 52)
        || grandchild_bytes
            .get(6..8)
            .is_none_or(|version| u16::from_be_bytes([version[0], version[1]]) > 52)
        || grandchild_nesting
            .resolved_enclosing_method
            .as_ref()
            .is_none_or(|enclosing| {
                enclosing.class != parent_name_bytes
                    || enclosing.method.as_ref()
                        != Some(&(site.method.name.clone(), site.method.descriptor.clone()))
            })
    {
        return Err(Error::unsupported(
            "anonymous_nested_child_shape_unproved",
            "the nested class lacks a complete Java 8 anonymous interface body and exact parent method",
        )
        .into());
    }
    let parent_row_flags = parent_rows[0].access_flags;
    if inner_rows[0].access_flags != parent_row_flags {
        return Err(Error::unsupported(
            "anonymous_nested_child_row_mismatch",
            "the parent and nested class do not agree on the typed anonymous child row",
        )
        .into());
    }
    let parent_self_rows: Vec<_> = parent_nesting
        .resolved_inner_classes
        .iter()
        .filter(|row| row.class == parent_name_bytes)
        .collect();
    if parent_self_rows.len() != 1
        || parent_self_rows[0].outer_class.is_some()
        || parent_self_rows[0].inner_name.is_some()
        || parent_nesting
            .resolved_enclosing_method
            .as_ref()
            .is_none_or(|enclosing| {
                enclosing.class != root_name
                    || enclosing.method.as_ref()
                        != Some(&(root_method.name.clone(), root_method.descriptor.clone()))
            })
    {
        return Err(Error::unsupported(
            "anonymous_nested_parent_enclosing_unproved",
            "the outer anonymous class does not have the exact root EnclosingMethod relation",
        )
        .into());
    }
    let capture_proof = prove_anonymous_capture(
        &grandchild_definition,
        parent_name_bytes,
        &grandchild_facts,
        CaptureReadReceiver::EntryThis,
        budget,
        |id, budget| port.analyze_capture_method_ir(id, &mut nested_execution, budget),
    )?
    .filter(|proof| proof.reads.is_empty())
    .ok_or_else(|| {
        Error::unsupported(
            "anonymous_nested_capture_unproved",
            "the nested class does not have one immediate-parent field written once and never read",
        )
    })?;
    if grandchild_facts.methods.iter().any(|method| {
        method.name.raw().0 == b"<clinit>"
            || (method.name.raw().0 != b"<init>"
                && (method.access_flags & 0x0001 == 0
                    || method.access_flags & (0x0008 | 0x0040 | 0x1000) != 0))
    }) || grandchild_facts
        .methods
        .iter()
        .filter(|method| method.name.raw().0 == b"<init>")
        .count()
        != 1
        || grandchild_facts
            .methods
            .iter()
            .filter(|method| method.name.raw().0 != b"<init>")
            .count()
            != 1
    {
        return Err(Error::unsupported(
            "anonymous_nested_methods_unproved",
            "the inner child must contain only one constructor and one source interface implementation",
        )
        .into());
    }
    let inner_interface = grandchild_facts.interfaces[0].raw().0.clone();
    let Some(action_source_name) = source_class_name(&JvmBytes(inner_interface.clone()))
        .filter(|_| !inner_interface.contains(&b'$'))
    else {
        return Err(Error::unsupported(
            "anonymous_nested_interface_source_type_unproved",
            "the inner interface has no safe Java 8 source name",
        )
        .into());
    };
    if site.method.descriptor.0 != [b"()L".as_slice(), inner_interface.as_slice(), b";"].concat() {
        return Err(Error::unsupported(
            "anonymous_nested_interface_descriptor_mismatch",
            "the parent implementation descriptor does not return the inner child interface",
        )
        .into());
    }
    let Some((_action_definition, action_read)) = port.resolve_dependency_read_raw(
        Some(site.method),
        &inner_interface,
        &mut nested_execution,
        budget,
    )?
    else {
        return Err(Error::unsupported(
            "anonymous_nested_interface_unresolved",
            "the exact inner interface declaration could not be selected",
        )
        .into());
    };
    let action_facts = port.read_facts(&action_read);
    let action_bytes = port.read_bytes(&action_read);
    let action_accessible = action_facts.access_flags & ACC_INTERFACE != 0
        && action_facts.access_flags & ACC_ANNOTATION == 0
        && action_facts.stopped_at.is_none()
        && action_bytes
            .get(6..8)
            .is_some_and(|version| u16::from_be_bytes([version[0], version[1]]) <= 52)
        && (action_facts.access_flags & 0x0001 != 0
            || internal_package(&inner_interface) == internal_package(root_name));
    let action_methods: Vec<_> = action_facts
        .methods
        .iter()
        .filter(|method| method.name.raw().0 != b"<init>" && method.name.raw().0 != b"<clinit>")
        .collect();
    let implementation_methods: Vec<_> = grandchild_facts
        .methods
        .iter()
        .filter(|method| method.name.raw().0 != b"<init>")
        .collect();
    let [action_method] = action_methods.as_slice() else {
        return Err(Error::unsupported(
            "anonymous_nested_interface_contract_unproved",
            "the inner interface must expose one physical abstract method",
        )
        .into());
    };
    let [implementation_method] = implementation_methods.as_slice() else {
        unreachable!("the inner method shape was checked above")
    };
    if !action_accessible
        || !action_facts.interfaces.is_empty()
        || action_facts.method_count != 1
        || action_method.access_flags != 0x0401
        || implementation_method.name.raw().0 != action_method.name.raw().0
        || implementation_method.descriptor.raw().0 != action_method.descriptor.raw().0
    {
        return Err(Error::unsupported(
            "anonymous_nested_interface_contract_unproved",
            "the inner physical method does not implement the one source-accessible Java 8 interface method",
        )
        .into());
    }
    drop(action_read);

    let constructor_descriptor = capture_proof.constructor.descriptor.0.clone();
    let field_descriptor = [b"L".as_slice(), parent_name_bytes, b";"].concat();
    let descendant_xrefs = AnonymousDescendantCaptureXrefs {
        definition: &grandchild_definition,
        parent_name: parent_name_bytes,
        parent_method: site.method,
        field_descriptor: &field_descriptor,
        constructor_descriptor: &constructor_descriptor,
    };
    prove_anonymous_owner_xrefs(
        port,
        &root.class,
        parent_definition,
        root_method,
        root_allocation_bci,
        root_constructor_bci,
        parent_name_bytes,
        b"",
        b"()V",
        None,
        Some(&descendant_xrefs),
        AnonymousOwnerCensusPath::Unwidened,
        &mut nested_execution,
        budget,
    )?;
    prove_anonymous_owner_xrefs(
        port,
        parent_definition,
        &grandchild_definition,
        site.method,
        site.allocation_bci,
        site.constructor_bci,
        grandchild_name,
        &field_descriptor,
        &capture_proof.constructor.descriptor.0,
        Some(&capture_proof),
        None,
        AnonymousOwnerCensusPath::Unwidened,
        &mut nested_execution,
        budget,
    )?;

    charge_item(budget)?;
    let prepared_grandchild = port.prepare_child_class(
        &grandchild_definition,
        grandchild_read,
        super::ChildClassPreparationOptions {
            include_class_item: true,
            execution: nested_execution,
            diagnostics: Vec::new(),
            retain_asts: true,
        },
        budget,
    )?;
    let grandchild = prepared_grandchild.report;
    let grandchild_asts = prepared_grandchild.method_asts;
    if !matches!(grandchild.execution, ExecutionReport::Complete { .. })
        || grandchild.fields.len() != 1
        || grandchild.methods.len() != grandchild_facts.methods.len()
        || grandchild_asts.len() != grandchild_facts.methods.len()
        || grandchild_asts.iter().any(|(_, _, _, scan)| {
            scan.as_ref()
                .is_none_or(|scan| !scan.complete || !scan.allocations.is_empty())
        })
        || grandchild.methods.iter().any(|method| {
            !matches!(method.outcome, ClassSourceOutcome::Recovered { .. })
                || !complete_anonymous_method(method)
                || method.declaration.is_none()
        })
    {
        return Err(Error::unsupported(
            "anonymous_nested_methods_incomplete",
            "the inner physical class does not have a complete source method set",
        )
        .into());
    }
    let inner_constructor = &capture_proof.constructor;
    let mut inner_methods = Vec::new();
    for method in &grandchild.methods {
        if method.item.identity == *inner_constructor {
            continue;
        }
        let Some((_, ast, _, _)) = grandchild_asts
            .iter()
            .find(|(member, _, _, _)| member == &method.item.identity)
        else {
            return Err(Error::unsupported(
                "anonymous_nested_method_ast_missing",
                "the inner method has no retained same-run AST",
            )
            .into());
        };
        let body = emit_class_source_method_ast(ast, 6, budget).map_err(|stop| {
            enum_projection_stop_error(
                stop,
                "nested anonymous interface projection",
                "anonymous_nested_ir_missing",
            )
        })?;
        let Some(method_text) = method.anonymous_projection_text_at(&body, 5) else {
            return Err(Error::unsupported(
                "anonymous_nested_method_unspellable",
                "the inner method declaration cannot be placed in the nested anonymous body",
            )
            .into());
        };
        inner_methods.push(method_text);
    }
    let hidden_parent_argument_bci = Some(
        class_source_anonymous_outer_argument_bci(site.ast).ok_or_else(|| {
            Error::unsupported(
                "anonymous_nested_outer_argument_unproved",
                "the inner allocation does not pass exactly its parent receiver as capture",
            )
        })?,
    );
    let inner_methods_text = inner_methods.concat();
    let Some(inner_body) = emit_class_source_anonymous_return_at(
        site.ast,
        crate::emit::AnonymousOverride {
            allocation_bci: site.allocation_bci,
            allocation_type: &site.allocation_type,
            source_type: &action_source_name,
            methods: &inner_methods_text,
            hidden_outer_argument_bci: hidden_parent_argument_bci,
            closing_indent: "                ",
        },
        4,
        budget,
    )
    .map_err(|stop| {
        enum_projection_stop_error(
            stop,
            "nested anonymous interface projection",
            "anonymous_nested_ir_missing",
        )
    })?
    else {
        return Err(Error::unsupported(
            "anonymous_nested_return_emission_unmatched",
            "the parent AST did not replace the exact nested allocation node",
        )
        .into());
    };
    let Some(parent_method_text) =
        parent_method_record.anonymous_projection_text_at(&inner_body.text, 3)
    else {
        return Err(Error::unsupported(
            "anonymous_nested_parent_method_unspellable",
            "the parent implementation cannot be placed around its proved inner expression",
        )
        .into());
    };
    let parent_constructor = parent_facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == b"<init>")
        .ok_or_else(|| {
            Error::unsupported(
                "anonymous_nested_parent_constructor_missing",
                "the parent anonymous class has no constructor",
            )
        })?;
    if parent_constructor.descriptor.raw().0 != b"()V" {
        return Err(Error::unsupported(
            "anonymous_nested_parent_capture_unproved",
            "the parent anonymous class constructor has extra capture parameters",
        )
        .into());
    }
    let source_parent_interface = source_class_name(&JvmBytes(parent_interface.to_vec()))
        .expect("the outer interface source name was validated");
    let Some(root_body) = emit_class_source_anonymous_return(
        root_ast,
        root_allocation_bci,
        root_allocation_type,
        &source_parent_interface,
        &parent_method_text,
        None,
        budget,
    )
    .map_err(|stop| {
        enum_projection_stop_error(
            stop,
            "nested anonymous interface projection",
            "anonymous_nested_ir_missing",
        )
    })?
    else {
        return Err(Error::unsupported(
            "anonymous_nested_root_emission_unmatched",
            "the root AST did not replace the exact outer allocation node",
        )
        .into());
    };
    let Some(root_index) = root
        .methods
        .iter()
        .position(|method| method.item.identity == *root_method)
    else {
        return Err(Error::unsupported(
            "anonymous_root_method_missing",
            "the root method report is absent for structured placement",
        )
        .into());
    };
    let implementation_identity = PhysicalMethodId {
        owner: grandchild_definition.clone(),
        name: implementation_method.name.raw().clone(),
        descriptor: implementation_method.descriptor.raw().clone(),
    };
    let implementation_bci = grandchild_asts
        .iter()
        .find(|(method, _, _, _)| method == &implementation_identity)
        .and_then(|(_, ast, _, _)| class_source_method_first_instruction_bci(ast))
        .ok_or_else(|| {
            Error::unsupported(
                "anonymous_nested_method_source_anchor_missing",
                "the inner implementation has no exact retained-method instruction anchor",
            )
        })?;
    let anchors = vec![
        MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: root.class.clone(),
        },
        MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: parent_definition.clone(),
        },
        MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: grandchild_definition.clone(),
        },
        MemberFamilyPhysicalAnchor::MethodPoint {
            method: root_method.clone(),
            bci: root_allocation_bci,
        },
        MemberFamilyPhysicalAnchor::MethodPoint {
            method: root_method.clone(),
            bci: root_constructor_bci,
        },
        MemberFamilyPhysicalAnchor::MethodPoint {
            method: site.method.clone(),
            bci: site.allocation_bci,
        },
        MemberFamilyPhysicalAnchor::MethodPoint {
            method: site.method.clone(),
            bci: site.constructor_bci,
        },
        MemberFamilyPhysicalAnchor::MethodPoint {
            method: implementation_identity,
            bci: implementation_bci,
        },
    ];
    let Some(projected_method) =
        root.methods[root_index].anonymous_return_projection(&root_body, anchors)
    else {
        return Err(Error::unsupported(
            "anonymous_nested_root_method_unspellable",
            "the root expression span could not be attached to its physical anchors",
        )
        .into());
    };
    let Some(old) = source_range_for_method_projection(root, root.methods[root_index].item.index)
    else {
        return Err(Error::unsupported(
            "anonymous_nested_root_writer_rejected",
            "the class-source writer could not reconstruct the unprojected root atomically",
        )
        .into());
    };
    let base = plan.ensure_text_bound(&root.text);
    if plan.text() != Some(root.text.as_str()) {
        root.usage = budget.usage();
        return Ok(());
    }
    let origins = derived_origin_seeds(&projected_method.derived);
    let placement = Placement::LocalReplacement {
        base,
        old,
        text: projected_method.text.clone(),
        derived: projected_method.derived,
    };
    if let Err(conflict) = port.commit_anonymous_projection(
        plan,
        ProjectionKind::NestedAnonymousInterface,
        root,
        root_index,
        root_method,
        root_allocation_bci,
        root_constructor_bci,
        &[parent_definition.clone(), grandchild_definition.clone()],
        projected_method.text,
        placement,
        origins,
        true,
    ) {
        record_post_commit_conflict(plan, root, &conflict, budget);
        root.anonymous_interface_projection = ClassSourceAnonymousInterfaceProjection::Refused {
            reason: projection_conflict_reason(&conflict),
        };
        root.usage = budget.usage();
        return Ok(());
    }
    merge_execution(&mut root.execution, parent_report.execution.clone());
    merge_execution(&mut root.execution, grandchild.execution.clone());
    root.usage = budget.usage();
    Ok(())
}

/// Project one direct-superclass anonymous allocation into `root` and commit through `port`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_class_source_anonymous_super<P: ClassUnitPreparationPort>(
    port: &mut P,
    root: &mut ClassSourceReport,
    root_method: &PhysicalMethodId,
    allocation_bci: u32,
    constructor_bci: u32,
    allocation_class: &JvmBytes,
    allocation_type: &str,
    site_shape: AnonymousSiteShape,
    root_ast: &ClassSourceMethodAst,
    root_asts: &[RetainedMethodAst],
    root_nesting: &ClassSourceAssemblyContext,
    child_definition: PhysicalDefinitionId,
    child_read: P::ClassRead,
    mut child_execution: ExecutionReport,
    plan: &mut ClassModificationPlan,
    budget: &mut Budget,
) -> std::result::Result<(), P::Failure> {
    let root_name = root
        .declaration
        .as_ref()
        .ok_or_else(|| Error::unsupported("anonymous_root_unspelled", "root class is unspelled"))?
        .item
        .declaration
        .this_class
        .raw()
        .0
        .clone();
    let child_name = allocation_class.0.as_slice();
    let child_facts = port.read_facts(&child_read).clone();
    let child_bytes = port.read_bytes(&child_read).to_vec();
    let root_rows: Vec<_> = root_nesting
        .resolved_inner_classes
        .iter()
        .filter(|row| row.class == child_name)
        .collect();
    if child_facts.this_class.raw() != allocation_class
        || child_facts.stopped_at.is_some()
        || child_bytes
            .get(6..8)
            .is_none_or(|v| u16::from_be_bytes([v[0], v[1]]) > 52)
        || (child_facts.field_count != 0 && anonymous_val_capture_field(&child_facts).is_none())
        || child_facts.fields.len() as u64 != child_facts.field_count
        || child_facts.methods.len() as u64 != child_facts.method_count
        || child_facts.methods.is_empty()
        || child_facts
            .methods
            .iter()
            .any(|method| method.name.raw().0 == b"<clinit>")
        || !child_facts.interfaces.is_empty()
        || child_facts.access_flags & (0x0200 | 0x0400) != 0
        || root_rows.len() != 1
        || root_rows[0].outer_class.is_some()
        || root_rows[0].inner_name.is_some()
        || root_nesting
            .major_version
            .is_none_or(|version| version > 52)
    {
        return Err(Error::unsupported(
            "anonymous_super_child_shape_unproved",
            "the child is not a complete Java 8 direct superclass subclass with at most one proved capture field",
        )
        .into());
    }
    let Some(parent_name) = child_facts
        .super_class
        .as_ref()
        .map(|name| name.raw().0.to_vec())
    else {
        return Err(
            Error::unsupported("anonymous_super_missing", "the child has no superclass").into(),
        );
    };
    if parent_name.as_slice() == b"java/lang/Object"
        || !spellable_source_type(&parent_name, &root_name)
    {
        return Err(Error::unsupported(
            "anonymous_super_source_type_unproved",
            "the superclass is not a same-package, directly spellable source type",
        )
        .into());
    }
    let Some((_parent_definition, parent_read)) = port.resolve_dependency_read_raw(
        Some(root_method),
        &parent_name,
        &mut child_execution,
        budget,
    )?
    else {
        return Err(Error::unsupported(
            "anonymous_super_unresolved",
            "the exact direct superclass does not resolve in the selected environment",
        )
        .into());
    };
    let parent_facts = port.read_facts(&parent_read).clone();
    let parent_bytes = port.read_bytes(&parent_read).to_vec();
    drop(parent_read);
    if parent_facts.stopped_at.is_some()
        || parent_bytes
            .get(6..8)
            .is_none_or(|v| u16::from_be_bytes([v[0], v[1]]) > 52)
        || parent_facts.access_flags & (0x0200 | 0x0010) != 0
        || (parent_facts.access_flags & 0x0001 == 0
            && internal_package(&parent_name) != internal_package(&root_name))
    {
        return Err(Error::unsupported(
            "anonymous_super_declaration_unproved",
            "the direct superclass is not a source-accessible Java 8 non-final class",
        )
        .into());
    }
    let direct_return_parameters: Option<Vec<Vec<u8>>> = if site_shape
        == AnonymousSiteShape::DirectReturn
    {
        let descriptor = match descriptor_facts(&root_method.descriptor.0, DescriptorKind::Method) {
            Ok(descriptor) => descriptor,
            Err(_) => {
                return Err(Error::unsupported(
                    "anonymous_super_return_type_unproved",
                    "the root method descriptor does not parse",
                )
                .into());
            }
        };
        let declared_return = match descriptor.result() {
            Some(component) if !component.is_array() => {
                component.object_name().map(|name| name.0.as_slice())
            }
            _ => None,
        };
        let Some(declared_return) = declared_return else {
            return Err(Error::unsupported(
                "anonymous_super_return_type_unproved",
                "the root method return type is not a directly named reference type",
            )
            .into());
        };
        if !spellable_source_type(declared_return, &root_name) {
            return Err(Error::unsupported(
                "anonymous_super_source_type_unproved",
                "the declared return type is not a same-package, directly spellable source type",
            )
            .into());
        }
        let mut proved_supertypes = std::iter::once(parent_name.as_slice())
            .chain(
                parent_facts
                    .super_class
                    .as_ref()
                    .map(|name| name.raw().0.as_slice()),
            )
            .chain(
                parent_facts
                    .interfaces
                    .iter()
                    .map(|interface| interface.raw().0.as_slice()),
            );
        if !proved_supertypes.any(|proved| proved == declared_return) {
            return Err(Error::unsupported(
                "anonymous_super_return_type_unproved",
                "the root method return type is neither the superclass nor one of its proved direct supertypes",
            )
            .into());
        }
        let parameters: Option<Vec<&[u8]>> = descriptor
            .parameters()
            .iter()
            .map(|parameter| parameter.bytes(&root_method.descriptor.0))
            .collect();
        let capture_descriptor =
            anonymous_val_capture_field(&child_facts).map(|(_, descriptor)| descriptor);
        let parameter_table_carries_the_capture =
            parameters.as_deref().is_some_and(|table| match table {
                [] => true,
                [only] => capture_descriptor.as_deref() == Some(*only),
                [_, _, ..] => false,
            });
        if !parameter_table_carries_the_capture {
            return Err(Error::unsupported(
                "anonymous_super_return_type_unproved",
                "the root method parameter table is neither empty nor the single proved capture descriptor",
            )
            .into());
        }
        Some(
            parameters
                .unwrap_or_default()
                .into_iter()
                .map(<[u8]>::to_vec)
                .collect(),
        )
    } else {
        None
    };
    let constructors: Vec<_> = child_facts
        .methods
        .iter()
        .filter(|m| m.name.raw().0 == b"<init>")
        .collect();
    if constructors.len() != 1 {
        return Err(Error::unsupported(
            "anonymous_child_constructor_unproved",
            "the child does not have exactly one physical constructor",
        )
        .into());
    }
    let constructor_descriptor = constructors[0].descriptor.raw().0.clone();
    let mixed = match anonymous_val_capture_field(&child_facts) {
        Some((field_name, field_descriptor)) => Some(prove_anonymous_super_val_capture(
            port,
            &child_definition,
            &child_facts,
            &root_name,
            &field_name,
            &field_descriptor,
            &constructor_descriptor,
            CaptureReadReceiver::EntryThis,
            &mut child_execution,
            budget,
        )?),
        None => None,
    };
    let census_capture_descriptor = mixed.as_ref().map_or(
        [b"L".as_slice(), root_name.as_slice(), b";"].concat(),
        |mixed| mixed.field_descriptor.clone(),
    );
    prove_anonymous_owner_xrefs(
        port,
        &root.class,
        &child_definition,
        root_method,
        allocation_bci,
        constructor_bci,
        child_name,
        &census_capture_descriptor,
        &constructor_descriptor,
        mixed.as_ref().map(|mixed| &mixed.proof),
        None,
        if site_shape == AnonymousSiteShape::DirectReturn {
            AnonymousOwnerCensusPath::DirectSuperclassDirectReturn
        } else {
            AnonymousOwnerCensusPath::Unwidened
        },
        &mut child_execution,
        budget,
    )?;
    let pool = class_constant_pool(&child_bytes, budget)?;
    let child_shells: Vec<_> = child_facts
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
    let child_nesting =
        read_class_source_assembly_context(&child_bytes, &child_shells, &pool, budget)?;
    let child_self_rows: Vec<_> = child_nesting
        .resolved_inner_classes
        .iter()
        .filter(|row| row.class == child_name)
        .collect();
    if child_self_rows.len() != 1
        || child_self_rows[0].outer_class.is_some()
        || child_self_rows[0].inner_name.is_some()
        || child_self_rows[0].access_flags != root_rows[0].access_flags
        || child_nesting
            .major_version
            .is_none_or(|version| version > 52)
        || child_nesting
            .resolved_enclosing_method
            .as_ref()
            .is_none_or(|enclosing| {
                enclosing.class != root_name
                    || enclosing.method.as_ref()
                        != Some(&(root_method.name.clone(), root_method.descriptor.clone()))
            })
    {
        return Err(Error::unsupported(
            "anonymous_child_enclosing_method_unproved",
            "the child lacks the exact typed EnclosingMethod and anonymous self row",
        )
        .into());
    }
    let expected_super_descriptor = mixed
        .as_ref()
        .map_or(constructor_descriptor.clone(), |mixed| {
            mixed.partition.super_descriptor.clone()
        });
    let matching_super_constructors: Vec<_> = parent_facts
        .methods
        .iter()
        .filter(|m| {
            m.name.raw().0 == b"<init>" && m.descriptor.raw().0 == expected_super_descriptor
        })
        .collect();
    if matching_super_constructors.len() != 1
        || matching_super_constructors[0].access_flags & 0x0002 != 0
        || (matching_super_constructors[0].access_flags & (0x0001 | 0x0004) == 0
            && internal_package(&parent_name) != internal_package(&root_name))
    {
        return Err(Error::unsupported(
            "anonymous_super_constructor_unproved",
            "the exact superclass constructor is absent or inaccessible from this package",
        )
        .into());
    }
    charge_item(budget)?;
    let prepared_child = port.prepare_child_class(
        &child_definition,
        child_read,
        super::ChildClassPreparationOptions {
            include_class_item: true,
            execution: child_execution,
            diagnostics: Vec::new(),
            retain_asts: true,
        },
        budget,
    )?;
    let child = prepared_child.report;
    let child_asts = prepared_child.method_asts;
    if !matches!(child.execution, ExecutionReport::Complete { .. })
        || child.methods.len() != child_facts.methods.len()
        || child_asts.len() != child_facts.methods.len()
        || child_asts
            .iter()
            .any(|(_, _, _, scan)| scan.as_ref().is_none_or(|scan| !scan.complete))
        || child.methods.iter().any(|method| {
            !matches!(method.outcome, ClassSourceOutcome::Recovered { .. })
                || !complete_anonymous_method(method)
                || method.declaration.is_none()
        })
    {
        return Err(Error::unsupported(
            "anonymous_child_methods_incomplete",
            "every child method must have a complete structured Java body and source declaration",
        )
        .into());
    }
    let constructor_identity = PhysicalMethodId {
        owner: child_definition.clone(),
        name: JvmBytes(b"<init>".to_vec()),
        descriptor: JvmBytes(constructor_descriptor.clone()),
    };
    let Some((_, constructor_ast, proof, _)) = child_asts
        .iter()
        .find(|(member, _, _, _)| member == &constructor_identity)
    else {
        return Err(Error::unsupported(
            "anonymous_child_constructor_ast_missing",
            "the constructor lacks its same-run initializer or forwarding proof",
        )
        .into());
    };
    let constructor_initializer =
        class_source_anonymous_constructor_initializer_bci(constructor_ast);
    let initializer_text = if let Some(mixed) = mixed.as_ref() {
        if proof.is_some() || constructor_initializer.is_some() {
            return Err(Error::unsupported(
                "anonymous_super_forwarding_unproved",
                "the mixed constructor must hide behind the proved parameter partition alone",
            )
            .into());
        }
        if mixed.proof.constructor.descriptor.0 != constructor_descriptor {
            return Err(Error::unsupported(
                "anonymous_super_forwarding_unproved",
                "the proved capture constructor is not the selected physical constructor",
            )
            .into());
        }
        String::new()
    } else if let Some(proof) = proof {
        let forwarded: Vec<u16> = proof.parameters.iter().map(|(slot, _)| *slot).collect();
        if proof.has_field_writes()
            || proof.forwarded_parameter_slots != forwarded
            || proof.init.class != JvmBytes(parent_name.clone()).to_unicode()
            || proof.init.target != Some(ConstructorTarget::Super)
            || !proof.init.presented
            || constructor_initializer.is_some()
        {
            return Err(Error::unsupported(
                "anonymous_super_forwarding_unproved",
                "the same-run constructor AST, SSA and Code do not prove exact ordered slot forwarding",
            )
            .into());
        }
        String::new()
    } else if let Some(initializer) = constructor_initializer {
        let root_field = root.fields.iter().any(|field| {
            field.item.name.raw().0 == initializer.name.0.as_slice()
                && field.item.descriptor.raw().0 == initializer.descriptor.0.as_slice()
                && field.item.access_flags & 0x0008 != 0
        });
        if initializer.owner.0.as_slice() != root_name.as_slice()
            || initializer.super_owner.0.as_slice() != parent_name.as_slice()
            || initializer.descriptor.0.as_slice() != b"I"
            || !root_field
        {
            return Err(Error::unsupported(
                "anonymous_child_initializer_field_unproved",
                "the constructor write does not name one declared static int field of the root class",
            )
            .into());
        }
        let Some(statement) = emit_class_source_anonymous_constructor_initializer(
            constructor_ast,
            initializer.bci,
            budget,
        )
        .map_err(|stop| {
            enum_projection_stop_error(
                stop,
                "anonymous superclass projection",
                "anonymous_super_ir_missing",
            )
        })?
        else {
            return Err(Error::unsupported(
                "anonymous_child_initializer_ast_missing",
                "the proved constructor field write is absent from its same-run AST",
            )
            .into());
        };
        format!("            {{\n{statement}            }}\n")
    } else {
        return Err(Error::unsupported(
            "anonymous_child_constructor_ast_missing",
            "the constructor lacks its same-run forwarding or initializer proof",
        )
        .into());
    };
    let capture_site = match mixed.as_ref() {
        Some(mixed) => {
            let [capture_slot] = mixed.partition.capture_parameter_slots.as_slice() else {
                return Err(Error::unsupported(
                    "anonymous_super_capture_unsupported",
                    "only one capture parameter is projectable",
                )
                .into());
            };
            let Some((_, _, _, root_scan)) = root_asts
                .iter()
                .find(|(member, _, _, _)| member == root_method)
            else {
                return Err(Error::unsupported(
                    "anonymous_root_ast_missing",
                    "the selected allocation has no retained root method AST",
                )
                .into());
            };
            let Some(root_scan) = root_scan.as_ref() else {
                return Err(Error::unsupported(
                    "anonymous_root_ast_missing",
                    "the root method has no complete allocation scan",
                )
                .into());
            };
            let parameterized_shape = direct_return_parameters.as_ref().is_some_and(|parameters| {
                matches!(
                    parameters.as_slice(),
                    [only] if only == &mixed.field_descriptor
                )
            });
            if parameterized_shape && !root_scan.complete {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the parameterized root method's allocation scan is incomplete",
                )
                .into());
            }
            let sites: Vec<_> = root_scan
                .allocations
                .iter()
                .filter(|site| {
                    site.member == *root_method
                        && site.head_bci == allocation_bci
                        && site.class == *allocation_class
                        && site.constructor_bci == Some(constructor_bci)
                })
                .collect();
            let [site] = sites.as_slice() else {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the allocation has no unique same-run site proof",
                )
                .into());
            };
            if !site.verified
                || site.argument_bcis.len() != mixed.partition.super_parameter_slots.len() + 1
            {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the site's constructor arguments do not match the proved parameter roles",
                )
                .into());
            }
            let Some((_, _, argument_bcis, _)) = class_source_anonymous_return_site(root_ast)
            else {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the allocation has no same-run site expression",
                )
                .into());
            };
            if argument_bcis != site.argument_bcis.as_slice() {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the same-run AST arguments and the verified site disagree",
                )
                .into());
            }
            let capture_argument_bci = site.argument_bcis[site.argument_bcis.len() - 1];
            let Some((capture_name, capture_presented)) =
                class_source_anonymous_argument_local(root_ast, argument_bcis.len() - 1)
            else {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the captured constructor argument is not a root local reference",
                )
                .into());
            };
            let parameter_name = if parameterized_shape {
                let method_record = root
                    .methods
                    .iter()
                    .find(|method| method.item.identity == *root_method);
                if method_record.is_none_or(|method| method.item.access_flags & 0x0008 == 0) {
                    return Err(Error::unsupported(
                        "anonymous_capture_argument_unproved",
                        "the parameterized root method is not a static method",
                    )
                    .into());
                }
                Some(
                    class_source_single_parameter_name(root_ast, 0).ok_or_else(|| {
                        Error::unsupported(
                            "anonymous_capture_argument_unproved",
                            "the root method's capture parameter has no AST name",
                        )
                    })?,
                )
            } else {
                None
            };
            let analyzed = port.analyze_method_ir(root_method, budget)?;
            merge_execution(&mut root.execution, analyzed.report().execution.clone());
            if analyzed.report().method != *root_method
                || !matches!(
                    analyzed.report().execution,
                    ExecutionReport::Complete { .. }
                )
            {
                return Err(Error::unsupported(
                    "anonymous_super_capture_ir_incomplete",
                    "the root method SSA analysis did not complete",
                )
                .into());
            }
            let (Some(root_code), Some(root_ssa)) = (analyzed.ir().code(), analyzed.ir().ssa())
            else {
                return Err(Error::unsupported(
                    "anonymous_super_capture_ir_incomplete",
                    "the root method code or SSA is unavailable",
                )
                .into());
            };
            if root_code.stopped_at.is_some() {
                return Err(Error::unsupported(
                    "anonymous_super_capture_ir_incomplete",
                    "the root method code is incomplete",
                )
                .into());
            }
            let Some(argument_instruction) = root_ssa
                .blocks()
                .iter()
                .flat_map(|block| block.instructions())
                .find(|instruction| instruction.bci() == capture_argument_bci)
            else {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the captured argument's producing instruction is absent",
                )
                .into());
            };
            if argument_instruction.writes().len() != 1 {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the captured argument is not a single-value producer",
                )
                .into());
            }
            let Some((IrSlot::Local(slot), local_value)) = argument_instruction.reads().first()
            else {
                return Err(Error::unsupported(
                    "anonymous_capture_argument_unproved",
                    "the captured argument does not load a root local",
                )
                .into());
            };
            match (
                root_ssa.value(*local_value).def(),
                local_slot_single_write(root_ssa, *slot),
            ) {
                (Definition::Instruction { bci: write_bci, .. }, Ok(Some(assigned_bci)))
                    if *write_bci == assigned_bci => {}
                (Definition::Entry { .. }, Ok(None)) => {}
                _ => {
                    return Err(Error::unsupported(
                        "anonymous_capture_argument_unproved",
                        "the captured root local does not denote one value",
                    )
                    .into());
                }
            }
            if parameterized_shape {
                match root_ssa.value(*local_value).def() {
                    Definition::Entry {
                        slot: IrSlot::Local(entry_slot),
                        ..
                    } if *entry_slot == 0 => {}
                    _ => {
                        return Err(Error::unsupported(
                            "anonymous_capture_argument_unproved",
                            "the captured constructor argument is not the root method's own parameter",
                        )
                        .into());
                    }
                }
                if root_ssa.value(*local_value).uses().len() != 1 {
                    return Err(Error::unsupported(
                        "anonymous_capture_argument_unproved",
                        "the capture parameter is consumed beyond the allocation argument",
                    )
                    .into());
                }
            }
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            Some(AnonymousSuperCaptureSite {
                argument_bci: capture_argument_bci,
                slot: *capture_slot,
                local_name: parameter_name.unwrap_or(capture_name),
                presented: capture_presented,
            })
        }
        None => None,
    };
    let mut method_texts = Vec::new();
    for method in &child.methods {
        if method.item.identity == constructor_identity {
            continue;
        }
        let Some((_, ast, _, _)) = child_asts
            .iter()
            .find(|(member, _, _, _)| member == &method.item.identity)
        else {
            return Err(Error::unsupported(
                "anonymous_child_method_ast_missing",
                "a child method has no same-run AST",
            )
            .into());
        };
        let ast = match mixed.as_ref() {
            Some(mixed) => {
                let site = capture_site
                    .as_ref()
                    .expect("a mixed capture carries its allocation-site proof");
                let reads: Vec<_> = mixed
                    .proof
                    .reads
                    .iter()
                    .filter(|read| read.method == method.item.identity)
                    .map(|read| CapturedParameterReadInput {
                        method: method.item.identity.clone(),
                        read_bci: read.bci,
                        field_owner: child_facts.this_class.raw().clone(),
                        field_name: mixed.field_name.clone(),
                        field_descriptor: JvmBytes(mixed.field_descriptor.clone()),
                        parameter_slot: site.slot,
                        parameter_name: site.local_name.clone(),
                        parameter_presented: site.presented.clone(),
                        constructor: mixed.proof.constructor.clone(),
                        constructor_write_bci: mixed.proof.write_bci,
                    })
                    .collect();
                if reads.is_empty() {
                    (*ast).clone()
                } else {
                    project_class_source_captured_parameter_reads(ast, &reads, budget)
                        .map_err(|stop| {
                            enum_projection_stop_error(
                                stop,
                                "anonymous superclass capture projection",
                                "anonymous_super_ir_missing",
                            )
                        })?
                        .ok_or_else(|| {
                            Error::unsupported(
                                "anonymous_child_capture_ast_mismatch",
                                "each proved capture read must map to exactly one matching field expression in the same-run AST",
                            )
                        })?
                }
            }
            None => (*ast).clone(),
        };
        let body = emit_class_source_method_ast(&ast, 4, budget).map_err(|stop| {
            enum_projection_stop_error(
                stop,
                "anonymous superclass projection",
                "anonymous_super_ir_missing",
            )
        })?;
        let Some(text) = method.anonymous_projection_text(&body) else {
            return Err(Error::unsupported(
                "anonymous_child_method_unspellable",
                "a child method cannot be projected from its physical declaration",
            )
            .into());
        };
        method_texts.push(text);
    }
    let source_type = source_class_name(&JvmBytes(parent_name.clone()))
        .expect("the superclass source name was validated");
    let Some(body) = emit_class_source_anonymous_return(
        root_ast,
        allocation_bci,
        allocation_type,
        &source_type,
        &format!("{initializer_text}{}", method_texts.concat()),
        capture_site.as_ref().map(|site| site.argument_bci),
        budget,
    )
    .map_err(|stop| {
        enum_projection_stop_error(
            stop,
            "anonymous superclass projection",
            "anonymous_super_ir_missing",
        )
    })?
    else {
        return Err(Error::unsupported(
            "anonymous_return_emission_unmatched",
            "the root emitter could not match the exact allocation node",
        )
        .into());
    };
    if site_shape == AnonymousSiteShape::LocalDeclInitializer && body.text.contains("// @bytecode")
    {
        return Err(Error::unsupported(
            "anonymous_decl_site_body_unproved",
            "the statements around the initializer site are not wholly structured",
        )
        .into());
    }
    if body.text.contains(allocation_type) {
        return Err(Error::unsupported(
            "anonymous_decl_site_retype_incomplete",
            "the anonymous child's pool-form name survives the left-hand retype",
        )
        .into());
    }
    let Some(index) = root
        .methods
        .iter()
        .position(|method| method.item.identity == *root_method)
    else {
        return Err(Error::unsupported(
            "anonymous_root_method_missing",
            "the selected root method is absent",
        )
        .into());
    };
    let Some(projected) = root.methods[index].anonymous_return_projection_text(&body.text) else {
        return Err(Error::unsupported(
            "anonymous_root_method_unspellable",
            "the root method cannot wrap the anonymous expression",
        )
        .into());
    };
    let old = {
        let range = replayed_method_declaration_range(root, root.methods[index].item.index);
        let method_text = root.methods[index].text.as_str();
        match range {
            Some(range)
                if range.len() == method_text.len()
                    && root.text.get(range.clone()) == Some(method_text) =>
            {
                range
            }
            _ => {
                return Err(Error::unsupported(
                    "anonymous_root_text_ambiguous",
                    "the root method has no unique source-unit placement",
                )
                .into());
            }
        }
    };
    let base = plan.ensure_text_bound(&root.text);
    if plan.text() != Some(root.text.as_str()) {
        root.usage = budget.usage();
        return Ok(());
    }
    if let Err(conflict) = port.commit_anonymous_projection(
        plan,
        ProjectionKind::AnonymousSuper,
        root,
        index,
        root_method,
        allocation_bci,
        constructor_bci,
        std::slice::from_ref(&child_definition),
        projected.clone(),
        Placement::LocalReplacement {
            base,
            old,
            text: projected,
            derived: Vec::new(),
        },
        Vec::new(),
        false,
    ) {
        record_post_commit_conflict(plan, root, &conflict, budget);
        root.usage = budget.usage();
        return Ok(());
    }
    root.usage = budget.usage();
    Ok(())
}

#[cfg(test)]
mod tests {
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant, SnapshotId,
    };

    use crate::report::{AnonymousAllocationCandidate, AnonymousAllocationScan};
    use crate::source_proof::unique_anonymous_allocation;

    fn physical_method() -> PhysicalMethodId {
        PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("fixture".to_owned()),
                },
                class_bytes: ClassBytesId {
                    digest: Digest("00".repeat(32)),
                    length: 1,
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"make".to_vec()),
            descriptor: JvmBytes(b"()LI;".to_vec()),
        }
    }

    fn allocation(bci: u32) -> AnonymousAllocationCandidate {
        AnonymousAllocationCandidate {
            #[cfg(any(test, feature = "test-support"))]
            observation: crate::observation::Token::candidate(),
            member: physical_method(),
            head_bci: bci,
            class: JvmBytes::from_unicode("Subject$1"),
            verified: true,
            constructor_bci: Some(bci + 3),
            argument_bcis: Vec::new(),
            argument_parameter_slots: Vec::new(),
        }
    }

    #[test]
    fn two_sites_in_the_same_method_are_not_one_unique_allocation() {
        let method = physical_method();
        let scans = [(
            method.clone(),
            Some(AnonymousAllocationScan {
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::candidate(),
                complete: true,
                allocations: vec![allocation(0), allocation(8)],
            }),
        )];
        assert!(
            unique_anonymous_allocation(&scans, std::slice::from_ref(&method), "Subject$1")
                .is_none()
        );
    }

    #[test]
    fn one_site_requires_a_complete_scan_and_verified_candidate() {
        let method = physical_method();
        let expected = std::slice::from_ref(&method);
        let complete = [(
            method.clone(),
            Some(AnonymousAllocationScan {
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::candidate(),
                complete: true,
                allocations: vec![allocation(0)],
            }),
        )];
        assert_eq!(
            unique_anonymous_allocation(&complete, expected, "Subject$1").map(|site| site.head_bci),
            Some(0)
        );

        let incomplete = [(
            method.clone(),
            Some(AnonymousAllocationScan {
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::candidate(),
                complete: false,
                allocations: vec![allocation(0)],
            }),
        )];
        assert!(unique_anonymous_allocation(&incomplete, expected, "Subject$1").is_none());

        let mut refused = allocation(0);
        refused.verified = false;
        let unverified = [(
            method.clone(),
            Some(AnonymousAllocationScan {
                #[cfg(any(test, feature = "test-support"))]
                observation: crate::observation::Token::candidate(),
                complete: true,
                allocations: vec![refused],
            }),
        )];
        assert!(unique_anonymous_allocation(&unverified, expected, "Subject$1").is_none());

        let missing_method = PhysicalMethodId {
            name: JvmBytes(b"other".to_vec()),
            ..method.clone()
        };
        assert!(
            unique_anonymous_allocation(&complete, &[method.clone(), missing_method], "Subject$1")
                .is_none()
        );
    }
}
