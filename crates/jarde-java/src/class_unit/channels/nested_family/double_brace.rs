//! Double-brace initialization allocation-site proof and source folding channel.

use jarde_jvm::method_ir::{Definition, Slot as IrSlot};
use jarde_reader::budget::Budget;
use jarde_reader::classfile::{DescriptorKind, descriptor_facts};
use jarde_reader::model::{ExecutionReport, JvmBytes, PhysicalMethodId};

use crate::class_unit::channels::nested_family::{
    AnonymousOwnerCensusPath, AnonymousSuperCaptureSite, ClassUnitPreparationPort,
    RetainedMethodAst, anonymous_child_name, anonymous_val_capture_field, charge_item,
    child_hidden, complete_anonymous_method, declaration_hidden, derived_origin_seeds,
    double_brace_derived, error_ends_the_request, extend_request_ending_member_diagnostics,
    prove_anonymous_owner_xrefs, prove_anonymous_super_val_capture,
};
use crate::class_unit::ends_the_request;
use crate::class_unit::model::ClassSourceAssemblyContext;
use crate::class_unit::plan::{
    CandidatePlan, ClassModificationPlan, Declaration, Edit, HiddenRendering, Placement,
    ProjectionKind, RelatedUses, Slot, bind_report_class_map, class_definition_origin,
    record_post_commit_conflict,
};
use crate::class_unit::source_model::{
    ClassSourceAnonymousInterfaceProjection, ClassSourceOutcome, ClassSourceReport,
    MemberFamilyMethodText, MemberFamilyPhysicalAnchor, replayed_method_declaration_ranges,
};
use crate::member_capture::{CaptureReadReceiver, local_slot_single_write};
use crate::names::source_class_name;
use crate::report::{
    AnonymousAllocationCandidate, CapturedParameterReadInput, ClassSourceMethodAst,
    class_source_allocation_argument_local, emit_class_source_anonymous_instance_block,
    emit_class_source_anonymous_return,
};
use crate::source_proof::{enum_projection_stop_error, spellable_source_name};

/// Presents the source-level **double-brace form** at one single-use allocation point (change
/// `recover-double-brace-allocation-site`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_class_source_double_brace<P: ClassUnitPreparationPort>(
    port: &mut P,
    root: &mut ClassSourceReport,
    root_asts: &[RetainedMethodAst],
    root_nesting: &ClassSourceAssemblyContext,
    plan: &mut ClassModificationPlan,
    budget: &mut Budget,
) -> std::result::Result<(), P::Failure> {
    let Some(root_name) = root
        .declaration
        .as_ref()
        .map(|declaration| declaration.item.declaration.this_class.raw().0.clone())
    else {
        return Ok(());
    };
    if root_nesting
        .major_version
        .is_none_or(|version| version > 52)
    {
        return Ok(());
    }
    let mut staged = Vec::new();
    for (member, ast, _, scan) in root_asts {
        let Some(scan) = scan.as_ref() else {
            continue;
        };
        let candidates: Vec<_> = scan
            .allocations
            .iter()
            .filter(|site| site.verified && anonymous_child_name(&root_name, &site.class.0))
            .collect();
        let [site] = candidates.as_slice() else {
            continue;
        };
        let projection = match prove_double_brace_allocation(
            port,
            root,
            member,
            ast,
            site,
            root_nesting,
            budget,
        ) {
            Ok(projection) => projection,
            Err(error) if port.failure_ends_request(&error, budget) => return Err(error),
            Err(_) => continue,
        };
        if let Some(projected) = projection {
            staged.push(projected);
        }
    }
    // Other channels have already committed. This snapshot is only the points below.
    let checkpoint = plan.clone();
    let checkpoint_text = root.text.clone();
    let mut rewritten_methods: Vec<(usize, String)> = Vec::new();
    // One plain replay for all staged methods, taken before this pass rewrites `root.text`.
    let replayed = (!staged.is_empty())
        .then(|| replayed_method_declaration_ranges(root))
        .flatten();
    let mut declaration_ranges: Vec<Option<std::ops::Range<usize>>> = staged
        .iter()
        .map(|(index, _projected)| {
            let record = root.methods.get(*index)?;
            replayed.as_ref()?.get(&record.item.index).cloned()
        })
        .collect();
    for (staged_at, (index, projected)) in staged.into_iter().enumerate() {
        let MemberFamilyMethodText {
            index: _,
            text,
            derived: ranges,
        } = projected;
        let Some(record) = root.methods.get(index) else {
            continue;
        };
        let original = record.text.clone();
        let Some(range) = declaration_ranges[staged_at].clone() else {
            continue;
        };
        if range.len() != original.len() || root.text.get(range.clone()) != Some(original.as_str())
        {
            continue;
        }
        let offset = range.start;
        let method_identity = record.item.identity.clone();
        let method_index = record.item.index;
        if declaration_hidden(plan, &method_identity) {
            continue;
        }
        let child = ranges.iter().find_map(|projection| {
            projection.anchors.iter().find_map(|anchor| match anchor {
                MemberFamilyPhysicalAnchor::ClassDefinition { definition }
                    if definition != &root.class =>
                {
                    Some(definition.clone())
                }
                _ => None,
            })
        });
        let base = plan.ensure_text_bound(&root.text);
        if plan.text() != Some(root.text.as_str()) {
            continue;
        }
        let mut edits = vec![Edit::Write {
            slot: Slot::MethodBody {
                id: method_identity.clone(),
                index: method_index,
            },
            payload: (),
            compose: None,
            origins: derived_origin_seeds(&ranges),
        }];
        if let Some(child) = child
            && !child_hidden(plan, &child)
        {
            edits.push(Edit::Hide {
                target: Declaration::Child(child.clone()),
                rendering: HiddenRendering::Omitted,
                origins: vec![class_definition_origin(&child)],
            });
        }
        let candidate = CandidatePlan {
            channel: ProjectionKind::DoubleBrace,
            primary: Declaration::Method {
                id: method_identity,
                index: method_index,
            },
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits,
            placement: Placement::LocalReplacement {
                base,
                old: offset..offset + original.len(),
                text: text.clone(),
                derived: ranges,
            },
            require_closed_uses: false,
        };
        let committed = match port.commit_post(plan, candidate) {
            Ok(committed) => committed,
            Err(conflict) => {
                let committed_any = !rewritten_methods.is_empty();
                *plan = checkpoint;
                root.text = checkpoint_text;
                for (index, text) in rewritten_methods {
                    root.methods[index].text = text;
                }
                if committed_any {
                    bind_report_class_map(root, plan);
                }
                record_post_commit_conflict(plan, root, &conflict, budget);
                return Ok(());
            }
        };
        root.text = committed
            .new_text
            .expect("a method replacement produces text");
        bind_report_class_map(root, plan);
        let delta = text.len() as isize - original.len() as isize;
        for later in declaration_ranges.iter_mut().skip(staged_at + 1) {
            let Some(later_range) = later.clone() else {
                continue;
            };
            if range.end <= later_range.start {
                let start = later_range.start as isize + delta;
                let end = later_range.end as isize + delta;
                *later = Some((start as usize)..(end as usize));
            } else if later_range.start <= range.start && range.end <= later_range.end {
                *later = None;
            }
        }
        rewritten_methods.push((index, original));
        root.methods[index].text = text;
    }
    let derived = double_brace_derived(plan);
    if derived.is_empty() {
        return Ok(());
    }
    root.anonymous_interface_projection =
        ClassSourceAnonymousInterfaceProjection::Projected { derived };
    root.usage = budget.usage();
    Ok(())
}

/// Proves the double-brace admission of one allocation point and stages its projection.
///
/// `None` is every shape the four criteria do not prove; `Err` only a stop that ends the
/// shared request.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_double_brace_allocation<P: ClassUnitPreparationPort>(
    port: &mut P,
    root: &ClassSourceReport,
    root_method: &PhysicalMethodId,
    root_ast: &ClassSourceMethodAst,
    site: &AnonymousAllocationCandidate,
    root_nesting: &ClassSourceAssemblyContext,
    budget: &mut Budget,
) -> std::result::Result<Option<(usize, MemberFamilyMethodText)>, P::Failure> {
    port.on_capture_stop_prefix("double", root, Some(&site.class));
    port.on_owner_census_prefix("double", root, Some(&site.class));
    port.on_double_brace_postbody(root_method, budget);
    let Some(root_name) = root
        .declaration
        .as_ref()
        .map(|declaration| declaration.item.declaration.this_class.raw().0.clone())
    else {
        return Ok(None);
    };
    let Some(constructor_bci) = site.constructor_bci else {
        return Ok(None);
    };
    let child_name = &site.class.0;
    let Some(allocation_type) = site.class.to_unicode() else {
        return Ok(None);
    };
    let root_rows: Vec<_> = root_nesting
        .resolved_inner_classes
        .iter()
        .filter(|row| row.class == child_name.as_slice())
        .collect();
    if root_rows.len() != 1
        || root_rows[0].outer_class.is_some()
        || root_rows[0].inner_name.is_some()
    {
        return Ok(None);
    }
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let Some((child_definition, child_read)) = port.resolve_dependency_proof_read(
        Some(root_method),
        child_name.as_slice(),
        &mut execution,
        budget,
    )?
    else {
        return Ok(None);
    };
    let child_facts = port.read_facts(&child_read).clone();
    let child_bytes = port.read_bytes(&child_read);
    let constructors: Vec<_> = child_facts
        .methods
        .iter()
        .filter(|method| method.name.raw().0 == b"<init>")
        .collect();
    if child_facts.stopped_at.is_some()
        || child_bytes
            .get(6..8)
            .is_none_or(|version| u16::from_be_bytes([version[0], version[1]]) > 52)
        || child_facts.methods.len() as u64 != child_facts.method_count
        || child_facts.methods.len() != 1
        || constructors.len() != 1
        || !child_facts.interfaces.is_empty()
        || child_facts.access_flags & (0x0200 | 0x0400) != 0
        || child_facts.fields.len() as u64 != child_facts.field_count
    {
        return Ok(None);
    }
    let Some(parent_name) = child_facts
        .super_class
        .as_ref()
        .map(|name| name.raw().0.to_vec())
    else {
        return Ok(None);
    };
    if parent_name.as_slice() == b"java/lang/Object" || !spellable_source_name(&parent_name) {
        return Ok(None);
    }
    let capture = match anonymous_val_capture_field(&child_facts) {
        Some(field) => Some(field),
        None if child_facts.fields.is_empty() => None,
        None => return Ok(None),
    };
    let constructor_descriptor = constructors[0].descriptor.raw().0.clone();
    let mixed = match &capture {
        Some((field_name, field_descriptor)) => match prove_anonymous_super_val_capture(
            port,
            &child_definition,
            &child_facts,
            &root_name,
            field_name,
            field_descriptor,
            &constructor_descriptor,
            CaptureReadReceiver::ConstructorThis,
            &mut execution,
            budget,
        ) {
            Ok(mixed) => Some(mixed),
            Err(error) if port.failure_ends_request(&error, budget) => return Err(error),
            Err(_) => return Ok(None),
        },
        None => None,
    };
    let census_capture_descriptor = mixed.as_ref().map_or(
        [b"L".as_slice(), root_name.as_slice(), b";"].concat(),
        |mixed| mixed.field_descriptor.clone(),
    );
    if let Err(error) = prove_anonymous_owner_xrefs(
        port,
        &root.class,
        &child_definition,
        root_method,
        site.head_bci,
        constructor_bci,
        child_name.as_slice(),
        &census_capture_descriptor,
        &constructor_descriptor,
        mixed.as_ref().map(|mixed| &mixed.proof),
        None,
        AnonymousOwnerCensusPath::DirectSuperclassDoubleBrace,
        &mut execution,
        budget,
    ) {
        if port.failure_ends_request(&error, budget) {
            return Err(error);
        }
        return Ok(None);
    }
    charge_item(budget)?;
    let prepared = port.prepare_child_class(
        &child_definition,
        child_read,
        super::ChildClassPreparationOptions {
            include_class_item: true,
            execution,
            diagnostics: Vec::new(),
            retain_asts: true,
        },
        budget,
    );
    let prepared_child = match prepared {
        Ok(prepared) => prepared,
        Err(error) if error_ends_the_request(&error, budget) => return Err(error.into()),
        Err(_) => return Ok(None),
    };
    let child = prepared_child.report;
    let child_asts = prepared_child.method_asts;
    if ends_the_request(&child.execution) {
        let mut diagnostics = child.diagnostics;
        for method in child.methods {
            extend_request_ending_member_diagnostics(method.outcome, &mut diagnostics);
        }
        return Err(port.failure_from_report(child.execution, diagnostics));
    }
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
        return Ok(None);
    }
    let constructor_identity = PhysicalMethodId {
        owner: child_definition.clone(),
        name: JvmBytes(b"<init>".to_vec()),
        descriptor: JvmBytes(constructor_descriptor.clone()),
    };
    let Some((_, constructor_ast, _, _)) = child_asts
        .iter()
        .find(|(member, _, _, _)| member == &constructor_identity)
    else {
        return Ok(None);
    };
    let capture_site = match &mixed {
        Some(mixed) => {
            let [capture_slot] = mixed.partition.capture_parameter_slots.as_slice() else {
                return Ok(None);
            };
            if site.argument_bcis.len() != mixed.partition.super_parameter_slots.len() + 1 {
                return Ok(None);
            }
            let capture_index = site.argument_bcis.len() - 1;
            let Some((local_name, presented)) =
                class_source_allocation_argument_local(root_ast, site.head_bci, capture_index)
            else {
                return Ok(None);
            };
            let analyzed = port.analyze_method_ir(root_method, budget)?;
            if ends_the_request(&analyzed.report().execution) {
                return Err(port.failure_from_report(
                    analyzed.report().execution.clone(),
                    analyzed.report().diagnostics.clone(),
                ));
            }
            if analyzed.report().method != *root_method
                || !matches!(
                    analyzed.report().execution,
                    ExecutionReport::Complete { .. }
                )
            {
                return Ok(None);
            }
            let (Some(root_code), Some(root_ssa)) = (analyzed.ir().code(), analyzed.ir().ssa())
            else {
                return Ok(None);
            };
            if root_code.stopped_at.is_some() {
                return Ok(None);
            }
            let argument_bci = site.argument_bcis[capture_index];
            let Some(argument_instruction) = root_ssa
                .blocks()
                .iter()
                .flat_map(|block| block.instructions())
                .find(|instruction| instruction.bci() == argument_bci)
            else {
                return Ok(None);
            };
            let [read] = argument_instruction.reads() else {
                return Ok(None);
            };
            let (IrSlot::Local(slot), local_value) = read else {
                return Ok(None);
            };
            match (
                root_ssa.value(*local_value).def(),
                local_slot_single_write(root_ssa, *slot),
            ) {
                (Definition::Instruction { bci: write_bci, .. }, Ok(Some(assigned_bci)))
                    if *write_bci == assigned_bci => {}
                (Definition::Entry { .. }, Ok(None)) => {}
                _ => return Ok(None),
            }
            Some(AnonymousSuperCaptureSite {
                argument_bci,
                slot: *capture_slot,
                local_name,
                presented,
            })
        }
        None => None,
    };
    let reads: Vec<_> = match &mixed {
        Some(mixed) => {
            let site = capture_site
                .as_ref()
                .expect("a proved capture carries its allocation-site proof");
            mixed
                .proof
                .reads
                .iter()
                .filter(|read| read.method == constructor_identity)
                .map(|read| CapturedParameterReadInput {
                    method: constructor_identity.clone(),
                    read_bci: read.bci,
                    field_owner: child_facts.this_class.raw().clone(),
                    field_name: mixed.field_name.clone(),
                    field_descriptor: JvmBytes(mixed.field_descriptor.clone()),
                    parameter_slot: site.slot,
                    parameter_name: site.local_name.clone(),
                    parameter_presented: site.presented.clone(),
                    constructor: constructor_identity.clone(),
                    constructor_write_bci: mixed.proof.write_bci,
                })
                .collect()
        }
        None => Vec::new(),
    };
    let Some(instance) = emit_class_source_anonymous_instance_block(
        constructor_ast,
        mixed.as_ref().map(|mixed| mixed.proof.write_bci),
        &reads,
        &capture_site
            .as_ref()
            .map(|site| site.local_name.clone())
            .into_iter()
            .collect::<Vec<_>>(),
        4,
        budget,
    )
    .map_err(|stop| {
        enum_projection_stop_error(
            stop,
            "double-brace allocation projection",
            "anonymous_super_ir_missing",
        )
    })?
    else {
        return Ok(None);
    };
    let forwarded = match &mixed {
        Some(mixed) => mixed.partition.super_parameter_slots.len(),
        None => match descriptor_facts(&constructor_descriptor, DescriptorKind::Method) {
            Ok(facts) => facts.parameters().len(),
            Err(_) => return Ok(None),
        },
    };
    if instance.forwarded_parameters != forwarded {
        return Ok(None);
    }
    let Some(source_type) = source_class_name(&JvmBytes(parent_name.clone())) else {
        return Ok(None);
    };
    let Some(body) = emit_class_source_anonymous_return(
        root_ast,
        site.head_bci,
        &allocation_type,
        &source_type,
        &format!("            {{\n{}            }}\n", instance.text),
        capture_site.as_ref().map(|site| site.argument_bci),
        budget,
    )
    .map_err(|stop| {
        enum_projection_stop_error(
            stop,
            "double-brace allocation projection",
            "anonymous_super_ir_missing",
        )
    })?
    else {
        return Ok(None);
    };
    if body.text.contains(&allocation_type) {
        return Ok(None);
    }
    let Some(index) = root
        .methods
        .iter()
        .position(|method| method.item.identity == *root_method)
    else {
        return Ok(None);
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
            bci: site.head_bci,
        },
        MemberFamilyPhysicalAnchor::MethodPoint {
            method: constructor_identity,
            bci: constructor_bci,
        },
    ];
    let Some(projected) = root.methods[index].projected_statements_method_text(&body, anchors)
    else {
        return Ok(None);
    };
    Ok(Some((index, projected)))
}
