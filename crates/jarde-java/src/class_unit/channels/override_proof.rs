//! Direct `@Override` annotation proof and post-assembly placement channel.
//!
//! Adds source-only `@Override` hints after the physical class and all other source projections
//! have settled. The selected direct superclass and both complete method tables, rather than a
//! name collision, authorize each annotation.

use std::collections::HashMap;
use std::ops::Range;

use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::ClassMemberFacts;
use jarde_reader::error::Result;
use jarde_reader::model::{ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId};

use crate::class_unit::merge_execution;
use crate::class_unit::plan::{
    CandidatePlan, ClassModificationPlan, CommittedCandidate, CompositionContract, Conflict,
    DIRECT_OVERRIDE_ANNOTATION, Declaration, Edit, Placement, ProjectionKind, RelatedUses, Slot,
    bind_report_class_map, method_signature_origin, record_post_commit_conflict,
};
use crate::class_unit::source_model::{
    ClassSourceAnonymousInterfaceProjection, ClassSourceDirectOverrideProof,
    ClassSourceMemberFamily, ClassSourceNestedAnnotationFamily, ClassSourceNestedEnumFamily,
    ClassSourceReport, replayed_method_declaration_ranges,
};

pub fn package_bytes(name: &[u8]) -> &[u8] {
    name.iter()
        .rposition(|byte| *byte == b'/')
        .map_or(b"", |index| &name[..index])
}

/// Add source-only `@Override` hints after the physical class and all other source projections
/// have settled. The selected parent and both complete method tables authorize each annotation.
pub fn project_direct_override_annotations<FChild, FParent, FCommit>(
    report: &mut ClassSourceReport,
    plan: &mut ClassModificationPlan,
    mut read_child: FChild,
    mut resolve_parent: FParent,
    mut commit_post: FCommit,
    budget: &mut Budget,
) -> Result<()>
where
    FChild: FnMut(&PhysicalDefinitionId, &mut Budget) -> Result<Option<ClassMemberFacts>>,
    FParent: FnMut(
        &[u8],
        &mut ExecutionReport,
        &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, ClassMemberFacts)>>,
    FCommit: FnMut(
        &mut ClassModificationPlan,
        CandidatePlan<()>,
    ) -> std::result::Result<CommittedCandidate<()>, Box<Conflict>>,
{
    let Some(declaration) = &report.declaration else {
        return Ok(());
    };
    if !matches!(report.member_family, ClassSourceMemberFamily::Absent)
        || !matches!(
            report.nested_enum_family,
            ClassSourceNestedEnumFamily::Absent
        )
        || !matches!(
            report.nested_annotation_family,
            ClassSourceNestedAnnotationFamily::Absent
        )
        || !matches!(
            report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Absent
        )
        || declaration.item.member_table.is_some()
        || !crate::declaration::direct_override_child_class_flags_supported(
            declaration.item.declaration.access_flags,
        )
    {
        return Ok(());
    }
    let child_name = declaration.item.declaration.this_class.raw().0.clone();
    let Some(parent_name) = declaration
        .item
        .declaration
        .super_class
        .as_ref()
        .map(|name| name.raw().0.clone())
    else {
        return Ok(());
    };
    if parent_name == b"java/lang/Object"
        || package_bytes(&child_name) != package_bytes(&parent_name)
    {
        return Ok(());
    }
    let Some(child) = read_child(&report.class, budget)? else {
        return Ok(());
    };
    if child.stopped_at.is_some()
        || child.method_count != child.methods.len() as u64
        || child.this_class.raw().0 != child_name
        || !crate::declaration::direct_override_scope_supported(&child.attributes)
        || report.methods.len() != child.methods.len()
    {
        return Ok(());
    }
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let selected = resolve_parent(&parent_name, &mut execution, budget)?;
    merge_execution(&mut report.execution, execution.clone());
    if !matches!(execution, ExecutionReport::Complete { .. }) {
        return Ok(());
    }
    let Some((parent_definition, parent)) = selected else {
        return Ok(());
    };
    if parent_definition == report.class
        || parent_definition
            .entry()
            .zip(report.class.entry())
            .is_none_or(|(a, b)| a.origin != b.origin)
        || parent.stopped_at.is_some()
        || parent.method_count != parent.methods.len() as u64
        || parent.this_class.raw().0 != parent_name
        || !crate::declaration::direct_override_parent_class_supported(
            parent.access_flags,
            &parent.attributes,
        )
    {
        return Ok(());
    }
    let mut staged = Vec::new();
    let mut replayed_ranges: Option<Option<HashMap<u64, Range<usize>>>> = None;
    for (index, method) in report.methods.iter().enumerate() {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let Some(child_member) = child.methods.get(index) else {
            continue;
        };
        let name = &method.item.identity.name.0;
        let descriptor = &method.item.identity.descriptor.0;
        if method.item.index != u64::try_from(index).unwrap_or(u64::MAX)
            || child_member.name.raw().0 != *name
            || child_member.descriptor.raw().0 != *descriptor
            || child_member.access_flags != method.item.access_flags
            || !crate::declaration::direct_override_child_method_supported(
                child_member,
                method.declaration.is_some(),
                &method.annotations.uses,
                &method.text,
            )
        {
            continue;
        }
        let matches: Vec<_> = parent
            .methods
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                candidate.name.raw().0 == *name && candidate.descriptor.raw().0 == *descriptor
            })
            .collect();
        budget.charge(
            CountedBudgetDimension::AnalysisSteps,
            u64::try_from(parent.methods.len())
                .unwrap_or(u64::MAX)
                .saturating_add(u64::try_from(child.methods.len()).unwrap_or(u64::MAX)),
        )?;
        if matches.len() != 1
            || child
                .methods
                .iter()
                .filter(|candidate| {
                    candidate.name.raw().0 == *name && candidate.descriptor.raw().0 == *descriptor
                })
                .count()
                != 1
        {
            continue;
        }
        let (_, parent_member) = matches[0];
        if !crate::declaration::direct_override_parent_method_supported(child_member, parent_member)
        {
            continue;
        }
        let Some(range) = replayed_ranges
            .get_or_insert_with(|| replayed_method_declaration_ranges(report))
            .as_ref()
            .and_then(|ranges| ranges.get(&method.item.index))
            .cloned()
        else {
            continue;
        };
        if range.len() != method.text.len()
            || report.text.get(range.clone()) != Some(method.text.as_str())
        {
            continue;
        }
        staged.push((
            range.start,
            ClassSourceDirectOverrideProof {
                child: method.item.identity.clone(),
                parent: PhysicalMethodId {
                    owner: parent_definition.clone(),
                    name: JvmBytes(name.clone()),
                    descriptor: JvmBytes(descriptor.clone()),
                },
            },
        ));
    }
    if staged.is_empty() {
        return Ok(());
    }
    // The batch is charged before the hides below drop their slots, as it always was: every
    // staged proof cost the same one annotation.
    budget.charge(
        CountedBudgetDimension::OutputBytes,
        u64::try_from(staged.len())
            .unwrap_or(u64::MAX)
            .saturating_mul(DIRECT_OVERRIDE_ANNOTATION.len() as u64),
    )?;
    staged.sort_by_key(|(offset, _)| *offset);
    // The group is one atomic claim: the offsets are the insertion points in the report text's
    // own coordinates and the plan inserts the annotation at each of them, so nothing here
    // composes text.
    let mut offsets = Vec::new();
    let mut edits = Vec::new();
    let mut proofs = Vec::new();
    for (offset, proof) in staged {
        let Some(method) = report
            .methods
            .iter()
            .find(|method| method.item.identity == proof.child)
        else {
            continue;
        };
        if plan.declaration_hidden(&proof.child) {
            continue;
        }
        offsets.push(offset);
        edits.push(Edit::Write {
            slot: Slot::MethodDeclaration {
                id: proof.child.clone(),
                index: method.item.index,
            },
            payload: (),
            compose: Some(CompositionContract::OverrideAnnotationPrepend),
            origins: vec![method_signature_origin(&proof.child)],
        });
        proofs.push(proof);
    }
    if edits.is_empty() {
        return Ok(());
    }
    let base = plan.ensure_text_bound(&report.text);
    // The offsets were read from the report's text, so they name the ledger's bytes only while
    // the ledger holds exactly that text: a text another channel already replaced keeps its
    // presentation, as the method replacement does.
    if plan.text() != Some(report.text.as_str()) {
        return Ok(());
    }
    let primary = match &edits[0] {
        Edit::Write { slot, .. } => slot.owner_declaration(),
        Edit::Hide { target, .. } => target.clone(),
        Edit::Marker { .. } => Declaration::Class(report.class.clone()),
    };
    let committed = match commit_post(
        plan,
        CandidatePlan {
            channel: ProjectionKind::DirectOverride,
            primary,
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits,
            placement: Placement::OverrideAnnotations { base, offsets },
            require_closed_uses: false,
        },
    ) {
        Ok(committed) => committed,
        Err(conflict) => {
            record_post_commit_conflict(plan, report, &conflict, budget);
            return Ok(());
        }
    };
    report.text = committed
        .new_text
        .expect("an insertion placement produces text");
    bind_report_class_map(report, plan);
    report.direct_override_proofs = proofs;
    Ok(())
}
