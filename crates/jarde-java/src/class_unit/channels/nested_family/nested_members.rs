//! Nested enum and nested annotation family preparation and source projection channels.

use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::class_constant_pool;
use jarde_reader::error::Result;
use jarde_reader::model::{ExecutionReport, JvmBytes};

use crate::class_unit::channels::enum_unit::prepare_nested_ordinary_enum_projection;
use crate::class_unit::channels::metadata_unit::{MemberDefault, resolve_default};
use crate::class_unit::channels::nested_family::{
    ClassUnitPreparationPort, FamilyRootCandidate, FamilyRootScan, NestedFamilyQueryPort,
    charge_item, child_relation_agrees, scan_nested_annotation_root, scan_nested_enum_root,
};
use crate::class_unit::model::{
    ClassSourceAssemblyContext, ClassSourceMap, NarrowMemberHeaderFacts, NestedAnnotationUnit,
    WrittenRoot,
};
use crate::class_unit::plan::LocalSourceEdit;
use crate::class_unit::source_model::{
    ClassSourceMemberFamily, ClassSourceMemberRelation, ClassSourceNestedEnumFamily,
    ClassSourceNestedEnumProjection, ClassSourceOutcome, ClassSourceReport, ClassSourceTextContext,
    MemberFamilyDerivedKind, MemberFamilyDerivedProjection, MemberFamilyMethodText,
    MemberFamilyPhysicalAnchor, NestedEnumRootEdits, PreparedNestedEnumMember,
    PreparedNestedEnumMemberInput, declared_annotation_default,
    member_family_recovered_method_text_with_declaration,
    member_family_recovered_span_with_declaration, nested_enum_root_local_edits,
    prepared_nested_enum_member, read_class_source_assembly_context, source_text,
    source_text_layout,
};
use crate::class_unit::{
    PreparedNestedEnumGroup, merge_execution, stop_execution, write_nested_annotation,
};
use crate::facts::{JAVA_5_MAJOR, is_standard_classfile_at_least};
use crate::names::{SourceClassNames, source_class_name};
use crate::source_proof::{
    prepare_nested_enum_reference_edits, prove_nested_enum_reference_replacements,
    qualify_nested_annotation_element, qualify_nested_annotation_owner_references,
    render_nested_enum_reference_method,
};

/// Admitted nested-enum node staged until the root publishes one final family. A descendant stays
/// private here; only publication writes it into its physical child report.
pub enum NestedEnumPreparation {
    Absent,
    Refused {
        reason: String,
        child: Option<Box<ClassSourceReport>>,
    },
    Prepared(Box<PreparedNestedEnum>),
}

/// Prepared nested-enum subtree awaiting root projection and publication.
pub struct PreparedNestedEnum {
    pub relation: ClassSourceMemberRelation,
    pub child: Box<ClassSourceReport>,
    pub group: PreparedNestedEnumGroup,
    pub descendant: Option<Box<PreparedNestedEnum>>,
}

/// Admitted nested-annotation relation staged beside its physical child until the root
/// publishes one final family. A projection reason exists only after a real stop or commit.
pub enum NestedAnnotationPreparation {
    Absent,
    Refused {
        reason: String,
        child: Option<Box<ClassSourceReport>>,
    },
    Prepared {
        relation: Box<ClassSourceMemberRelation>,
        child: Box<ClassSourceReport>,
    },
}

/// Publish a prepared nested-enum tree with the root's final projection outcome.
pub fn publish_prepared_nested_enum(
    prepared: Box<PreparedNestedEnum>,
    projection: ClassSourceNestedEnumProjection,
) -> ClassSourceNestedEnumFamily {
    let PreparedNestedEnum {
        relation,
        mut child,
        group: _,
        descendant,
    } = *prepared;
    if let Some(descendant) = descendant {
        child.nested_enum_family = publish_prepared_nested_enum(
            descendant,
            ClassSourceNestedEnumProjection::Refused {
                reason: "nested enum projection has not completed".to_owned(),
            },
        );
    }
    ClassSourceNestedEnumFamily::Prepared {
        relation: Box::new(relation),
        child,
        projection,
    }
}

/// Prepare a nested-enum family (up to `remaining_depth` nesting levels) sequentially.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_nested_enum_family<P: ClassUnitPreparationPort>(
    port: &mut P,
    root_report: &ClassSourceReport,
    nesting: &ClassSourceAssemblyContext,
    remaining_depth: usize,
    budget: &mut Budget,
) -> Result<(NestedEnumPreparation, ExecutionReport)> {
    use ClassSourceMemberRelation as Relation;
    use NestedEnumPreparation as Family;
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    if remaining_depth == 0 || root_report.declaration.is_none() {
        return Ok((Family::Absent, execution));
    }
    let owner = root_report
        .declaration
        .as_ref()
        .expect("checked declaration")
        .item
        .declaration
        .this_class
        .raw()
        .0
        .clone();
    let (child_name, simple_name, access_flags) =
        match scan_nested_enum_root(&owner, nesting, budget)? {
            FamilyRootScan::Absent => return Ok((Family::Absent, execution)),
            FamilyRootScan::Refused(reason) => {
                return Ok((
                    Family::Refused {
                        reason,
                        child: None,
                    },
                    execution,
                ));
            }
            FamilyRootScan::Candidate(candidate) => (
                candidate.child_name,
                candidate.simple_name,
                candidate.access_flags,
            ),
            FamilyRootScan::DeclarationPair(_)
            | FamilyRootScan::StaticMembers(_)
            | FamilyRootScan::StaticMembersWithInstance { .. } => {
                return Ok((Family::Absent, execution));
            }
        };
    const ACC_ENUM: u16 = 0x4000;
    let Some((child_definition, child_read)) =
        port.resolve_dependency_read_raw(None, &child_name, &mut execution, budget)?
    else {
        return Ok((
            Family::Refused {
                reason: "selected environment did not uniquely resolve the nested enum definition"
                    .to_owned(),
                child: None,
            },
            execution,
        ));
    };
    let child_bytes = port.read_bytes(&child_read);
    let child_facts = port.read_facts(&child_read);
    let pool = class_constant_pool(child_bytes, budget)?;
    let shells: Vec<_> = child_facts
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
        match read_class_source_assembly_context(child_bytes, &shells, &pool, budget) {
            Ok(nesting) => nesting,
            Err(error) => {
                merge_execution(&mut execution, stop_execution(&error, budget));
                return Ok((
                    Family::Refused {
                        reason: "nested enum InnerClasses proof stopped".to_owned(),
                        child: None,
                    },
                    execution,
                ));
            }
        };
    let relation_candidate = FamilyRootCandidate {
        child_name: child_name.clone(),
        simple_name: simple_name.clone(),
        access_flags,
    };
    let relation = child_relation_agrees(
        &owner,
        &relation_candidate,
        child_facts,
        &child_nesting,
        &pool,
        budget,
    )?;
    let class_version = child_bytes.get(4..8).map(|version| {
        (
            u16::from_be_bytes([version[0], version[1]]),
            u16::from_be_bytes([version[2], version[3]]),
        )
    });
    let version_ok = class_version
        .is_some_and(|(minor, major)| is_standard_classfile_at_least(major, minor, JAVA_5_MAJOR));
    if !relation || child_facts.access_flags & ACC_ENUM == 0 || !version_ok {
        return Ok((
            Family::Refused {
                reason: "nested enum lacks matching two-sided enum member evidence".to_owned(),
                child: None,
            },
            execution,
        ));
    }
    if let Err(error) = charge_item(budget) {
        merge_execution(&mut execution, stop_execution(&error, budget));
        return Ok((
            Family::Refused {
                reason: "nested enum child report stopped before publication".to_owned(),
                child: None,
            },
            execution,
        ));
    }
    let prepared_child = port.prepare_child_class(
        &child_definition,
        child_read,
        super::ChildClassPreparationOptions {
            include_class_item: true,
            execution: ExecutionReport::Complete {
                usage: budget.usage(),
            },
            diagnostics: Vec::new(),
            retain_asts: false,
        },
        budget,
    )?;
    let mut child = prepared_child.report;
    let child_nesting = prepared_child.nesting;
    let mut child_workspace = prepared_child.workspace;
    // The child's settled enum group (ordinary or constant-body) leaves the child's workspace
    // here and travels on only once the subtree is prepared.
    let prepared = if matches!(child.execution, ExecutionReport::Complete { .. }) {
        child_workspace.nested_enum_group.take()
    } else {
        None
    };
    let Some(prepared) = prepared else {
        let child = Box::new(child);
        return Ok((
            Family::Refused {
                reason: "nested enum child lacks a complete enum group proof".to_owned(),
                child: Some(child),
            },
            execution,
        ));
    };
    let mut descendant = None;
    if remaining_depth > 1 {
        let grandchildren =
            prepare_nested_enum_family(port, &child, &child_nesting, remaining_depth - 1, budget);
        let (grandchildren, descendant_execution) = match grandchildren {
            Ok(prepared) => prepared,
            Err(error) => {
                merge_execution(&mut execution, stop_execution(&error, budget));
                return Ok((
                    Family::Refused {
                        reason: "nested enum descendant proof stopped".to_owned(),
                        child: Some(Box::new(child)),
                    },
                    execution,
                ));
            }
        };
        merge_execution(&mut execution, descendant_execution);
        match grandchildren {
            Family::Absent => {}
            Family::Refused {
                reason,
                child: grandchild,
            } => {
                child.nested_enum_family = ClassSourceNestedEnumFamily::Refused {
                    reason: reason.clone(),
                    child: grandchild,
                };
                return Ok((
                    Family::Refused {
                        reason: format!("nested enum descendant was refused: {reason}"),
                        child: Some(Box::new(child)),
                    },
                    execution,
                ));
            }
            Family::Prepared(node) => descendant = Some(node),
        }
    }
    Ok((
        Family::Prepared(Box::new(PreparedNestedEnum {
            relation: Relation {
                root: root_report.class.clone(),
                child: child_definition,
                simple_name,
                access_flags,
            },
            child: Box::new(child),
            group: prepared,
            descendant,
        })),
        execution,
    ))
}

/// Project a prepared nested-enum tree into local source edits against `root`.
pub fn project_class_source_nested_enum<P: NestedFamilyQueryPort>(
    port: &mut P,
    root: &ClassSourceReport,
    prepared: &PreparedNestedEnum,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<Vec<LocalSourceEdit>, String>> {
    let Some(declaration) = root.declaration.as_ref() else {
        return Ok(Err("nested enum owner has no source declaration".to_owned()));
    };
    let Some(owner_source_name) = source_class_name(declaration.item.declaration.this_class.raw())
    else {
        return Ok(Err(
            "nested enum owner has no exact source class name".to_owned()
        ));
    };
    let mut targets = Vec::new();
    if !collect_nested_enum_targets(prepared, root, &owner_source_name, &mut targets) {
        return Ok(Err(
            "nested enum identity has no exact source spelling".to_owned()
        ));
    }
    let root_methods = match prove_nested_enum_method_texts(
        port,
        root,
        &owner_source_name,
        &targets,
        execution,
        budget,
    )? {
        Ok(methods) => methods,
        Err(reason) => return Ok(Err(reason)),
    };
    let nested =
        match render_nested_enum_at(port, root, &owner_source_name, prepared, execution, budget)? {
            Ok(nested) => nested,
            Err(reason) => return Ok(Err(reason)),
        };
    let declaration = root.declaration.as_ref().unwrap();
    let context = ClassSourceTextContext {
        source_target: root.source_target,
        initializer_field_order: None,
        declared_methods: root.methods.len() as u64,
        member_table: None,
        execution: &root.execution,
        enum_projection: None,
        array_helper_indices: None,
        member_texts: None,
        array_helper_markers: None,
        hidden_fields: None,
    };
    let edits = match nested_enum_root_local_edits(
        declaration,
        &root.fields,
        &root.methods,
        &context,
        &root.text,
        root_methods,
        &nested,
    ) {
        NestedEnumRootEdits::Edits(edits) => edits,
        NestedEnumRootEdits::Unrendered => {
            return Ok(Err(
                "nested enum records could not be rendered atomically".to_owned()
            ));
        }
        NestedEnumRootEdits::OutsideProjection => {
            return Ok(Err(
                "root class has another source projection outside this nested-enum slice"
                    .to_owned(),
            ));
        }
    };
    budget.poll()?;
    let added_output = edits
        .iter()
        .map(|edit| edit.text.len())
        .sum::<usize>()
        .saturating_sub(edits.iter().map(|edit| edit.old.len()).sum::<usize>())
        .try_into()
        .unwrap_or(u64::MAX);
    budget.charge(CountedBudgetDimension::OutputBytes, added_output)?;
    Ok(Ok(edits))
}

struct NestedEnumSourceTarget<'a> {
    binary_name: Vec<u8>,
    source_name: String,
    owner: &'a ClassSourceReport,
    child: &'a ClassSourceReport,
    group: &'a PreparedNestedEnumGroup,
}

fn collect_nested_enum_targets<'a>(
    node: &'a PreparedNestedEnum,
    owner: &'a ClassSourceReport,
    owner_source_name: &str,
    targets: &mut Vec<NestedEnumSourceTarget<'a>>,
) -> bool {
    let Some(binary_name) = node
        .child
        .declaration
        .as_ref()
        .map(|declaration| declaration.item.declaration.this_class.raw().0.clone())
    else {
        return false;
    };
    if source_class_name(&JvmBytes(binary_name.clone())).is_none() {
        return false;
    }
    let source_name = format!("{owner_source_name}.{}", node.relation.simple_name);
    targets.push(NestedEnumSourceTarget {
        binary_name,
        source_name: source_name.clone(),
        owner,
        child: &node.child,
        group: &node.group,
    });
    match &node.descendant {
        Some(descendant) => {
            collect_nested_enum_targets(descendant, &node.child, &source_name, targets)
        }
        None => true,
    }
}

fn render_nested_enum_at<'a, P: NestedFamilyQueryPort>(
    port: &mut P,
    owner: &ClassSourceReport,
    owner_source_name: &str,
    node: &'a PreparedNestedEnum,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<PreparedNestedEnumMember<'a>, String>> {
    use MemberFamilyPhysicalAnchor as Anchor;
    let relation = &node.relation;
    let child = &node.child;
    if !matches!(owner.execution, ExecutionReport::Complete { .. })
        || !matches!(child.execution, ExecutionReport::Complete { .. })
    {
        return Ok(Err(
            "owner or enum physical preparation is incomplete".to_owned()
        ));
    }
    let Some(declaration) = child.declaration.as_ref() else {
        return Ok(Err("nested enum has no source declaration".to_owned()));
    };
    if !declaration.annotation_uses.is_empty() || !declaration.annotation_refusals.is_empty() {
        return Ok(Err(
            "nested enum annotations are outside this slice".to_owned()
        ));
    }
    if let PreparedNestedEnumGroup::Ordinary(ordinary) = &node.group
        && (ordinary.group.constructor_field_index.is_some()
            || ordinary.group.delegating_constructor_method_index.is_some())
    {
        return Ok(Err(
            "nested enum constructor delegation is outside this slice".to_owned(),
        ));
    }
    let descendant = if let Some(descendant) = &node.descendant {
        let child_source_name = format!("{owner_source_name}.{}", relation.simple_name);
        match render_nested_enum_at(
            port,
            child,
            &child_source_name,
            descendant,
            execution,
            budget,
        )? {
            Ok(nested) => Some(Box::new(nested)),
            Err(reason) => return Ok(Err(reason)),
        }
    } else {
        None
    };
    let child_source_name = format!("{owner_source_name}.{}", relation.simple_name);
    let mut descendants = Vec::new();
    if let Some(descendant) = &node.descendant
        && !collect_nested_enum_targets(descendant, child, &child_source_name, &mut descendants)
    {
        return Ok(Err(
            "nested enum descendant has no exact source identity".to_owned()
        ));
    }
    let child_methods = match prove_nested_enum_method_texts(
        port,
        child,
        &child_source_name,
        &descendants,
        execution,
        budget,
    )? {
        Ok(methods) => methods,
        Err(reason) => return Ok(Err(reason)),
    };
    let (enum_projection, constant_indices, initializer_method_index, extra_subclasses) =
        match &node.group {
            PreparedNestedEnumGroup::Ordinary(ordinary) => {
                let group = &ordinary.group;
                let owner_this_class = owner
                    .declaration
                    .as_ref()
                    .map(|owner| owner.item.declaration.this_class.raw().0.as_slice());
                let enum_projection = match prepare_nested_ordinary_enum_projection(
                    owner_this_class,
                    declaration,
                    &child.fields,
                    &child.methods,
                    &ordinary.constructor_signatures,
                    group,
                    budget,
                )? {
                    Ok(projection) => projection,
                    Err(reason) => return Ok(Err(reason)),
                };
                let constant_indices = group
                    .constants
                    .iter()
                    .map(|constant| constant.field_index)
                    .collect::<Vec<_>>();
                (
                    enum_projection,
                    constant_indices,
                    group.initializer_method_index,
                    Vec::new(),
                )
            }
            PreparedNestedEnumGroup::Body(body) => (
                body.projection.clone(),
                body.constant_field_indices.clone(),
                body.initializer_method_index,
                body.subclasses.clone(),
            ),
        };
    let context = ClassSourceTextContext {
        source_target: child.source_target,
        initializer_field_order: None,
        declared_methods: child.methods.len() as u64,
        member_table: None,
        execution: &child.execution,
        enum_projection: Some(&enum_projection),
        array_helper_indices: None,
        member_texts: None,
        array_helper_markers: None,
        hidden_fields: None,
    };
    if source_text(declaration, &child.fields, &child.methods, &context).text != child.text {
        return Ok(Err(
            "nested enum has another physical source projection outside this slice".to_owned(),
        ));
    }
    let Some(initializer) = child
        .methods
        .iter()
        .find(|method| method.item.index == initializer_method_index)
    else {
        return Ok(Err(
            "proved enum initializer method is not retained".to_owned()
        ));
    };
    let constants = constant_indices
        .iter()
        .filter_map(|&field_index| {
            child
                .fields
                .iter()
                .find(|field| field.item.index == field_index)
                .map(|field| field.item.identity.clone())
        })
        .collect::<Vec<_>>();
    if constants.len() != constant_indices.len() {
        return Ok(Err(
            "one or more proved enum constants lack physical fields".to_owned(),
        ));
    }
    let mut anchors = vec![
        Anchor::ClassDefinition {
            definition: relation.root.clone(),
        },
        Anchor::ClassDefinition {
            definition: relation.child.clone(),
        },
        Anchor::EnumConstantGroup {
            definition: relation.child.clone(),
            constants,
            initializer: initializer.item.identity.clone(),
        },
    ];
    for subclass in extra_subclasses {
        anchors.push(Anchor::ClassDefinition {
            definition: subclass,
        });
    }
    Ok(Ok(prepared_nested_enum_member(
        PreparedNestedEnumMemberInput {
            simple_name: &relation.simple_name,
            access_flags: relation.access_flags,
            declaration,
            fields: &child.fields,
            methods: &child.methods,
            projection: enum_projection,
            method_texts: child_methods,
            descendant,
            anchors,
        },
    )))
}

fn prove_nested_enum_method_texts<P: NestedFamilyQueryPort>(
    port: &mut P,
    owner: &ClassSourceReport,
    owner_source_name: &str,
    targets: &[NestedEnumSourceTarget<'_>],
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<Vec<MemberFamilyMethodText>, String>> {
    let own_prefix = format!("{owner_source_name}.");
    let mut projected = Vec::new();
    for method in &owner.methods {
        let ClassSourceOutcome::Recovered {
            report: recovery, ..
        } = &method.outcome
        else {
            continue;
        };
        let (edits, rewritten_declaration) = match prepare_nested_enum_reference_edits(
            &own_prefix,
            targets,
            |target| (&target.binary_name, &target.source_name),
            &method.item.identity,
            method.item.index,
            &method.item.descriptor.raw().0,
            method.declaration.as_ref(),
            &recovery.text,
            recovery.projection_origins(),
            budget,
        )? {
            Ok(Some(prepared)) => prepared,
            Ok(None) => continue,
            Err(reason) => return Ok(Err(reason)),
        };
        let replacements = if !edits.is_empty() {
            let analyzed = match port.analyze_method_ir(&method.item.identity, budget) {
                Ok(analyzed) => analyzed,
                Err(error) => {
                    merge_execution(execution, stop_execution(&error, budget));
                    return Err(error);
                }
            };
            merge_execution(execution, analyzed.report().execution.clone());
            if analyzed.report().method != method.item.identity
                || !matches!(
                    analyzed.report().execution,
                    ExecutionReport::Complete { .. }
                )
            {
                return Ok(Err(
                    "nested enum source reference analysis did not complete".to_owned(),
                ));
            }
            match prove_nested_enum_reference_replacements(
                &own_prefix,
                method.item.index,
                analyzed.ir(),
                edits,
                |target| {
                    (
                        &target.binary_name,
                        &target.source_name,
                        target.child.fields.as_slice(),
                        target.group.constant_field_indices(),
                        &target.owner.class,
                        &target.child.class,
                    )
                },
                |field| (&field.item.identity, field.item.index),
            ) {
                Ok(replacements) => replacements,
                Err(reason) => return Ok(Err(reason)),
            }
        } else {
            Vec::new()
        };
        let (text, derived) = match render_nested_enum_reference_method(
            recovery,
            replacements,
            rewritten_declaration.as_deref(),
            |rewritten, declaration, start, end| {
                member_family_recovered_span_with_declaration(
                    method,
                    rewritten,
                    declaration,
                    start,
                    end,
                )
            },
            |start, end, bci, field_anchor, owner_definition, child_definition| {
                let mut anchors = vec![MemberFamilyPhysicalAnchor::MethodPoint {
                    method: method.item.identity.clone(),
                    bci,
                }];
                if let Some((field, index)) = field_anchor {
                    anchors.push(MemberFamilyPhysicalAnchor::Field {
                        field: field.clone(),
                        index,
                    });
                }
                anchors.push(MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: owner_definition.clone(),
                });
                anchors.push(MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: child_definition.clone(),
                });
                MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::NestedEnumTypeReference,
                    start,
                    end,
                    anchors,
                }
            },
            |rewritten, declaration| {
                member_family_recovered_method_text_with_declaration(method, rewritten, declaration)
            },
        )? {
            Ok(rendered) => rendered,
            Err(reason) => return Ok(Err(reason)),
        };
        projected.push(MemberFamilyMethodText {
            index: method.item.index,
            text,
            derived,
        });
    }
    Ok(Ok(projected))
}

/// Prepare a nested-annotation family sequentially.
pub(crate) fn prepare_nested_annotation_family<P: ClassUnitPreparationPort>(
    port: &mut P,
    root_report: &ClassSourceReport,
    nesting: &ClassSourceAssemblyContext,
    budget: &mut Budget,
) -> Result<(NestedAnnotationPreparation, ExecutionReport)> {
    use ClassSourceMemberRelation as Relation;
    use NestedAnnotationPreparation as Family;
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let Some(root_declaration) = root_report.declaration.as_ref() else {
        return Ok((Family::Absent, execution));
    };
    let owner = root_declaration.item.declaration.this_class.raw().0.clone();
    let (child_name, simple_name, access_flags) =
        match scan_nested_annotation_root(&owner, nesting, budget)? {
            FamilyRootScan::Absent => return Ok((Family::Absent, execution)),
            FamilyRootScan::Refused(reason) => {
                return Ok((
                    Family::Refused {
                        reason,
                        child: None,
                    },
                    execution,
                ));
            }
            FamilyRootScan::Candidate(candidate) => (
                candidate.child_name,
                candidate.simple_name,
                candidate.access_flags,
            ),
            FamilyRootScan::DeclarationPair(_)
            | FamilyRootScan::StaticMembers(_)
            | FamilyRootScan::StaticMembersWithInstance { .. } => {
                return Ok((Family::Absent, execution));
            }
        };
    let Some((child_definition, child_read)) =
        port.resolve_dependency_read_raw(None, &child_name, &mut execution, budget)?
    else {
        return Ok((
            Family::Refused {
                reason:
                    "selected environment did not uniquely resolve the nested annotation definition"
                        .to_owned(),
                child: None,
            },
            execution,
        ));
    };
    let annotation_bytes = port.read_bytes(&child_read).to_vec();
    let annotation_facts = port.read_facts(&child_read).clone();
    if let Err(error) = charge_item(budget) {
        merge_execution(&mut execution, stop_execution(&error, budget));
        return Ok((
            Family::Refused {
                reason: "nested annotation child report stopped before publication".to_owned(),
                child: None,
            },
            execution,
        ));
    }
    let child = port
        .prepare_child_class(
            &child_definition,
            child_read,
            super::ChildClassPreparationOptions {
                include_class_item: true,
                execution: ExecutionReport::Complete {
                    usage: budget.usage(),
                },
                diagnostics: Vec::new(),
                retain_asts: false,
            },
            budget,
        )?
        .report;
    let pool = class_constant_pool(&annotation_bytes, budget)?;
    let shells = annotation_facts
        .attributes
        .iter()
        .filter(|attribute| {
            matches!(
                attribute.name.raw().0.as_slice(),
                b"InnerClasses" | b"EnclosingMethod"
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    let child_nesting =
        match read_class_source_assembly_context(&annotation_bytes, &shells, &pool, budget) {
            Ok(nesting) => nesting,
            Err(error) => {
                merge_execution(&mut execution, stop_execution(&error, budget));
                return Ok((
                    Family::Refused {
                        reason: "nested annotation InnerClasses proof stopped".to_owned(),
                        child: Some(Box::new(child)),
                    },
                    execution,
                ));
            }
        };
    let candidate = FamilyRootCandidate {
        child_name: child_name.clone(),
        simple_name: simple_name.clone(),
        access_flags,
    };
    let relation_agrees = child_relation_agrees(
        &owner,
        &candidate,
        &annotation_facts,
        &child_nesting,
        &pool,
        budget,
    )?;
    let version = annotation_bytes.get(4..8).map(|bytes| {
        (
            u16::from_be_bytes([bytes[0], bytes[1]]),
            u16::from_be_bytes([bytes[2], bytes[3]]),
        )
    });
    const ACC_INTERFACE: u16 = 0x0200;
    const ACC_ABSTRACT: u16 = 0x0400;
    const ACC_ANNOTATION: u16 = 0x2000;
    const ACC_ENUM: u16 = 0x4000;
    let flags = annotation_facts.access_flags;
    if !relation_agrees
        || version != Some((0, 52))
        || flags & (ACC_ANNOTATION | ACC_INTERFACE | ACC_ABSTRACT)
            != (ACC_ANNOTATION | ACC_INTERFACE | ACC_ABSTRACT)
        || flags & ACC_ENUM != 0
        || annotation_facts.stopped_at.is_some()
        || !annotation_facts.fields.is_empty()
        || annotation_facts.methods.len() != 1
    {
        return Ok((
            Family::Refused {
                reason: "nested annotation lacks matching Java 8 kind, complete member tables, or two-sided member evidence".to_owned(),
                child: Some(Box::new(child)),
            },
            execution,
        ));
    }
    let header = &annotation_facts.methods[0];
    if header.name.raw().0 != b"value"
        || header.descriptor.raw().0 != b"()F"
        || header.access_flags & (0x0001 | ACC_ABSTRACT) != (0x0001 | ACC_ABSTRACT)
        || header.access_flags & !(0x0001 | ACC_ABSTRACT) != 0
    {
        return Ok((
            Family::Refused {
                reason: "nested annotation element is outside the public float value() slice"
                    .to_owned(),
                child: Some(Box::new(child)),
            },
            execution,
        ));
    }
    let default_shell_count = header
        .attributes
        .iter()
        .filter(|attribute| attribute.name.raw().0 == b"AnnotationDefault")
        .count();
    let default = if default_shell_count == 1 {
        match declared_annotation_default(&annotation_bytes, header, &pool, budget).and_then(
            |value| {
                value
                    .as_ref()
                    .map(|value| {
                        resolve_default(
                            value,
                            &pool,
                            SourceClassNames {
                                current_class: Some(&annotation_facts.this_class.raw().0),
                                inner_classes: &child_nesting.resolved_inner_classes,
                            },
                        )
                    })
                    .transpose()
            },
        ) {
            Ok(default) => default,
            Err(error) => {
                merge_execution(&mut execution, stop_execution(&error, budget));
                return Ok((
                    Family::Refused {
                        reason: format!(
                            "nested annotation default read stopped or failed: {error}"
                        ),
                        child: Some(Box::new(child)),
                    },
                    execution,
                ));
            }
        }
    } else {
        None
    };
    if !matches!(default, Some(MemberDefault::Float(_))) {
        return Ok((
            Family::Refused {
                reason: "nested annotation element lacks one completely readable and spellable AnnotationDefault".to_owned(),
                child: Some(Box::new(child)),
            },
            execution,
        ));
    }
    let child_is_complete = matches!(child.execution, ExecutionReport::Complete { .. })
        && child.fields.is_empty()
        && child.methods.len() == 1
        && child.methods[0].item.name.raw().0 == b"value"
        && child.methods[0].item.descriptor.raw().0 == b"()F"
        && child.methods[0]
            .declaration
            .as_ref()
            .is_some_and(|declaration| declaration.contains(" default "))
        && child.methods[0].markers.len() == 1
        && matches!(child.methods[0].outcome, ClassSourceOutcome::NoBody)
        && child.declaration.as_ref().is_some_and(|declaration| {
            declaration.annotation_uses.is_empty()
                && declaration.annotation_refusals.is_empty()
                && declaration.generic_signature.is_none()
                && declaration.generic_refusal.is_none()
        });
    if !child_is_complete {
        return Ok((
            Family::Refused {
                reason:
                    "nested annotation physical element records are incomplete or not reproducible"
                        .to_owned(),
                child: Some(Box::new(child)),
            },
            execution,
        ));
    }
    Ok((
        Family::Prepared {
            relation: Box::new(Relation {
                root: root_report.class.clone(),
                child: child_definition,
                simple_name,
                access_flags,
            }),
            child: Box::new(child),
        },
        execution,
    ))
}

/// Project a prepared nested annotation into a local insertion buffer against `root`.
pub fn project_class_source_nested_annotation(
    root: &ClassSourceReport,
    relation: &ClassSourceMemberRelation,
    child: &ClassSourceReport,
    budget: &mut Budget,
) -> Result<std::result::Result<WrittenRoot, String>> {
    if !matches!(root.member_family, ClassSourceMemberFamily::Absent)
        || !matches!(root.nested_enum_family, ClassSourceNestedEnumFamily::Absent)
    {
        return Ok(Err(
            "another class-family projection is present outside this annotation slice".to_owned(),
        ));
    }
    if !matches!(root.execution, ExecutionReport::Complete { .. })
        || !matches!(child.execution, ExecutionReport::Complete { .. })
    {
        return Ok(Err(
            "owner or annotation physical preparation is incomplete".to_owned(),
        ));
    }
    let Some(root_declaration) = root.declaration.as_ref() else {
        return Ok(Err(
            "nested annotation owner has no source declaration".to_owned()
        ));
    };
    let Some(child_declaration) = child.declaration.as_ref() else {
        return Ok(Err("nested annotation has no source declaration".to_owned()));
    };
    let method =
        match qualify_nested_annotation_element(child.fields.len(), &child.methods, |method| {
            (
                method.item.name.raw(),
                method.item.descriptor.raw(),
                method.declaration.as_deref(),
                matches!(method.outcome, ClassSourceOutcome::NoBody),
                method.markers.as_slice(),
            )
        }) {
            Ok(method) => method,
            Err(reason) => return Ok(Err(reason)),
        };
    let child_context = ClassSourceTextContext {
        source_target: child.source_target,
        initializer_field_order: None,
        declared_methods: child.methods.len() as u64,
        member_table: None,
        execution: &child.execution,
        enum_projection: None,
        array_helper_indices: None,
        member_texts: None,
        array_helper_markers: None,
        hidden_fields: None,
    };
    if source_text(
        child_declaration,
        &child.fields,
        &child.methods,
        &child_context,
    )
    .text
        != child.text
    {
        return Ok(Err(
            "nested annotation child writer cannot reproduce its physical report".to_owned(),
        ));
    }
    if let Err(reason) = qualify_nested_annotation_owner_references(
        child_declaration.item.declaration.this_class.raw(),
        root.fields
            .iter()
            .filter_map(|field| field.declaration.as_deref())
            .chain(root.methods.iter().flat_map(|method| {
                [method.declaration.as_deref(), Some(method.text.as_str())]
                    .into_iter()
                    .flatten()
            })),
    ) {
        return Ok(Err(reason));
    }
    let context = ClassSourceTextContext {
        source_target: root.source_target,
        initializer_field_order: None,
        declared_methods: root.methods.len() as u64,
        member_table: None,
        execution: &root.execution,
        enum_projection: None,
        array_helper_indices: None,
        member_texts: None,
        array_helper_markers: None,
        hidden_fields: None,
    };
    let (replay, group, body) =
        source_text_layout(root_declaration, &root.fields, &root.methods, &context);
    if replay != root.text {
        return Ok(Err(
            "owner has another source projection outside this annotation slice".to_owned(),
        ));
    }
    let declaration = &child_declaration.item.declaration;
    let unit = NestedAnnotationUnit {
        simple_name: &relation.simple_name,
        access_flags: relation.access_flags,
        header_facts: NarrowMemberHeaderFacts {
            this_class: &declaration.this_class,
            flags: declaration.access_flags,
            super_class: declaration.super_class.as_ref(),
            interfaces: &declaration.interfaces,
        },
        method_text: &method.text,
        owner: &relation.root,
        child: &relation.child,
    };
    let has_body_item = body
        .as_ref()
        .is_some_and(|body| !body.fields.is_empty() || !body.methods.is_empty());
    let Some(written) = write_nested_annotation(&unit, has_body_item) else {
        return Ok(Err(
            "nested annotation header has no faithful source name".to_owned()
        ));
    };
    budget.poll()?;
    let (local_text, local_derived) = if body.is_some() {
        written
    } else {
        (String::new(), Vec::new())
    };
    let map = ClassSourceMap::bind(&local_text, local_derived)
        .expect("nested annotation records are UTF-8 spans of the local text");
    budget.charge(
        CountedBudgetDimension::OutputBytes,
        u64::try_from(local_text.len()).unwrap_or(u64::MAX),
    )?;
    let at = group.start;
    let written_bytes = u64::try_from(local_text.len()).unwrap_or(u64::MAX);
    Ok(Ok(WrittenRoot {
        text: local_text,
        header_range: 0..0,
        nested_group: at..at,
        map,
        written_bytes,
    }))
}

#[cfg(test)]
mod tests {
    use crate::source_proof::java_code_name_spans;

    #[test]
    fn candidate_spans_skip_literals_and_comments_for_later_physical_proof() {
        let source = r#"class C { String text = "dt13.NestedShape$Major"; // dt13.NestedShape$Major
/* dt13.NestedShape$Major */ Object value = dt13.NestedShape$Major.FIRST; }"#;
        let spans = java_code_name_spans(source, "dt13.NestedShape$Major").unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!(&source[spans[0].0..spans[0].1], "dt13.NestedShape$Major");
        let source = "𐐀Root$Node$Part.FIRST; 𐐀𐐀Root$Node$Part; 𐐀Root$Node$Part𐐀;";
        let spans = java_code_name_spans(source, "𐐀Root$Node$Part").unwrap();
        assert_eq!(spans, vec![(0, "𐐀Root$Node$Part".len())]);
        assert!(
            java_code_name_spans(source, "𐐀Root$Node")
                .unwrap()
                .is_empty()
        );
    }
}
