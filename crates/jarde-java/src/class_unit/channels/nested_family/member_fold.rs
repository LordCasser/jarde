//! Static and instance member-class family preparation, call proof, and source-folding channels.

use jarde_jvm::ir::{NoBodyKind, Quality};
use jarde_jvm::method_ir::MethodIrAnalysis;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    AttributeShell, ClassMemberFacts, CpEntryFacts, CpEntryKind, attribute_facts,
    class_constant_pool, cp_class_name, cp_entry,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ExecutionReport, JvmBytes, MemberBodyEvidence, PhysicalDefinitionId, PhysicalMethodId,
};
use jarde_reader::signature::{
    ClassType, ClassTypeSegment, SignatureType, TypeArgument, TypeParameterErasure,
    parse_class_signature, parse_field_signature, parse_method_signature,
    prove_class_signature_erasure, prove_field_signature_erasure_with_class_scope,
    prove_method_signature_erasure_with_class_scope,
};

use crate::class_unit::channels::generic_decl::supported_generic_member_family_header;
use crate::class_unit::channels::nested_family::{
    AccessBridgeProof, ClassUnitPreparationPort, FamilyRootCandidate, NestedFamilyQueryPort,
    StaticMemberTarget, charge_item, child_relation_agrees, nested_record_nest_closure_agrees,
    prove_family_call_site, prove_fold_access_bridges, prove_fold_external_use_census,
    prove_instance_capture, prove_member_capture, prove_member_family_external_use_closure,
    prove_outer_super_bridge, publish_diagnostics, recover_selected_unbound, recovery_facts,
};
use crate::class_unit::channels::record_unit::RecordCanonicalConstructor;
use crate::class_unit::channels::sealed_unit::{
    ProvedSealedBase, ProvedSealedChild, write_proved_sealed_declaration,
};
use crate::class_unit::channels::synthetic_hide::{
    OuterSuperBridgeClosureInput, OuterSuperSourceBindingInput,
    prove_outer_super_bridge_use_closure, prove_outer_super_source_binding,
};
use crate::class_unit::model::{
    ClassSourceAssemblyContext, FoldedRecordUnit, RootNestedDeclarations,
};
use crate::class_unit::plan::PairedSpan;
use crate::class_unit::source_model::{
    ClassSignatureOwnerContext, ClassSourceMemberCalls, ClassSourceMemberCapture,
    ClassSourceMemberChild, ClassSourceMemberFamily, ClassSourceMemberProjection,
    ClassSourceMemberRelation, ClassSourceMethod, ClassSourceOutcome, ClassSourceReport,
    ClassSourceTextContext, GenericStaticMemberText, HiddenFoldMethod, InstanceMemberElision,
    MemberCallRefusal, MemberCaptureProof, MemberFamilyDerivedKind, MemberFamilyDerivedProjection,
    MemberFamilyMethodText, MemberFamilyPhysicalAnchor, MemberFamilySignatureInput,
    MemberFamilyTextProjection, NarrowMemberSource, NestedRetainedTexts, PreparedFoldedMember,
    PreparedFoldedMemberInput, RecordedRootBody, RecordedRootSnapshot, RootClassMembers,
    StaticMemberCallProof, declaration_pair_source_insertion, declared_member_attributes,
    field_member_text, initializer_field_order_from_proof, member_family_recovered_method_text,
    member_family_recovered_method_text_with_declaration, member_family_recovered_span,
    member_family_recovered_span_with_declaration, member_family_source_text,
    member_fold_writer_spans, prepared_folded_member, project_member_family_generic_signature,
    read_class_source_assembly_context, source_text, source_text_layout,
    source_text_with_nested_declarations,
};
use crate::class_unit::{
    ClassGenericHeader, GenericMethodBodyProofs, GenericReturnCandidates,
    GenericSignatureDispositions, definition_provenance, merge_execution, stop_diagnostic,
    stop_execution,
};
use crate::declaration::{member_capture_constructor_text, method_declaration_return_type_span};
use crate::evidence::RecoveryEvidenceRequest;
use crate::names::source_class_name;
use crate::port::ClassScopeCensusPort;
use crate::report::{
    CapturedOuterReadInput, MemberInnerTargetInput, OuterSuperCallInput, RecoveryContent,
    RecoveryReport, RecoveryRequest, StaticMemberTargetInput,
};
use crate::source_proof::{
    OuterSuperSourceReads, append_static_fold_declaration_edits,
    family_recovery_token_span as source_proof_family_recovery_token_span, indent,
    member_family_root_source_name, member_fold_bridge_owner, prepare_member_fold_targets,
    prepare_static_fold_method_edits, project_static_fold_field, prove_static_fold_body_references,
    qualify_member_fold_recovery, qualify_member_fold_sources, render_static_fold_method,
    scan_static_fold_body_references, source_type_path_segment, static_fold_body_source,
    static_fold_declaration_descriptor_names,
};

/// One member the fold declares inside the root's own source unit: the physical child beside the
/// two spellings its pool name takes in a recovered text.
pub struct StaticFoldTarget<'a> {
    pub binary: Vec<u8>,
    pub pool_dotted: String,
    pub dotted: String,
    pub simple: String,
    pub relation: &'a ClassSourceMemberRelation,
}

/// The rewritten member texts of one physical class in the fold: staged field declarations and
/// staged method texts, both indexed by the physical member's own table position.
pub struct StaticFoldOwnerTexts {
    pub fields: Vec<MemberFamilyMethodText>,
    pub methods: Vec<MemberFamilyMethodText>,
}

/// One proved non-static member child a fold renders beside its static siblings, with the
/// recovery feeds its synthetic capture authorizes inside the fold's own text.
#[derive(Clone)]
pub struct InstanceFoldPlan {
    pub relation: ClassSourceMemberRelation,
    pub capture: MemberCaptureProof,
    pub target: MemberInnerTargetInput,
    pub reads: Vec<CapturedOuterReadInput>,
}

/// The joint member fold: physically prepared static children, proved instance children, and
/// the access bridges the family proved — one projection renders every nested declaration.
#[derive(Clone)]
pub struct MemberFoldPlan {
    /// Every folded child in the root's own `InnerClasses` row order.
    pub members: Vec<ClassSourceMemberChild>,
    pub instances: Vec<InstanceFoldPlan>,
    pub bridges: Vec<AccessBridgeProof>,
    /// Every constructor invocation of an instance child the census proved, in family methods.
    pub constructor_sites: Vec<(PhysicalMethodId, u32)>,
}

/// Prove one non-static member class's synthetic outer-receiver capture field and constructor.
pub fn prove_class_source_member_capture<P: NestedFamilyQueryPort>(
    port: &mut P,
    child_definition: &PhysicalDefinitionId,
    root_name: &[u8],
    child: &ClassMemberFacts,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> std::result::Result<ClassSourceMemberCapture, P::Failure> {
    use ClassSourceMemberCapture as Capture;
    match prove_member_capture(child_definition, root_name, child, budget, |id, budget| {
        port.analyze_capture_method_ir(id, execution, budget)
    })? {
        Ok(proof) => Ok(Capture::Proved {
            proof: Box::new(proof),
        }),
        Err(reason) => Ok(Capture::Refused { reason }),
    }
}

/// Whether `child` matches the narrow declaration-only abstract static member slice.
pub fn static_declaration_only_shape(
    candidate: &FamilyRootCandidate,
    facts: &ClassMemberFacts,
    child: &ClassSourceReport,
) -> bool {
    if candidate.access_flags != 0x0409
        || facts.access_flags != 0x0421
        || !facts.fields.is_empty()
        || facts.methods.len() != 2
        || child.declaration.as_ref().is_none_or(|declaration| {
            !declaration.annotation_uses.is_empty()
                || !declaration.annotation_refusals.is_empty()
                || declaration.generic_signature.is_some()
                || declaration.generic_refusal.is_some()
                || !declaration.item.declaration.interfaces.is_empty()
        })
    {
        return false;
    }
    let mut constructor = false;
    let mut abstract_method = false;
    for method in &facts.methods {
        if method.name.raw().0 == b"<init>" {
            constructor = method.descriptor.raw().0 == b"()V"
                && method.access_flags == 0x0001
                && method.attributes.len() == 1
                && method.attributes[0].name.raw().0 == b"Code";
        } else {
            abstract_method = method.access_flags == 0x0401 && method.attributes.is_empty();
        }
    }
    constructor
        && abstract_method
        && child.methods.iter().any(|method| {
            method.item.name.raw().0 != b"<init>"
                && method.no_body_kind == Some(NoBodyKind::Abstract)
                && matches!(method.outcome, ClassSourceOutcome::NoBody)
                && method.declaration.is_some()
                && method.markers.len() == 1
        })
}

/// Whether `child` matches the narrow generic static member slice.
pub fn generic_static_member_shape(
    candidate: &FamilyRootCandidate,
    facts: &ClassMemberFacts,
    child: &ClassSourceReport,
) -> bool {
    candidate.access_flags == 0x0409
        && facts.access_flags == 0x0421
        && facts.fields.len() == 1
        && facts.methods.len() == 3
        && child.fields.len() == 1
        && child.methods.len() == 3
        && facts
            .attributes
            .iter()
            .filter(|attribute| attribute.name.raw().0 == b"Signature")
            .count()
            == 1
}

/// Whether `child` matches the narrow declaration-only nested interface slice.
pub fn interface_declaration_only_shape(
    candidate: &FamilyRootCandidate,
    facts: &ClassMemberFacts,
    child: &ClassSourceReport,
) -> bool {
    candidate.access_flags == 0x0609
        && facts.access_flags == 0x0601
        && facts.fields.is_empty()
        && facts.methods.len() == 2
        && child.fields.is_empty()
        && child.methods.len() == facts.methods.len()
        && facts
            .attributes
            .iter()
            .all(|attribute| attribute.name.raw().0 != b"Signature")
        && child.declaration.as_ref().is_some_and(|declaration| {
            declaration.annotation_uses.is_empty()
                && declaration.annotation_refusals.is_empty()
                && declaration.generic_signature.is_none()
                && declaration.generic_refusal.is_none()
                && declaration.item.declaration.interfaces.is_empty()
        })
        && facts
            .methods
            .iter()
            .zip(&child.methods)
            .all(|(fact, method)| {
                fact.name.raw().0 != b"<init>"
                    && fact.name.raw().0 != b"<clinit>"
                    && fact.access_flags == 0x0401
                    && fact.attributes.is_empty()
                    && method.item.name.raw().0 == fact.name.raw().0
                    && method.item.descriptor.raw().0 == fact.descriptor.raw().0
                    && method.no_body_kind == Some(NoBodyKind::Abstract)
                    && matches!(method.outcome, ClassSourceOutcome::NoBody)
                    && method
                        .declaration
                        .as_ref()
                        .is_some_and(|text| text.ends_with(')'))
                    && method.markers.len() == 1
            })
}

/// Prove same-run static-member construction calls across root and child methods.
pub fn prove_class_source_static_calls(
    root_methods: &[ClassSourceMethod],
    child_methods: &[ClassSourceMethod],
    root_generic_returns: &GenericReturnCandidates,
    child_generic_returns: &GenericReturnCandidates,
    target: &StaticMemberTarget,
    budget: &mut Budget,
) -> Result<ClassSourceMemberCalls> {
    prove_class_source_static_calls_inner(
        root_methods,
        child_methods,
        root_generic_returns,
        child_generic_returns,
        target.inner(),
        budget,
    )
}

fn prove_class_source_static_calls_inner(
    root_methods: &[ClassSourceMethod],
    child_methods: &[ClassSourceMethod],
    root_generic_returns: &GenericReturnCandidates,
    child_generic_returns: &GenericReturnCandidates,
    target: &StaticMemberTargetInput,
    budget: &mut Budget,
) -> Result<ClassSourceMemberCalls> {
    use ClassSourceMemberCalls as Calls;
    let mut sites = Vec::new();
    // Root rows first, then child rows, each reading only its own class's collection.
    for (method, generic_returns) in root_methods
        .iter()
        .map(|method| (method, root_generic_returns))
        .chain(
            child_methods
                .iter()
                .map(|method| (method, child_generic_returns)),
        )
    {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        match &method.outcome {
            ClassSourceOutcome::Recovered { report, analysis }
                if matches!(analysis.execution, ExecutionReport::Complete { .. })
                    && matches!(report.execution, ExecutionReport::Complete { .. })
                    && report.produced() => {}
            ClassSourceOutcome::NoBody => continue,
            _ => {
                return Ok(Calls::Refused {
                    reason: "static family method recovery is incomplete".to_owned(),
                    sites: Vec::new(),
                    refusals: Vec::new(),
                });
            }
        }
        if let Some(candidate) = generic_returns.of(&method.item.identity, method.item.index)
            && let Some((selected, allocation_bci, copy_bci, constructor_bci)) =
                candidate.static_member_creation()
        {
            if *selected != *target
                || target
                    .source_type_path
                    .first()
                    .is_none_or(|root| method.item.identity.owner != root.definition)
            {
                return Ok(Calls::Refused {
                    reason:
                        "same-run static construction does not match the selected physical family"
                            .to_owned(),
                    sites: Vec::new(),
                    refusals: Vec::new(),
                });
            }
            sites.push(StaticMemberCallProof {
                caller: method.item.identity.clone(),
                allocation_bci,
                copy_bci,
                constructor_bci,
                constructor: target.constructor.clone(),
            });
        }
    }
    if sites.is_empty() {
        return Ok(Calls::StaticDeclarationOnly);
    }
    Ok(Calls::StaticProved { sites })
}

/// Prepare one narrow single-child member family (static, generic static, record, or instance).
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_class_source_member_family<P: ClassUnitPreparationPort>(
    port: &mut P,
    root_report: &mut ClassSourceReport,
    root_name: &[u8],
    root_nesting: &ClassSourceAssemblyContext,
    candidate: &FamilyRootCandidate,
    static_target: Option<&StaticMemberTarget>,
    root_generic_header: Option<&ClassGenericHeader>,
    root_generic_returns: &GenericReturnCandidates,
    child_type_parameters: &mut Vec<(PhysicalDefinitionId, String)>,
    child_non_sealed: &mut Vec<PhysicalDefinitionId>,
    child_folded_records: &mut Vec<(PhysicalDefinitionId, FoldedRecordUnit)>,
    child_generic_returns: &mut GenericReturnCandidates,
    child_body_proofs: &mut GenericMethodBodyProofs,
    child_signature_dispositions: &mut GenericSignatureDispositions,
    budget: &mut Budget,
) -> Result<(ClassSourceMemberFamily, ExecutionReport)> {
    port.on_capture_stop_prefix("member", root_report, None);
    use ClassSourceMemberFamily as Family;
    let mut child_execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let Some((child_definition, child_read)) = port.resolve_dependency_read_raw(
        None,
        &candidate.child_name,
        &mut child_execution,
        budget,
    )?
    else {
        return Ok((
            Family::Refused {
                reason: "selected environment did not uniquely resolve the member definition"
                    .to_owned(),
                child: None,
            },
            child_execution,
        ));
    };
    let is_record_child = port
        .read_facts(&child_read)
        .attributes
        .iter()
        .any(|attribute| attribute.name.raw().0 == b"Record");
    let relation = (|| -> Result<(bool, ClassSourceAssemblyContext)> {
        let child_bytes = port.read_bytes(&child_read);
        let child_facts = port.read_facts(&child_read);
        let pool = class_constant_pool(child_bytes, budget)?;
        let shells: Vec<_> = child_facts
            .attributes
            .iter()
            .filter(|attribute| {
                matches!(
                    attribute.name.raw().0.as_slice(),
                    b"InnerClasses" | b"EnclosingMethod" | b"NestHost" | b"NestMembers"
                )
            })
            .cloned()
            .collect();
        let nesting = read_class_source_assembly_context(child_bytes, &shells, &pool, budget)?;
        let agrees =
            child_relation_agrees(root_name, candidate, child_facts, &nesting, &pool, budget)?;
        Ok((agrees, nesting))
    })();
    if let Err(error) = &relation {
        merge_execution(&mut child_execution, stop_execution(error, budget));
    }
    let include_class_item = match charge_item(budget) {
        Ok(()) => true,
        Err(error) => {
            merge_execution(&mut child_execution, stop_execution(&error, budget));
            false
        }
    };
    let mut child_diagnostics = Vec::new();
    let incoming_diagnostics = port.read_diagnostics(&child_read).to_vec();
    if let Err(error) = publish_diagnostics(incoming_diagnostics, &mut child_diagnostics, budget) {
        merge_execution(&mut child_execution, stop_execution(&error, budget));
        child_diagnostics.push(stop_diagnostic(
            &error,
            Some(definition_provenance(&child_definition)),
        ));
    }
    let child_facts = port.read_facts(&child_read).clone();
    let prepared_child = port.prepare_child_class(
        &child_definition,
        child_read,
        super::ChildClassPreparationOptions {
            include_class_item,
            execution: child_execution,
            diagnostics: child_diagnostics,
            retain_asts: false,
        },
        budget,
    )?;
    let child = prepared_child.report;
    let child_workspace = prepared_child.workspace;
    // The one header this child published leaves its own workspace here: a fold re-spells
    // that child's type parameters, and a child no fold selects loses them with its request.
    if let Some(header) = child_workspace.generic_header
        && let Some(parameters) = header.type_parameters
    {
        child_type_parameters.push((child_definition.clone(), parameters));
    }
    if child_workspace.non_sealed {
        child_non_sealed.push(child_definition.clone());
    }
    let child = Box::new(child);
    let physically_complete = matches!(root_report.execution, ExecutionReport::Complete { .. })
        && matches!(child.execution, ExecutionReport::Complete { .. });
    let mut capture_execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    if is_record_child {
        let nest_ok = match &relation {
            Ok((true, child_nesting)) if physically_complete && child.diagnostics.is_empty() => {
                child_workspace
                    .folded_record
                    .as_ref()
                    .is_some_and(|record| {
                        nested_record_nest_closure_agrees(
                            root_name,
                            root_nesting,
                            candidate,
                            child_nesting,
                            &record.proved,
                        )
                    })
            }
            _ => false,
        };
        let execution = child.execution.clone();
        if nest_ok && let Some(folded_record) = child_workspace.folded_record {
            child_folded_records.push((child_definition.clone(), folded_record));
            return Ok((
                Family::Prepared {
                    relation: Box::new(ClassSourceMemberRelation {
                        root: root_report.class.clone(),
                        child: child_definition,
                        simple_name: candidate.simple_name.clone(),
                        access_flags: candidate.access_flags,
                    }),
                    child,
                    capture: ClassSourceMemberCapture::Refused {
                        reason: "nested record routes through MemberFold".to_owned(),
                    },
                    calls: ClassSourceMemberCalls::Refused {
                        reason: "nested record routes through MemberFold".to_owned(),
                        sites: Vec::new(),
                        refusals: Vec::new(),
                    },
                    projection: ClassSourceMemberProjection::Refused {
                        reason: "nested record routes through MemberFold".to_owned(),
                    },
                },
                execution,
            ));
        }
        return Ok((
            Family::Refused {
                reason: "nested record member failed record proof or bidirectional nest closure"
                    .to_owned(),
                child: Some(child),
            },
            execution,
        ));
    }
    // The class-level target selected for this root is the one the child definition under this
    // relation must be: the capture below and the call proof further down read this same
    // selection, borrowed from the root's own preparation, never re-derived here.
    let selected_static_target =
        static_target.filter(|target| target.inner().definition == child_definition);
    let relation_flag = relation.map(|(agrees, _)| agrees);
    let capture = if matches!(relation_flag, Ok(true))
        && physically_complete
        && candidate.access_flags & 0x0008 != 0
    {
        match selected_static_target {
            Some(_) => ClassSourceMemberCapture::StaticNoCapture,
            None if generic_static_member_shape(candidate, &child_facts, &child) => {
                ClassSourceMemberCapture::StaticDeclaration
            }
            None => ClassSourceMemberCapture::Refused {
                reason: "static no-capture target was not proved from the class-level relation"
                    .to_owned(),
            },
        }
    } else if matches!(relation_flag, Ok(true)) && physically_complete {
        match prove_class_source_member_capture(
            port,
            &child_definition,
            root_name,
            &child_facts,
            &mut capture_execution,
            budget,
        ) {
            Ok(capture) => capture,
            Err(error) => {
                let (stop, diagnostics) = port.failure_into_execution(
                    error,
                    budget,
                    Some(definition_provenance(&root_report.class)),
                );
                merge_execution(&mut capture_execution, stop);
                root_report.diagnostics.extend(diagnostics);
                ClassSourceMemberCapture::Refused {
                    reason: "capture proof stopped".to_owned(),
                }
            }
        }
    } else {
        ClassSourceMemberCapture::Refused {
            reason: "physical family relation or preparation is incomplete".to_owned(),
        }
    };
    let calls = match (&relation_flag, &capture, selected_static_target) {
        (Ok(true), ClassSourceMemberCapture::StaticNoCapture, Some(target))
            if physically_complete =>
        {
            match prove_class_source_static_calls(
                &root_report.methods,
                &child.methods,
                root_generic_returns,
                &child_workspace.generic_return_candidates,
                target,
                budget,
            ) {
                Ok(ClassSourceMemberCalls::StaticDeclarationOnly)
                    if !static_declaration_only_shape(candidate, &child_facts, &child) =>
                {
                    ClassSourceMemberCalls::Refused {
                        reason:
                            "static declaration-only child is outside the abstract member slice"
                                .to_owned(),
                        sites: Vec::new(),
                        refusals: Vec::new(),
                    }
                }
                Ok(calls) => calls,
                Err(error) => {
                    merge_execution(&mut capture_execution, stop_execution(&error, budget));
                    ClassSourceMemberCalls::Refused {
                        reason: "static member call proof stopped".to_owned(),
                        sites: Vec::new(),
                        refusals: Vec::new(),
                    }
                }
            }
        }
        (Ok(true), ClassSourceMemberCapture::StaticDeclaration, _) if physically_complete => {
            ClassSourceMemberCalls::StaticDeclarationOnly
        }
        (Ok(true), ClassSourceMemberCapture::Proved { proof }, _) if physically_complete => {
            match prove_class_source_member_calls(
                port,
                MemberCallsProofInput {
                    root: root_report,
                    child: &child,
                    root_name,
                    candidate,
                    capture: proof,
                    root_generic_header,
                },
                &mut capture_execution,
                budget,
            ) {
                Ok(calls) => calls,
                Err(error) => {
                    merge_execution(&mut capture_execution, stop_execution(&error, budget));
                    ClassSourceMemberCalls::Refused {
                        reason: "member call proof stopped".to_owned(),
                        sites: Vec::new(),
                        refusals: Vec::new(),
                    }
                }
            }
        }
        _ => ClassSourceMemberCalls::Refused {
            reason: "family relation or capture proof is incomplete".to_owned(),
            sites: Vec::new(),
            refusals: Vec::new(),
        },
    };
    let family = match relation_flag {
        Ok(true) if physically_complete => {
            // Only the prepared family keeps the child's own candidates for the writer; every
            // refusal below drops them with the child's request.
            *child_generic_returns = child_workspace.generic_return_candidates;
            *child_body_proofs = child_workspace.generic_method_body_proofs;
            *child_signature_dispositions = child_workspace.generic_signature_dispositions;
            Family::Prepared {
                relation: Box::new(ClassSourceMemberRelation {
                    root: root_report.class.clone(),
                    child: child_definition,
                    simple_name: candidate.simple_name.clone(),
                    access_flags: candidate.access_flags,
                }),
                child,
                capture,
                calls,
                projection: ClassSourceMemberProjection::Refused {
                    reason: "family source projection has not completed".to_owned(),
                },
            }
        }
        Ok(true) => Family::Refused {
            reason: "root or child physical preparation did not complete".to_owned(),
            child: Some(child),
        },
        Ok(false) => Family::Refused {
            reason: "selected child has no unique matching InnerClasses self row or has EnclosingMethod identity".to_owned(),
            child: Some(child),
        },
        Err(error) => Family::Refused {
            reason: match error {
                Error::BudgetExceeded { .. } | Error::Cancelled { .. } => {
                    "selected child relation proof stopped"
                }
                _ => "selected child nesting attributes could not be read",
            }
            .to_owned(),
            child: Some(child),
        },
    };
    let mut execution = match &family {
        Family::Prepared { child, .. }
        | Family::Refused {
            child: Some(child), ..
        } => child.execution.clone(),
        _ => unreachable!("resolved child remains in family result"),
    };
    merge_execution(&mut execution, capture_execution);
    Ok((family, execution))
}

/// Prepare a two-child declaration-only pair family.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_class_source_declaration_pair<P: ClassUnitPreparationPort>(
    port: &mut P,
    root: &ClassSourceReport,
    root_name: &[u8],
    candidates: &[FamilyRootCandidate; 2],
    budget: &mut Budget,
) -> Result<(ClassSourceMemberFamily, ExecutionReport)> {
    use ClassSourceMemberFamily as Family;
    use ClassSourceMemberRelation as Relation;
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let mut prepared: Vec<ClassSourceMemberChild> = Vec::with_capacity(2);
    for candidate in candidates {
        budget.poll()?;
        let mut child_execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };
        let Some((definition, read)) = port.resolve_dependency_read_raw(
            None,
            &candidate.child_name,
            &mut child_execution,
            budget,
        )?
        else {
            merge_execution(&mut execution, child_execution);
            return Ok((
                Family::RefusedPair {
                    reason: "one declaration-pair child has no unique selected definition"
                        .to_owned(),
                    children: prepared.into_iter().map(|member| member.child).collect(),
                },
                execution,
            ));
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
        let relation_agrees =
            child_relation_agrees(root_name, candidate, read_facts, &nesting, &pool, budget)?;
        let facts = read_facts.clone();
        charge_item(budget)?;
        let mut child_diagnostics = Vec::new();
        publish_diagnostics(
            port.read_diagnostics(&read).to_vec(),
            &mut child_diagnostics,
            budget,
        )?;
        let prepared_child = port.prepare_child_class(
            &definition,
            read,
            super::ChildClassPreparationOptions {
                include_class_item: true,
                execution: child_execution,
                diagnostics: child_diagnostics,
                retain_asts: false,
            },
            budget,
        )?;
        let child = prepared_child.report;
        merge_execution(&mut execution, child.execution.clone());
        let complete = matches!(child.execution, ExecutionReport::Complete { .. })
            && matches!(root.execution, ExecutionReport::Complete { .. })
            && child.diagnostics.is_empty()
            && facts.stopped_at.is_none()
            && facts.methods.len() as u64 == facts.method_count;
        let shape = if candidate.access_flags == 0x0609 {
            interface_declaration_only_shape(candidate, &facts, &child)
        } else {
            static_declaration_only_shape(candidate, &facts, &child)
        };
        if !relation_agrees || !complete || !shape {
            let mut children: Vec<_> = prepared.into_iter().map(|member| member.child).collect();
            children.push(Box::new(child));
            return Ok((
                Family::RefusedPair {
                    reason: if relation_agrees {
                        "one declaration-pair child is not a complete declaration-only member"
                    } else {
                        "one declaration-pair child has no matching unique self relation"
                    }
                    .to_owned(),
                    children,
                },
                execution,
            ));
        }
        prepared.push(ClassSourceMemberChild {
            relation: Relation {
                root: root.class.clone(),
                child: definition,
                simple_name: candidate.simple_name.clone(),
                access_flags: candidate.access_flags,
            },
            child: Box::new(child),
        });
    }
    let Ok(members): std::result::Result<[ClassSourceMemberChild; 2], _> = prepared.try_into()
    else {
        unreachable!("two candidates")
    };
    Ok((
        Family::PreparedPair {
            members: Box::new(members),
            projection: ClassSourceMemberProjection::Refused {
                reason: "declaration-pair projection has not completed".to_owned(),
            },
        },
        execution,
    ))
}

/// Prepare every direct static member the scan collected: one full physical preparation per
/// child, exactly the way the one-child and pair channels prepare theirs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_class_source_static_member_fold<P: ClassUnitPreparationPort>(
    port: &mut P,
    root: &ClassSourceReport,
    root_nesting: &ClassSourceAssemblyContext,
    rows: &[FamilyRootCandidate],
    child_type_parameters: &mut Vec<(PhysicalDefinitionId, String)>,
    child_non_sealed: &mut Vec<PhysicalDefinitionId>,
    child_folded_records: &mut Vec<(PhysicalDefinitionId, FoldedRecordUnit)>,
    budget: &mut Budget,
) -> Result<(ClassSourceMemberFamily, ExecutionReport)> {
    use ClassSourceMemberFamily as Family;
    use ClassSourceMemberRelation as Relation;
    let root_name = root
        .declaration
        .as_ref()
        .expect("fold requires a published root declaration")
        .item
        .declaration
        .this_class
        .raw()
        .0
        .clone();
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let mut prepared: Vec<ClassSourceMemberChild> = Vec::with_capacity(rows.len());
    let mut refused_record_children: Vec<Box<ClassSourceReport>> = Vec::new();
    for candidate in rows {
        budget.poll()?;
        let mut child_execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };
        let Some((definition, read)) = port.resolve_dependency_read_raw(
            None,
            &candidate.child_name,
            &mut child_execution,
            budget,
        )?
        else {
            merge_execution(&mut execution, child_execution);
            let mut children: Vec<_> = prepared.into_iter().map(|member| member.child).collect();
            children.extend(refused_record_children);
            return Ok((
                Family::RefusedPair {
                    reason: "one static member child has no unique selected definition".to_owned(),
                    children,
                },
                execution,
            ));
        };
        let read_bytes = port.read_bytes(&read);
        let read_facts = port.read_facts(&read);
        let is_record_child = read_facts
            .attributes
            .iter()
            .any(|attribute| attribute.name.raw().0 == b"Record");
        let pool = class_constant_pool(read_bytes, budget)?;
        let shells: Vec<_> = read_facts
            .attributes
            .iter()
            .filter(|attribute| {
                matches!(
                    attribute.name.raw().0.as_slice(),
                    b"InnerClasses" | b"EnclosingMethod" | b"NestHost" | b"NestMembers"
                )
            })
            .cloned()
            .collect();
        let nesting = read_class_source_assembly_context(read_bytes, &shells, &pool, budget)?;
        let relation_agrees =
            child_relation_agrees(&root_name, candidate, read_facts, &nesting, &pool, budget)?;
        let facts = read_facts.clone();
        charge_item(budget)?;
        let mut child_diagnostics = Vec::new();
        publish_diagnostics(
            port.read_diagnostics(&read).to_vec(),
            &mut child_diagnostics,
            budget,
        )?;
        let prepared_child = port.prepare_child_class(
            &definition,
            read,
            super::ChildClassPreparationOptions {
                include_class_item: true,
                execution: child_execution,
                diagnostics: child_diagnostics,
                retain_asts: false,
            },
            budget,
        )?;
        let child = prepared_child.report;
        let child_workspace = prepared_child.workspace;
        merge_execution(&mut execution, child.execution.clone());
        let complete = matches!(child.execution, ExecutionReport::Complete { .. })
            && matches!(root.execution, ExecutionReport::Complete { .. })
            && child.diagnostics.is_empty()
            && facts.stopped_at.is_none()
            && facts.methods.len() as u64 == facts.method_count;
        if is_record_child {
            let nest_ok = relation_agrees
                && complete
                && child.declaration.is_some()
                && child_workspace
                    .folded_record
                    .as_ref()
                    .is_some_and(|record| {
                        nested_record_nest_closure_agrees(
                            &root_name,
                            root_nesting,
                            candidate,
                            &nesting,
                            &record.proved,
                        )
                    });
            if !nest_ok {
                // A refused or malformed nested record stays out of the fold without
                // poisoning valid sibling static members.
                refused_record_children.push(Box::new(child));
                continue;
            }
            if let Some(folded_record) = child_workspace.folded_record {
                child_folded_records.push((definition.clone(), folded_record));
            }
        } else if !relation_agrees || !complete || child.declaration.is_none() {
            let mut children: Vec<_> = prepared.into_iter().map(|member| member.child).collect();
            children.push(Box::new(child));
            children.extend(refused_record_children);
            return Ok((
                Family::RefusedPair {
                    reason: if relation_agrees {
                        "one static member child did not complete its physical preparation"
                    } else {
                        "one static member child has no matching unique self relation"
                    }
                    .to_owned(),
                    children,
                },
                execution,
            ));
        }
        // The child's own published type-parameter header leaves its workspace beside the
        // child this fold prepared; the nested header below is its only reader.
        if let Some(header) = child_workspace.generic_header
            && let Some(parameters) = header.type_parameters
        {
            child_type_parameters.push((definition.clone(), parameters));
        }
        if child_workspace.non_sealed {
            child_non_sealed.push(definition.clone());
        }
        prepared.push(ClassSourceMemberChild {
            relation: Relation {
                root: root.class.clone(),
                child: definition,
                simple_name: candidate.simple_name.clone(),
                access_flags: candidate.access_flags,
            },
            child: Box::new(child),
        });
    }
    if prepared.is_empty() {
        return Ok((
            Family::RefusedPair {
                reason: "nested record member failed record proof or bidirectional nest closure"
                    .to_owned(),
                children: refused_record_children,
            },
            execution,
        ));
    }
    Ok((
        Family::PreparedStatic {
            members: prepared,
            projection: ClassSourceMemberProjection::Refused {
                reason: "static member family projection has not completed".to_owned(),
            },
        },
        execution,
    ))
}

/// Borrowed inputs for projecting one narrow static member family.
pub struct StaticMemberFamilyProjectionInput<'a> {
    pub root: &'a ClassSourceReport,
    pub relation: &'a ClassSourceMemberRelation,
    pub child: &'a ClassSourceReport,
    pub sites: &'a [StaticMemberCallProof],
    pub root_generic_returns: &'a GenericReturnCandidates,
    pub child_generic_returns: &'a GenericReturnCandidates,
}

/// Project one narrow static member family (with optional proved construction sites).
pub fn project_class_source_static_member_family(
    input: StaticMemberFamilyProjectionInput<'_>,
    target: &StaticMemberTarget,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<NarrowMemberSource, String>> {
    project_class_source_static_member_family_inner(input, target.inner(), execution, budget)
}

fn project_class_source_static_member_family_inner(
    input: StaticMemberFamilyProjectionInput<'_>,
    target: &StaticMemberTargetInput,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<NarrowMemberSource, String>> {
    let StaticMemberFamilyProjectionInput {
        root,
        relation,
        child,
        sites,
        root_generic_returns,
        child_generic_returns,
    } = input;
    if root.class != relation.root
        || child.class != relation.child
        || target.definition != child.class
        || child.declaration.as_ref().is_none_or(|declaration| {
            declaration.item.declaration.this_class.raw() != &target.owner
        })
        || root.declaration.as_ref().is_none_or(|declaration| {
            declaration.item.declaration.this_class.raw() != &target.outer
        })
    {
        // The final physical-definition equality is the gate for the early, class-level target.
        return Ok(Err(
            "static member target differs from the final selected child definition".to_owned(),
        ));
    }
    if !matches!(root.execution, ExecutionReport::Complete { .. })
        || !matches!(child.execution, ExecutionReport::Complete { .. })
        || root.declaration.is_none()
        || child.declaration.is_none()
        || !child.fields.is_empty()
        || child.declaration.as_ref().is_some_and(|declaration| {
            declaration
                .item
                .declaration
                .super_class
                .as_ref()
                .is_some_and(|super_class| super_class.raw().0 == b"java/lang/Record")
        })
    {
        return Ok(Err("static family physical proof is incomplete".to_owned()));
    }
    let mut root_methods = Vec::new();
    let mut child_methods = Vec::new();
    for (physical, generic_returns) in
        [(root, root_generic_returns), (child, child_generic_returns)]
    {
        for method in &physical.methods {
            budget.poll()?;
            let complete = match &method.outcome {
                ClassSourceOutcome::Recovered { report, analysis } => {
                    matches!(analysis.execution, ExecutionReport::Complete { .. })
                        && matches!(report.execution, ExecutionReport::Complete { .. })
                        && report.produced()
                        && report.quality == Quality::Structured
                        && report.fallbacks.is_empty()
                        && method.markers.iter().all(|marker| {
                            marker.starts_with("// jarde: descriptor type path for `")
                        })
                }
                ClassSourceOutcome::NoBody if sites.is_empty() => {
                    physical.class == child.class
                        && method.no_body_kind == Some(NoBodyKind::Abstract)
                        && method.markers.len() == 1
                }
                _ => false,
            };
            if !complete || method.declaration.is_none() {
                return Ok(Err(format!(
                    "static family method {} is incomplete or retains fallback",
                    method.item.index
                )));
            }
            let mut derived = Vec::new();
            let mut projected_text = method.text.clone();
            let Some(physical_type_name) = source_class_name(&target.owner) else {
                return Ok(Err(
                    "static member type has no exact Java source spelling".to_owned()
                ));
            };
            for site in sites
                .iter()
                .filter(|site| site.caller == method.item.identity)
            {
                let Some(candidate) = generic_returns.of(&method.item.identity, method.item.index)
                else {
                    return Ok(Err(
                        "static creation has no retained same-run AST candidate".to_owned(),
                    ));
                };
                if !matches!(
                    candidate.static_member_creation(),
                    Some((selected, allocation_bci, copy_bci, constructor_bci))
                        if *selected == *target
                            && allocation_bci == site.allocation_bci
                            && copy_bci == site.copy_bci
                            && constructor_bci == site.constructor_bci
                            && site.constructor == target.constructor
                ) {
                    return Ok(Err("same-run static AST candidate differs from its physical construction proof".to_owned()));
                }
                let needle = format!("new {physical_type_name}()");
                budget.charge(
                    CountedBudgetDimension::AnalysisSteps,
                    projected_text.len() as u64,
                )?;
                let (body, body_start, body_end) = match &method.outcome {
                    ClassSourceOutcome::Recovered { report, .. } => {
                        let mut segments = report.projection_origins().iter().filter(|segment| {
                            segment.text(&report.text) == needle
                                && segment.origin().bcis().contains(&site.allocation_bci)
                        });
                        let Some(segment) = segments.next() else {
                            return Ok(Err(
                                "static member construction has no exact same-run source span"
                                    .to_owned(),
                            ));
                        };
                        if segments.next().is_some() {
                            return Ok(Err(
                                "static member construction source span is ambiguous".to_owned()
                            ));
                        }
                        (report.text.clone(), segment.start(), segment.end())
                    }
                    _ => {
                        return Ok(Err(
                            "static member construction has no exact same-run source span"
                                .to_owned(),
                        ));
                    }
                };
                let Some((start, end)) =
                    method.projected_body_span(&body, None, &[], body_start, body_end)
                else {
                    return Ok(Err(
                        "static member construction has no exact same-run source span".to_owned(),
                    ));
                };
                if method.text.get(start..end) != Some(needle.as_str())
                    || projected_text.get(start..end) != Some(needle.as_str())
                {
                    return Ok(Err(
                        "static member construction has no exact same-run source span".to_owned(),
                    ));
                }
                let replacement = format!("new {}()", target.simple_name);
                projected_text.replace_range(start..end, &replacement);
                let end = start + replacement.len();
                derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::MemberConstruction,
                    start,
                    end,
                    anchors: vec![
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.caller.clone(),
                            bci: site.allocation_bci,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.caller.clone(),
                            bci: site.copy_bci,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.caller.clone(),
                            bci: site.constructor_bci,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: target.constructor.clone(),
                            bci: 0,
                        },
                        MemberFamilyPhysicalAnchor::ClassDefinition {
                            definition: target.definition.clone(),
                        },
                    ],
                });
            }
            if physical.class == root.class
                && let Some(candidate) =
                    generic_returns.of(&method.item.identity, method.item.index)
                && candidate.is_static_member_creation()
            {
                let declaration = method.declaration.as_ref().unwrap();
                let descriptor = &method.item.descriptor.raw().0;
                let expected_return = [b")L".as_slice(), &target.owner.0, b";"].concat();
                if !descriptor.ends_with(&expected_return) {
                    return Ok(Err(
                        "static return descriptor does not name the selected physical child"
                            .to_owned(),
                    ));
                }
                let Some(type_in_declaration) = method_declaration_return_type_span(
                    declaration,
                    method.item.access_flags,
                    matches!(method.item.body, MemberBodyEvidence::CodeAttribute { .. }),
                    physical
                        .declaration
                        .as_ref()
                        .unwrap()
                        .item
                        .declaration
                        .access_flags,
                    &physical_type_name,
                ) else {
                    return Ok(Err(
                        "static return descriptor has no exact source type spelling".to_owned(),
                    ));
                };
                let mut base = 0usize;
                for annotation in &method.annotations.uses {
                    base += 4 + annotation.len() + 1;
                }
                for marker in &method.markers {
                    base += indent(&format!("{marker}\n"), 1).len();
                }
                base += 4;
                if projected_text.get(base..base + declaration.len()) != Some(declaration.as_str())
                {
                    return Ok(Err(
                        "static return descriptor source span differs from its declaration"
                            .to_owned(),
                    ));
                }
                let start = base + type_in_declaration.start;
                let end = base + type_in_declaration.end;
                if projected_text.get(start..end) != Some(physical_type_name.as_str()) {
                    return Ok(Err(
                        "static return descriptor source span differs from its declaration"
                            .to_owned(),
                    ));
                }
                projected_text.replace_range(start..end, &target.simple_name);
                let removed = physical_type_name.len();
                let inserted = target.simple_name.len();
                for projection in &mut derived {
                    if projection.start >= end {
                        projection.start = projection.start.saturating_sub(removed) + inserted;
                        projection.end = projection.end.saturating_sub(removed) + inserted;
                    }
                }
                let Some(return_site) = sites
                    .iter()
                    .find(|site| site.caller == method.item.identity)
                else {
                    return Ok(Err(
                        "static return descriptor has no construction proof anchor".to_owned(),
                    ));
                };
                derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::MemberReturnType,
                    start,
                    end: start + target.simple_name.len(),
                    anchors: vec![
                        MemberFamilyPhysicalAnchor::ClassDefinition {
                            definition: target.definition.clone(),
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: method.item.identity.clone(),
                            bci: return_site.constructor_bci,
                        },
                    ],
                });
            }
            let projected = MemberFamilyMethodText {
                index: method.item.index,
                text: projected_text,
                derived,
            };
            if physical.class == root.class {
                // No proved site rewrites a root row. The published method text stays, and
                // staging the clone would turn a pure child append into a paired-span assembly.
                if !sites.is_empty() {
                    root_methods.push(projected);
                }
            } else {
                child_methods.push(projected)
            }
        }
    }
    let member = MemberFamilyTextProjection {
        relation,
        child,
        capture: None,
        static_target: Some(target),
        generic_static: None,
        root_methods,
        child_methods: &child_methods,
        outer_super_bridges: &[],
    };
    let Some(source) = member_family_source_text(root, member) else {
        return Ok(Err(
            "static family writer could not re-emit the complete source unit".to_owned(),
        ));
    };
    let Some(physical_type_name) = source_class_name(&target.owner) else {
        return Ok(Err(
            "static member type has no exact Java source spelling".to_owned()
        ));
    };
    let physical_type_token = physical_type_name
        .rsplit('.')
        .next()
        .unwrap_or(&physical_type_name);
    let candidate_len = source.candidate_len(&root.text);
    budget.charge(
        CountedBudgetDimension::AnalysisSteps,
        u64::try_from(candidate_len).unwrap_or(u64::MAX),
    )?;
    let is_ident = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$');
    if source.any_candidate_line(&root.text, |line| {
        !line.trim_start().starts_with("//")
            && line.match_indices(physical_type_token).any(|(start, _)| {
                let end = start + physical_type_token.len();
                let bytes = line.as_bytes();
                (start == 0 || !is_ident(bytes[start - 1]))
                    && (end == bytes.len() || !is_ident(bytes[end]))
            })
    }) {
        return Ok(Err(
            "static family has another source use of the physical member type".to_owned(),
        ));
    }
    // The published root body was already charged. OutputBytes pays only the added family text.
    budget.charge(
        CountedBudgetDimension::OutputBytes,
        candidate_len.saturating_sub(root.text.len()) as u64,
    )?;
    let _ = execution;
    Ok(Ok(source))
}

/// Project one generic static member family (`Comparable<A<T>>` narrow slice).
#[allow(clippy::too_many_arguments)]
pub fn project_class_source_generic_static_member_family<P: NestedFamilyQueryPort>(
    port: &mut P,
    root: &ClassSourceReport,
    relation: &ClassSourceMemberRelation,
    child: &ClassSourceReport,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<NarrowMemberSource, String>> {
    let prove = (|| -> Result<NarrowMemberSource> {
        let refused = |why| Error::unsupported("generic_static_member_unproved", why);
        if root.class != relation.root
            || child.class != relation.child
            || !matches!(root.execution, ExecutionReport::Complete { .. })
            || !matches!(child.execution, ExecutionReport::Complete { .. })
            || root.declaration.is_none()
            || child.declaration.is_none()
            || relation.access_flags != 0x0409
        {
            return Err(refused(
                "selected relation or physical family is incomplete",
            ));
        }
        let root_name = &root
            .declaration
            .as_ref()
            .unwrap()
            .item
            .declaration
            .this_class
            .raw()
            .0;
        let child_name = &child
            .declaration
            .as_ref()
            .unwrap()
            .item
            .declaration
            .this_class
            .raw()
            .0;
        if child_name
            != &[
                &root_name[..],
                b"$",
                &JvmBytes::from_unicode(&relation.simple_name).0,
            ]
            .concat()
        {
            return Err(refused(
                "selected lexical member name differs from the physical child",
            ));
        }
        if root.fields.iter().any(|field| {
            field.declaration.is_none()
                || !field.markers.is_empty()
                || field
                    .item
                    .descriptor
                    .raw()
                    .0
                    .windows(child_name.len())
                    .any(|window| window == child_name)
        }) || root.methods.iter().any(|method| {
            method.declaration.is_none()
                || method
                    .item
                    .descriptor
                    .raw()
                    .0
                    .windows(child_name.len())
                    .any(|window| window == child_name)
                || !matches!(&method.outcome, ClassSourceOutcome::Recovered { report, analysis }
                    if matches!(report.execution, ExecutionReport::Complete { .. })
                        && matches!(analysis.execution, ExecutionReport::Complete { .. })
                        && report.produced() && report.quality == Quality::Structured
                        && report.fallbacks.is_empty())
        }) {
            return Err(refused(
                "root has an unspelled member or a physical child use outside the declaration relation",
            ));
        }
        // A declaration-only projection has no rewritten root use. Inspect every complete root
        // body, rather than treating the absence of a constructor candidate as a use census.
        for method in &root.methods {
            budget.poll()?;
            let analyzed = port.analyze_method_ir(&method.item.identity, budget)?;
            merge_execution(execution, analyzed.report().execution.clone());
            if !matches!(
                analyzed.report().execution,
                ExecutionReport::Complete { .. }
            ) {
                return Err(refused("root use scan did not complete"));
            }
            if let Some(code) = analyzed.ir().code() {
                for instruction in &code.instructions {
                    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                    if let Some(index) = instruction.constant_pool_index {
                        let entry = cp_entry(analyzed.ir().constant_pool(), index)?;
                        let names_child = match &entry.kind {
                            CpEntryKind::Class { name, .. } => name.0 == *child_name,
                            CpEntryKind::FieldRef { owner, .. }
                            | CpEntryKind::MethodRef { owner, .. }
                            | CpEntryKind::InterfaceMethodRef { owner, .. } => {
                                owner.0 == *child_name
                            }
                            _ => false,
                        };
                        if names_child {
                            return Err(refused(
                                "root bytecode uses the child outside the declaration relation",
                            ));
                        }
                    }
                }
            }
        }
        let Some((selected, read)) =
            port.resolve_dependency_read_raw(None, child_name, execution, budget)?
        else {
            return Err(refused("selected child cannot be reread"));
        };
        let read_bytes = port.read_bytes(&read).to_vec();
        let read_facts = port.read_facts(&read).clone();
        drop(read);
        if selected != child.class
            || read_facts.access_flags != 0x0421
            || read_facts.fields.len() != 1
            || read_facts.methods.len() != 3
            || read_facts.interfaces.len() != 1
            || read_facts.attributes.len() != 2
            || !child
                .declaration
                .as_ref()
                .unwrap()
                .annotation_uses
                .is_empty()
            || !child
                .declaration
                .as_ref()
                .unwrap()
                .annotation_refusals
                .is_empty()
            || read_facts
                .super_class
                .as_ref()
                .is_none_or(|name| name.raw().0 != b"java/lang/Object")
        {
            return Err(refused(
                "child class table differs from the static generic member slice",
            ));
        }
        let pool = class_constant_pool(&read_bytes, budget)?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, pool.len() as u64)?;
        if pool.iter().any(|entry| {
            matches!(&entry.kind,
            CpEntryKind::FieldRef { owner, name, descriptor, .. }
                if owner.0 == *child_name && name.0 == b"value"
                    && descriptor.0 == b"Ljava/lang/Object;")
        }) {
            return Err(refused(
                "child field has a physical use whose T source binding is unproved",
            ));
        }
        let signature = |shells: &[AttributeShell], budget: &mut Budget| -> Result<Vec<u8>> {
            if shells.len() != 1 || shells[0].name.raw().0 != b"Signature" {
                return Err(refused("exactly one Signature attribute is required"));
            }
            Ok(attribute_facts(&read_bytes, shells, &pool, budget)?
                .signature
                .ok_or_else(|| refused("Signature attribute has no value"))?
                .0)
        };
        let class_shells: Vec<_> = read_facts
            .attributes
            .iter()
            .filter(|a| a.name.raw().0 == b"Signature")
            .cloned()
            .collect();
        let class_raw = signature(&class_shells, budget)?;
        let parsed = parse_class_signature(&class_raw, budget)?;
        let interfaces: Vec<Vec<u8>> = read_facts
            .interfaces
            .iter()
            .map(|name| name.raw().0.clone())
            .collect();
        let scope =
            prove_class_signature_erasure(&parsed, b"java/lang/Object", &interfaces, budget)?;
        if parsed.type_parameters.len() != 1
            || parsed.type_parameters[0].name != b"T"
            || parsed.type_parameters[0].class_bound
                != Some(SignatureType::Class(ClassType {
                    segments: vec![ClassTypeSegment {
                        binary_name: b"java/lang/Object".to_vec(),
                        arguments: vec![],
                    }],
                }))
            || !parsed.type_parameters[0].interface_bounds.is_empty()
            || scope.type_parameters.len() != 1
            || scope.type_parameters[0].descriptor != b"Ljava/lang/Object;"
            || parsed.superclass.segments.len() != 1
            || parsed.superclass.segments[0].binary_name != b"java/lang/Object"
            || !parsed.superclass.segments[0].arguments.is_empty()
            || parsed.interfaces.len() != 1
            || parsed.interfaces[0].segments.len() != 1
            || parsed.interfaces[0].segments[0].binary_name != b"java/lang/Comparable"
            || parsed.interfaces[0].segments[0].arguments
                != [TypeArgument::Exact(SignatureType::Class(ClassType {
                    segments: vec![ClassTypeSegment {
                        binary_name: child_name.clone(),
                        arguments: vec![TypeArgument::Exact(SignatureType::TypeVariable(
                            b"T".to_vec(),
                        ))],
                    }],
                }))]
        {
            return Err(refused(
                "class Signature is not Comparable<A<T>> in the selected lexical scope",
            ));
        }
        let [field] = read_facts.fields.as_slice() else {
            unreachable!()
        };
        let field_report = child
            .fields
            .iter()
            .find(|record| record.item.index == 0)
            .ok_or_else(|| refused("physical field report is absent"))?;
        let field_raw = signature(
            &field
                .attributes
                .iter()
                .filter(|a| a.name.raw().0 == b"Signature")
                .cloned()
                .collect::<Vec<_>>(),
            budget,
        )?;
        let parsed_field = parse_field_signature(&field_raw, budget)?;
        prove_field_signature_erasure_with_class_scope(
            &parsed_field,
            &field.descriptor.raw().0,
            &scope.type_parameters,
            budget,
        )?;
        if field.name.raw().0 != b"value"
            || field.descriptor.raw().0 != b"Ljava/lang/Object;"
            || field.access_flags != 0
            || field.attributes.len() != 1
            || parsed_field.ty != SignatureType::TypeVariable(b"T".to_vec())
            || field_report.declaration.is_none()
            || field_report.markers.len() != 1
            || !field_report.annotations.attributes.is_empty()
            || !field_report.type_annotations.attributes.is_empty()
        {
            return Err(refused(
                "field Signature or physical declaration differs from T value",
            ));
        }
        let typed = read_facts
            .methods
            .iter()
            .find(|method| {
                method.name.raw().0 == b"compareTo"
                    && method.descriptor.raw().0 == [b"(L".as_slice(), child_name, b";)I"].concat()
            })
            .ok_or_else(|| refused("typed compareTo declaration is absent"))?;
        let typed_raw = signature(
            &typed
                .attributes
                .iter()
                .filter(|a| a.name.raw().0 == b"Signature")
                .cloned()
                .collect::<Vec<_>>(),
            budget,
        )?;
        let parsed_method = parse_method_signature(&typed_raw, budget)?;
        prove_method_signature_erasure_with_class_scope(
            &parsed_method,
            &typed.descriptor.raw().0,
            &[],
            &scope.type_parameters,
            budget,
        )?;
        if typed.access_flags != 0x0001
            || typed.attributes.len() != 2
            || !parsed_method.type_parameters.is_empty()
            || parsed_method.parameters.len() != 1
            || parsed_method.result != Some(SignatureType::Base(b'I'))
            || !parsed_method.throws.is_empty()
            || parsed_method.parameters[0]
                != SignatureType::Class(ClassType {
                    segments: vec![ClassTypeSegment {
                        binary_name: child_name.clone(),
                        arguments: vec![TypeArgument::Exact(SignatureType::TypeVariable(
                            b"T".to_vec(),
                        ))],
                    }],
                })
        {
            return Err(refused(
                "typed compareTo Signature is outside the A<T> slice",
            ));
        }
        let constructor = read_facts
            .methods
            .iter()
            .find(|method| method.name.raw().0 == b"<init>")
            .ok_or_else(|| refused("constructor is absent"))?;
        if constructor.descriptor.raw().0 != b"()V"
            || constructor.access_flags != 0x0001
            || constructor.attributes.len() != 1
            || constructor.attributes[0].name.raw().0 != b"Code"
        {
            return Err(refused(
                "constructor differs from the no-arg physical declaration",
            ));
        }
        let bridge = read_facts
            .methods
            .iter()
            .find(|method| {
                method.name.raw().0 == b"compareTo"
                    && method.descriptor.raw().0 == b"(Ljava/lang/Object;)I"
            })
            .ok_or_else(|| refused("erased bridge declaration is absent"))?;
        let bridge_parameters = bridge
            .attributes
            .iter()
            .find(|attribute| attribute.name.raw().0 == b"MethodParameters");
        let bridge_code = bridge
            .attributes
            .iter()
            .find(|attribute| attribute.name.raw().0 == b"Code");
        if bridge.access_flags != 0x1041
            || bridge.attributes.len() != 2
            || bridge_code.is_none()
            || bridge_parameters.is_none_or(|attribute| {
                let Ok(start) = usize::try_from(attribute.content_span.start) else {
                    return true;
                };
                read_bytes.get(start..start + 5) != Some([1, 0, 0, 0x10, 0].as_slice())
                    || attribute.content_span.length != 5
            })
        {
            return Err(refused(
                "bridge flags or method attributes differ from javac's bridge",
            ));
        }
        let bridge_id = child
            .methods
            .iter()
            .find(|method| {
                method.item.identity.name.0 == b"compareTo"
                    && method.item.identity.descriptor.0 == b"(Ljava/lang/Object;)I"
            })
            .ok_or_else(|| refused("bridge physical report is absent"))?
            .item
            .identity
            .clone();
        let analyzed = port.analyze_method_ir(&bridge_id, budget)?;
        merge_execution(execution, analyzed.report().execution.clone());
        let code = analyzed
            .ir()
            .code()
            .ok_or_else(|| refused("bridge Code is absent"))?;
        if !matches!(
            analyzed.report().execution,
            ExecutionReport::Complete { .. }
        ) || code.max_stack != 2
            || code.max_locals != 2
            || code.exception_handler_count != 0
            || !code.exception_handlers.is_empty()
            || code.instructions.len() != 5
            || code
                .instructions
                .iter()
                .map(|instruction| instruction.opcode)
                .collect::<Vec<_>>()
                != [0x2a, 0x2b, 0xc0, 0xb6, 0xac]
            || bridge_code.unwrap().content_span.start + bridge_code.unwrap().content_span.length
                != code.code_span.start + code.code_span.length + 4
        {
            return Err(refused(
                "bridge Code has an effect, handler, or attribute beyond the single typed forward",
            ));
        }
        let cast = cp_entry(
            analyzed.ir().constant_pool(),
            code.instructions[2]
                .constant_pool_index
                .ok_or_else(|| refused("bridge checkcast has no class operand"))?,
        )?;
        let call = cp_entry(
            analyzed.ir().constant_pool(),
            code.instructions[3]
                .constant_pool_index
                .ok_or_else(|| refused("bridge invokevirtual has no method operand"))?,
        )?;
        if !matches!(&cast.kind, CpEntryKind::Class { name, .. } if name.0 == *child_name)
            || !matches!(&call.kind, CpEntryKind::MethodRef { owner, name, descriptor, .. }
                if owner.0 == *child_name && name.0 == b"compareTo" && descriptor.0 == typed.descriptor.raw().0)
        {
            return Err(refused(
                "bridge cast or call target differs from typed compareTo",
            ));
        }
        let typed_report = child
            .methods
            .iter()
            .find(|method| {
                method.item.identity.descriptor.0 == typed.descriptor.raw().0
                    && method.item.identity.name.0 == b"compareTo"
            })
            .ok_or_else(|| refused("typed method physical report is absent"))?;
        if !matches!(&typed_report.outcome, ClassSourceOutcome::Recovered { report, analysis }
            if matches!(report.execution, ExecutionReport::Complete { .. })
                && matches!(analysis.execution, ExecutionReport::Complete { .. })
                && report.produced() && report.quality == Quality::Structured && report.fallbacks.is_empty())
            || typed_report.declaration.is_none()
            || !typed_report.annotations.attributes.is_empty()
            || typed_report.markers.len() != 1
            || !typed_report.parameter_annotations.attributes.is_empty()
            || !typed_report.type_annotations.attributes.is_empty()
        {
            return Err(refused(
                "typed compareTo physical body or declaration is incomplete",
            ));
        }
        let physical_type = source_class_name(&JvmBytes(child_name.to_vec()))
            .ok_or_else(|| refused("child has no exact source class name"))?;
        let old_declaration = typed_report.declaration.as_ref().unwrap();
        let new_declaration =
            old_declaration.replace(&physical_type, &format!("{}<T>", relation.simple_name));
        if new_declaration == *old_declaration || !new_declaration.contains("compareTo(A<T> ") {
            return Err(refused(
                "typed compareTo declaration has no unique lexical type position",
            ));
        }
        let mut method_text = typed_report.text.clone();
        let marker = typed_report
            .markers
            .iter()
            .find(|line| line.starts_with("// jarde: generic Signature projection refused"))
            .ok_or_else(|| refused("typed method does not retain physical Signature refusal"))?;
        method_text = method_text.replacen(&format!("    {marker}\n"), "", 1);
        let mut start = 0usize;
        for annotation in &typed_report.annotations.uses {
            start += 4 + annotation.len() + 1;
        }
        for line in &typed_report.markers {
            if std::ptr::eq(line, marker) {
                continue;
            }
            let prefixed = format!("    {line}\n");
            if method_text.get(start..start + prefixed.len()) == Some(prefixed.as_str()) {
                start += indent(&format!("{line}\n"), 1).len();
            }
        }
        start += 4;
        let old_end = start + old_declaration.len();
        if method_text.get(start..old_end) != Some(old_declaration.as_str()) {
            return Err(refused("typed compareTo source declaration is ambiguous"));
        }
        method_text.replace_range(start..old_end, &new_declaration);
        let end = start + new_declaration.len();
        if method_text.get(start..end) != Some(new_declaration.as_str()) {
            return Err(refused("typed compareTo source declaration is ambiguous"));
        }
        let method_projection = MemberFamilyMethodText {
            index: typed_report.item.index,
            text: method_text,
            derived: vec![MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::MemberGenericSignature,
                start,
                end,
                anchors: vec![MemberFamilyPhysicalAnchor::MethodSignature {
                    method: typed_report.item.identity.clone(),
                }],
            }],
        };
        let constructor_report = child
            .methods
            .iter()
            .find(|method| method.item.identity.name.0 == b"<init>")
            .ok_or_else(|| refused("constructor physical report is absent"))?;
        if !matches!(&constructor_report.outcome, ClassSourceOutcome::Recovered { report, analysis }
            if matches!(report.execution, ExecutionReport::Complete { .. })
                && matches!(analysis.execution, ExecutionReport::Complete { .. })
                && report.produced() && report.quality == Quality::Structured && report.fallbacks.is_empty())
        {
            return Err(refused("constructor body is incomplete"));
        }
        let constructor_projection = MemberFamilyMethodText {
            index: constructor_report.item.index,
            text: constructor_report.text.clone(),
            derived: Vec::new(),
        };
        let generic = GenericStaticMemberText {
            field_index: field_report.item.index,
            field_declaration: "T value".to_owned(),
            bridge: bridge_id,
            bridge_invoke_bci: code.instructions[3].bci,
        };
        let member = MemberFamilyTextProjection {
            relation,
            child,
            capture: None,
            static_target: None,
            generic_static: Some(&generic),
            root_methods: Vec::new(),
            child_methods: &[constructor_projection, method_projection],
            outer_super_bridges: &[],
        };
        let source = member_family_source_text(root, member).ok_or_else(|| {
            refused("generic static member writer could not emit the complete source unit")
        })?;
        let physical_token = physical_type
            .rsplit('.')
            .next()
            .ok_or_else(|| refused("child has no source type token"))?;
        let candidate_len = source.candidate_len(&root.text);
        budget.charge(CountedBudgetDimension::AnalysisSteps, candidate_len as u64)?;
        if source.any_candidate_line(&root.text, |line| {
            !line.trim_start().starts_with("//") && line.contains(physical_token)
        }) {
            return Err(refused(
                "root source retains an unproved physical child type spelling",
            ));
        }
        // The published root body was already charged. OutputBytes pays only the added family text.
        budget.charge(
            CountedBudgetDimension::OutputBytes,
            candidate_len.saturating_sub(root.text.len()) as u64,
        )?;
        Ok(source)
    })();
    match prove {
        Ok(projection) => Ok(Ok(projection)),
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => Err(error),
        Err(error) => Ok(Err(error.to_string())),
    }
}

pub type DeclarationPairProjection =
    std::result::Result<(String, Vec<MemberFamilyDerivedProjection>, usize), String>;

/// Project a prepared two-child declaration-only pair into an insertion buffer.
pub fn project_class_source_declaration_pair(
    root: &ClassSourceReport,
    budget: &mut Budget,
) -> Result<DeclarationPairProjection> {
    let ClassSourceMemberFamily::PreparedPair { members, .. } = &root.member_family else {
        return Ok(Err("declaration pair is not prepared".to_owned()));
    };
    let Some(declaration) = root.declaration.as_ref() else {
        return Ok(Err("root declaration is incomplete".to_owned()));
    };
    let root_method = root.methods.first();
    let expected_constructor = format!("public {}() {{", declaration.name);
    let root_shape = matches!(root.execution, ExecutionReport::Complete { .. })
        && root.diagnostics.is_empty()
        && declaration.item.declaration.access_flags == 0x0021
        && declaration.item.declaration.interfaces.is_empty()
        && declaration.annotation_uses.is_empty()
        && declaration.annotation_refusals.is_empty()
        && declaration.generic_signature.is_none()
        && declaration.generic_refusal.is_none()
        && root.fields.is_empty()
        && root.methods.len() == 1
        && root_method.is_some_and(|method| {
            method.item.identity.name.0 == b"<init>"
                && method.item.identity.descriptor.0 == b"()V"
                && method.item.access_flags == 0x0001
                && matches!(&method.outcome, ClassSourceOutcome::Recovered { report, analysis }
                    if matches!(analysis.execution, ExecutionReport::Complete { .. })
                        && matches!(report.execution, ExecutionReport::Complete { .. })
                        && report.produced()
                        && report.quality == Quality::Structured
                        && report.fallbacks.is_empty())
                && method
                    .text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty() && !line.starts_with("//"))
                    .collect::<Vec<_>>()
                    == [expected_constructor.as_str(), "super();", "return;", "}"]
        });
    if !root_shape {
        return Ok(Err(
            "root has an unproved member use or declaration".to_owned()
        ));
    }
    for member in members.iter() {
        budget.poll()?;
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if !matches!(member.child.execution, ExecutionReport::Complete { .. })
            || member.child.declaration.is_none()
            || !member.child.fields.is_empty()
            || member.child.methods.iter().any(|method| {
                method.declaration.is_none()
                    || match &method.outcome {
                        ClassSourceOutcome::NoBody => {
                            method.no_body_kind != Some(NoBodyKind::Abstract)
                                || method.markers.len() != 1
                        }
                        ClassSourceOutcome::Recovered { report, analysis } => {
                            !matches!(analysis.execution, ExecutionReport::Complete { .. })
                                || !matches!(report.execution, ExecutionReport::Complete { .. })
                                || !report.produced()
                                || report.quality != Quality::Structured
                                || !report.fallbacks.is_empty()
                                || !method.markers.is_empty()
                        }
                        _ => true,
                    }
            })
        {
            return Ok(Err(
                "one declaration-pair child report is incomplete".to_owned()
            ));
        }
    }
    let Some(written) = declaration_pair_source_insertion(root, members) else {
        return Ok(Err(
            "pair writer could not re-emit both declarations and origins".to_owned(),
        ));
    };
    let analyzed = (root.text.len() + written.text.len()) as u64;
    budget.charge(CountedBudgetDimension::AnalysisSteps, analyzed)?;
    let already: usize = members
        .iter()
        .flat_map(|member| member.child.methods.iter())
        .filter(|method| method.item.identity.name.0 != b"<init>")
        .map(|method| method.text.len())
        .sum();
    let inserted = if already > written.text.len() {
        written.text.len()
    } else {
        written.text.len() - already
    };
    budget.charge(CountedBudgetDimension::OutputBytes, inserted as u64)?;
    let at = written.nested_group.start;
    Ok(Ok((written.text, written.map.records().to_vec(), at)))
}

struct PortOuterSuperSourceReads<'a, P> {
    port: &'a mut P,
    execution: &'a mut ExecutionReport,
}

impl<P: NestedFamilyQueryPort> OuterSuperSourceReads for PortOuterSuperSourceReads<'_, P> {
    fn header(
        &mut self,
        owner: &[u8],
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, ClassMemberFacts)>> {
        Ok(self
            .port
            .resolve_dependency_read_raw(None, owner, self.execution, budget)?
            .map(|(definition, read)| (definition, self.port.take_read_facts(read))))
    }

    fn analyze(
        &mut self,
        method: &PhysicalMethodId,
        budget: &mut Budget,
    ) -> Result<MethodIrAnalysis> {
        let analyzed = self.port.analyze_method_ir(method, budget)?;
        merge_execution(self.execution, analyzed.report().execution.clone());
        Ok(analyzed)
    }
}

/// Project a prepared single-child member family (static, generic static, or non-static inner).
#[allow(clippy::too_many_arguments)]
pub fn project_class_source_member_family<P: NestedFamilyQueryPort, C: ClassScopeCensusPort>(
    port: &mut P,
    census_port: &mut C,
    root: &ClassSourceReport,
    static_target: Option<&StaticMemberTarget>,
    root_generic_header: Option<&ClassGenericHeader>,
    root_generic_returns: &GenericReturnCandidates,
    root_body_proofs: &GenericMethodBodyProofs,
    root_signature_dispositions: &GenericSignatureDispositions,
    child_generic_returns: &GenericReturnCandidates,
    child_body_proofs: &GenericMethodBodyProofs,
    child_signature_dispositions: &GenericSignatureDispositions,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<NarrowMemberSource, String>> {
    let ClassSourceMemberFamily::Prepared {
        relation,
        child,
        capture,
        calls,
        ..
    } = &root.member_family
    else {
        return Ok(Err("family relation is not prepared".to_owned()));
    };
    if matches!(capture, ClassSourceMemberCapture::StaticNoCapture) {
        let Some(target) = static_target else {
            return Ok(Err(
                "static no-capture family has no selected class-level target".to_owned(),
            ));
        };
        match calls {
            ClassSourceMemberCalls::StaticProved { sites } => {
                return project_class_source_static_member_family(
                    StaticMemberFamilyProjectionInput {
                        root,
                        relation,
                        child,
                        sites,
                        root_generic_returns,
                        child_generic_returns,
                    },
                    target,
                    execution,
                    budget,
                );
            }
            ClassSourceMemberCalls::StaticDeclarationOnly => {
                return project_class_source_static_member_family(
                    StaticMemberFamilyProjectionInput {
                        root,
                        relation,
                        child,
                        sites: &[],
                        root_generic_returns,
                        child_generic_returns,
                    },
                    target,
                    execution,
                    budget,
                );
            }
            _ => {}
        }
    }
    if matches!(capture, ClassSourceMemberCapture::StaticDeclaration)
        && matches!(calls, ClassSourceMemberCalls::StaticDeclarationOnly)
    {
        return project_class_source_generic_static_member_family(
            port, root, relation, child, execution, budget,
        );
    }
    let ClassSourceMemberCapture::Proved { proof } = capture else {
        return Ok(Err("capture proof is incomplete".to_owned()));
    };
    let ClassSourceMemberCalls::Proved { sites } = calls else {
        return Ok(Err("one or more family call sites are unproved".to_owned()));
    };
    if !matches!(root.execution, ExecutionReport::Complete { .. })
        || !matches!(child.execution, ExecutionReport::Complete { .. })
        || root.declaration.is_none()
        || child.declaration.is_none()
    {
        return Ok(Err("physical family recovery is incomplete".to_owned()));
    }
    let generic_family =
        has_supported_generic_member_family_header(root, child, root_generic_header);
    if [root, child.as_ref()].iter().any(|physical| {
        physical
            .declaration
            .as_ref()
            .is_some_and(|declaration| declaration.generic_signature.is_some())
    }) && !generic_family
    {
        return Ok(Err(
            "family generic headers do not match the proved one-variable root/member slice"
                .to_owned(),
        ));
    }
    if generic_family
        && root.declaration.as_ref().is_some_and(|declaration| {
            let mut child_descriptor = b"()L".to_vec();
            child_descriptor.extend_from_slice(&declaration.item.declaration.this_class.raw().0);
            child_descriptor.push(b'$');
            child_descriptor.extend_from_slice(&JvmBytes::from_unicode(&relation.simple_name).0);
            child_descriptor.push(b';');
            sites.len() != 1
                || sites.first().is_none_or(|site| {
                    site.caller.owner != root.class
                        || site.caller.name.0 != b"make"
                        || site.caller.descriptor.0 != child_descriptor
                        || site.constructor.owner != child.class
                })
        })
    {
        return Ok(Err(
            "generic member family requires the unique proved make() construction site".to_owned(),
        ));
    }
    if let Err(reason) = prove_member_family_external_use_closure(
        port.snapshot_count(),
        port.environment(),
        root,
        child,
        proof,
        sites,
        census_port,
        execution,
        budget,
    )? {
        return Ok(Err(reason));
    }
    let root_binary = &root
        .declaration
        .as_ref()
        .unwrap()
        .item
        .declaration
        .this_class
        .raw()
        .0;
    let child_binary = &child
        .declaration
        .as_ref()
        .unwrap()
        .item
        .declaration
        .this_class
        .raw()
        .0;
    let (Some(root_source_name), Some(_)) = (
        source_class_name(&JvmBytes(root_binary.to_vec())),
        source_class_name(&JvmBytes(child_binary.to_vec())),
    ) else {
        return Ok(Err(
            "family identities have no exact Java source spelling".to_owned()
        ));
    };
    let mut outer_super_bridges = Vec::new();
    if let Some(super_class) = root
        .declaration
        .as_ref()
        .unwrap()
        .item
        .declaration
        .super_class
        .as_ref()
    {
        let snapshot_count = port.snapshot_count();
        let environment = port.environment().clone();
        for method in root
            .methods
            .iter()
            .filter(|method| method.item.access_flags & 0x1000 != 0)
        {
            let analyzed = port.analyze_method_ir(&method.item.identity, budget)?;
            merge_execution(execution, analyzed.report().execution.clone());
            if analyzed.report().method != method.item.identity
                || !matches!(
                    analyzed.report().execution,
                    ExecutionReport::Complete { .. }
                )
            {
                return Ok(Err(
                    "synthetic root method analysis is incomplete for bridge screening".to_owned(),
                ));
            }
            let Some(code) = analyzed.ir().code() else {
                return Ok(Err(
                    "synthetic root method has no complete body for bridge screening".to_owned(),
                ));
            };
            for instruction in &code.instructions {
                budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
                if instruction.opcode != 0xb7 {
                    continue;
                }
                let Some(index) = instruction.constant_pool_index else {
                    return Ok(Err(
                        "synthetic invokespecial has no proved MethodRef".to_owned()
                    ));
                };
                let Ok(entry) = cp_entry(analyzed.ir().constant_pool(), index) else {
                    return Ok(Err(
                        "synthetic invokespecial MethodRef is unreadable".to_owned()
                    ));
                };
                let CpEntryKind::MethodRef { owner, name, .. } = &entry.kind else {
                    return Ok(Err(
                        "synthetic invokespecial target is not a MethodRef".to_owned()
                    ));
                };
                if owner.0 == super_class.raw().0 && name.0 != b"<init>" {
                    let Some((outer_definition, outer_read)) =
                        port.resolve_dependency_read_raw(None, root_binary, execution, budget)?
                    else {
                        return Ok(Err(
                            "selected Outer physical definition cannot be reread for bridge proof"
                                .to_owned(),
                        ));
                    };
                    if outer_definition != root.class {
                        return Ok(Err(
                            "bridge proof resolved another Outer physical definition".to_owned(),
                        ));
                    }
                    let outer_facts = port.take_read_facts(outer_read);
                    let Some((superclass_definition, superclass_read)) = port
                        .resolve_dependency_read_raw(
                            None,
                            &super_class.raw().0,
                            execution,
                            budget,
                        )?
                    else {
                        return Ok(Err(
                            "direct superclass physical definition is unavailable for bridge proof"
                                .to_owned(),
                        ));
                    };
                    let superclass_facts = port.take_read_facts(superclass_read);
                    let bridge = match prove_outer_super_bridge(
                        &outer_facts,
                        &superclass_facts,
                        &superclass_definition,
                        &method.item.identity,
                        analyzed.ir(),
                        budget,
                    )? {
                        Ok(proof) => proof,
                        Err(reason) => {
                            return Ok(Err(format!("Outer.super bridge refused: {reason}")));
                        }
                    };
                    let closure = match prove_outer_super_bridge_use_closure(
                        OuterSuperBridgeClosureInput {
                            snapshot_count,
                            environment: &environment,
                            root,
                            child,
                            capture: proof,
                            bridge: &bridge,
                        },
                        census_port,
                        |method, budget| port.analyze_method_ir(method, budget),
                        execution,
                        budget,
                    )? {
                        Ok(closure) => closure,
                        Err(reason) => {
                            return Ok(Err(format!("Outer.super bridge refused: {reason}")));
                        }
                    };
                    if let Err(reason) = prove_outer_super_source_binding(
                        OuterSuperSourceBindingInput {
                            outer: &outer_facts,
                            parent_definition: &superclass_definition,
                            parent: &superclass_facts,
                            child,
                            child_signature_dispositions,
                            closure: &closure,
                        },
                        &mut PortOuterSuperSourceReads { port, execution },
                        budget,
                    )? {
                        return Ok(Err(format!("Outer.super source binding refused: {reason}")));
                    }
                    outer_super_bridges.push(closure);
                }
            }
        }
    }
    if [
        (root, root_signature_dispositions),
        (child.as_ref(), child_signature_dispositions),
    ]
    .iter()
    .any(|(physical, signature_dispositions)| {
        physical
            .declaration
            .as_ref()
            .is_some_and(|declaration| !declaration.annotation_refusals.is_empty())
            || physical.fields.iter().any(|field| {
                field.declaration.is_none()
                    || !field.markers.is_empty()
                    || !field.annotations.refusals.is_empty()
                    || !field.type_annotations.refusals.is_empty()
            })
            || physical.methods.iter().any(|method| {
                method.declaration.is_none()
                    || (!method.markers.is_empty()
                        && !(method.has_only_explanation_marker()
                            && (sites.iter().any(|site| site.caller == method.item.identity)
                                || proof
                                    .reads
                                    .iter()
                                    .any(|read| read.method == method.item.identity)
                                || outer_super_bridges
                                    .iter()
                                    .any(|closed| closed.bridge.bridge == method.item.identity)))
                        && !(generic_family
                            && method.markers.len() == 1
                            && signature_dispositions
                                .of(&method.item.identity, method.item.index)
                                .is_refused()
                            && ((physical.class == root.class
                                && method.item.identity.name.0 == b"make")
                                || (physical.class == child.class
                                    && method.item.identity.name.0 == b"id"))))
                    || !method.annotations.refusals.is_empty()
                    || !method.parameter_annotations.refusals.is_empty()
                    || !method.type_annotations.refusals.is_empty()
            })
    }) {
        return Ok(Err(
            "family has an unspelled member or unsupported declaration annotation".to_owned(),
        ));
    }
    if child
        .fields
        .iter()
        .any(|field| field.item.access_flags & 0x0008 != 0)
        || child
            .methods
            .iter()
            .any(|method| method.item.access_flags & 0x0008 != 0)
    {
        return Ok(Err(
            "Java 8 member declaration contains an unsupported static member".to_owned(),
        ));
    }
    let target = MemberInnerTargetInput {
        definition: child.class.clone(),
        owner: JvmBytes(child_binary.to_vec()),
        outer: JvmBytes(root_binary.to_vec()),
        simple_name: relation.simple_name.clone(),
        constructor_descriptor: proof.constructor.descriptor.clone(),
        capture_field: proof.field_name.clone(),
        generic_diamond: false,
        source_type_path: vec![
            source_type_path_segment(
                &root.class,
                &JvmBytes(root_binary.to_vec()),
                root_source_name.clone(),
                root_generic_header.map_or(0, |header| header.scope.type_parameters.len()),
                None,
                true,
            ),
            source_type_path_segment(
                &child.class,
                &JvmBytes(child_binary.to_vec()),
                format!("{root_source_name}.{}", relation.simple_name),
                0,
                Some(JvmBytes(root_binary.to_vec())),
                false,
            ),
        ],
    };
    let root_scope = root_generic_header
        .map(|header| header.scope.type_parameters.as_slice())
        .unwrap_or(&[]);
    let (root_family_read, child_family_read, root_pool, child_pool) = if generic_family {
        let Some((root_definition, root_read)) =
            port.resolve_dependency_read_raw(None, root_binary, execution, budget)?
        else {
            return Ok(Err(
                "selected Outer definition cannot be reread for generic scope projection"
                    .to_owned(),
            ));
        };
        let Some((child_definition, child_read)) =
            port.resolve_dependency_read_raw(None, child_binary, execution, budget)?
        else {
            return Ok(Err(
                "selected Inner definition cannot be reread for generic scope projection"
                    .to_owned(),
            ));
        };
        if root_definition != root.class || child_definition != child.class {
            return Ok(Err(
                "generic Signature reread resolved a different physical family".to_owned(),
            ));
        }
        let root_pool = class_constant_pool(port.read_bytes(&root_read), budget)?;
        let child_pool = class_constant_pool(port.read_bytes(&child_read), budget)?;
        (
            Some(root_read),
            Some(child_read),
            Some(root_pool),
            Some(child_pool),
        )
    } else {
        (None, None, None, None)
    };
    let mut root_methods = Vec::new();
    let mut child_methods = Vec::new();
    for physical in [root, child.as_ref()] {
        let signature_dispositions = if physical.class == child.class {
            child_signature_dispositions
        } else {
            root_signature_dispositions
        };
        for method in &physical.methods {
            budget.poll()?;
            if physical.class == root.class
                && outer_super_bridges
                    .iter()
                    .any(|closed| closed.bridge.bridge == method.item.identity)
            {
                continue;
            }
            let ClassSourceOutcome::Recovered { report, analysis } = &method.outcome else {
                return Ok(Err(format!(
                    "family member {} has no complete physical body",
                    method.item.index
                )));
            };
            let call_sites: Vec<_> = sites
                .iter()
                .filter(|site| site.caller == method.item.identity)
                .collect();
            let capture_reads: Vec<_> = proof
                .reads
                .iter()
                .filter(|read| read.method == method.item.identity)
                .collect();
            let outer_super_sites: Vec<_> = outer_super_bridges
                .iter()
                .flat_map(|closed| &closed.calls)
                .filter(|site| site.caller == method.item.identity)
                .collect();
            let mut family_method = method.clone();
            let mut family_signature_derived = Vec::new();
            let is_generic_scope_refusal = method.markers.len() == 1
                && signature_dispositions
                    .of(&method.item.identity, method.item.index)
                    .is_refused();
            if generic_family
                && physical.class == child.class
                && method.item.identity.name.0 == b"id"
                && is_generic_scope_refusal
            {
                let (Some(read), Some(pool)) = (&child_family_read, &child_pool) else {
                    return Ok(Err("child Signature scope reread is absent".to_owned()));
                };
                family_signature_derived.push(project_family_signature_record(
                    &mut family_method,
                    FamilySignatureReread {
                        read_bytes: port.read_bytes(read),
                        read_facts: port.read_facts(read),
                        pool,
                        scope: root_scope,
                    },
                    FamilySignatureProjectionContext {
                        root,
                        target: &target,
                        root_return: false,
                        generic_returns: child_generic_returns,
                        body_proofs: child_body_proofs,
                        signature_dispositions: child_signature_dispositions,
                    },
                    budget,
                )?);
            }
            if outer_super_sites.iter().any(|site| {
                !matches!(
                    capture_reads.iter().find(|read| read.bci == site.capture_read_bci),
                    Some(read) if read.consumer_bcis == [site.call_bci]
                )
            }) {
                return Ok(Err(
                    "Outer.super capture read has another consumer whose source span is unproved"
                        .to_owned(),
                ));
            }
            if !matches!(analysis.execution, ExecutionReport::Complete { .. })
                || !matches!(report.execution, ExecutionReport::Complete { .. })
                || !report.produced()
                || ((call_sites.is_empty()
                    && capture_reads.is_empty()
                    && outer_super_sites.is_empty())
                    && (report.content != RecoveryContent::ContainsStatements
                        || !report.projection_regions_structured()
                        || !report.fallbacks.is_empty()))
            {
                return Ok(Err(format!(
                    "family member {} retains fallback or incomplete recovery",
                    method.item.index
                )));
            }
            if method.item.identity == proof.constructor {
                let Some((text, header)) = member_capture_constructor_text(
                    &method.item.identity,
                    method.item.access_flags,
                    method.declaration.as_deref(),
                    &method.markers,
                    &method.annotations,
                    &method.parameter_annotations,
                    &method.type_annotations,
                    &relation.simple_name,
                ) else {
                    return Ok(Err(
                        "capture constructor has unsupported source signature or annotations"
                            .to_owned(),
                    ));
                };
                child_methods.push(MemberFamilyMethodText {
                    index: method.item.index,
                    text,
                    derived: vec![
                        MemberFamilyDerivedProjection {
                            kind: MemberFamilyDerivedKind::HiddenConstructorParameter,
                            start: header.start,
                            end: header.end,
                            anchors: vec![MemberFamilyPhysicalAnchor::ConstructorParameter {
                                method: proof.constructor.clone(),
                                index: 0,
                            }],
                        },
                        MemberFamilyDerivedProjection {
                            kind: MemberFamilyDerivedKind::HiddenCaptureWrite,
                            start: header.start,
                            end: header.end,
                            anchors: vec![MemberFamilyPhysicalAnchor::MethodPoint {
                                method: proof.constructor.clone(),
                                bci: proof.write_bci,
                            }],
                        },
                    ],
                });
                continue;
            }
            if call_sites.is_empty() && capture_reads.is_empty() && outer_super_sites.is_empty() {
                if !family_signature_derived.is_empty() {
                    child_methods.push(MemberFamilyMethodText {
                        index: method.item.index,
                        text: family_method.text,
                        derived: family_signature_derived,
                    });
                }
                continue;
            }
            let analyzed = port.analyze_method_ir(&method.item.identity, budget)?;
            merge_execution(execution, analyzed.report().execution.clone());
            if analyzed.report().method != method.item.identity
                || !matches!(
                    analyzed.report().execution,
                    ExecutionReport::Complete { .. }
                )
                || analyzed.ir().code().is_none()
            {
                return Ok(Err(
                    "projected family method analysis is incomplete".to_owned()
                ));
            }
            let facts = recovery_facts(
                analyzed.ir().declaration(),
                analyzed.ir().code(),
                &method.item.identity,
            );
            let captured: Vec<_> = capture_reads
                .iter()
                .map(|read| CapturedOuterReadInput {
                    method: method.item.identity.clone(),
                    read_bci: read.bci,
                    field_owner: JvmBytes(child_binary.clone()),
                    field_name: proof.field_name.clone(),
                    field_descriptor: JvmBytes([b"L".as_slice(), root_binary, b";"].concat()),
                    outer_internal_name: JvmBytes(root_binary.clone()),
                    outer_source_name: root_source_name.clone(),
                    constructor: proof.constructor.clone(),
                    constructor_write_bci: proof.write_bci,
                })
                .collect();
            let mut proved_super_calls = Vec::new();
            for site in &outer_super_sites {
                proved_super_calls.push(OuterSuperCallInput {
                    caller: site.caller.clone(),
                    call_bci: site.call_bci,
                    capture_read_bci: site.capture_read_bci,
                    argument_bcis: site.argument_bcis.clone(),
                    bridge: site.bridge.bridge.clone(),
                    bridge_invoke_bci: site.bridge.invoke_bci,
                    outer_source_name: root_source_name.clone(),
                    target_owner: site.bridge.target_owner.clone(),
                    target_name: site.bridge.target_name.clone(),
                    target_descriptor: site.bridge.target_descriptor.clone(),
                });
            }
            let recovery = recover_selected_unbound(
                &analyzed,
                &RecoveryRequest::new(
                    analyzed.ir(),
                    &facts,
                    report.source_target,
                    port.environment().runtime.profile.clone(),
                )
                .with_member_inner_targets(std::slice::from_ref(&target))
                .with_captured_outer_reads(&captured)
                .with_outer_super_calls(&proved_super_calls)
                .with_evidence(report.evidence.requested().clone()),
                budget,
            )?;
            merge_execution(execution, recovery.execution.clone());
            if !matches!(recovery.execution, ExecutionReport::Complete { .. })
                || !recovery.produced()
                || recovery.content != RecoveryContent::ContainsStatements
                || !recovery.projection_regions_structured()
                || !recovery.fallbacks.is_empty()
                || call_sites.iter().any(|site| {
                    !recovery
                        .projection_allocations()
                        .iter()
                        .any(|record| record.head == site.allocation_bci && record.presented)
                })
            {
                return Ok(Err(format!(
                    "projected family method {} retains fallback or unproved new@1",
                    method.item.index
                )));
            }
            if generic_family
                && physical.class == root.class
                && method.item.identity.name.0 == b"make"
                && is_generic_scope_refusal
            {
                let (Some(read), Some(pool)) = (&root_family_read, &root_pool) else {
                    return Ok(Err("root Signature scope reread is absent".to_owned()));
                };
                family_signature_derived.push(project_family_signature_record(
                    &mut family_method,
                    FamilySignatureReread {
                        read_bytes: port.read_bytes(read),
                        read_facts: port.read_facts(read),
                        pool,
                        scope: root_scope,
                    },
                    FamilySignatureProjectionContext {
                        root,
                        target: &target,
                        root_return: true,
                        generic_returns: root_generic_returns,
                        body_proofs: root_body_proofs,
                        signature_dispositions: root_signature_dispositions,
                    },
                    budget,
                )?);
            }
            let Some(text) = member_family_recovered_method_text(&family_method, &recovery) else {
                return Ok(Err(
                    "projected family method artifact cannot be placed".to_owned()
                ));
            };
            let mut derived = family_signature_derived;
            for site in call_sites {
                let needle = format!("new {}", relation.simple_name);
                let Some((start, end)) = family_recovery_token_span(
                    &family_method,
                    &recovery,
                    site.allocation_bci,
                    site.constructor_bci,
                    &needle,
                    budget,
                )?
                else {
                    return Ok(Err(format!(
                        "family new@1 source span is absent for method {} BCI {}",
                        method.item.index, site.allocation_bci
                    )));
                };
                derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::MemberConstruction,
                    start,
                    end,
                    anchors: vec![
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.caller.clone(),
                            bci: site.allocation_bci,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.caller.clone(),
                            bci: site.constructor_bci,
                        },
                        MemberFamilyPhysicalAnchor::ConstructorParameter {
                            method: site.constructor.clone(),
                            index: 0,
                        },
                    ],
                });
            }
            for site in &outer_super_sites {
                let Some(name) = site.bridge.target_name.to_unicode() else {
                    return Ok(Err(
                        "Outer.super target name has no Java spelling".to_owned()
                    ));
                };
                let needle = format!("{root_source_name}.super.{name}");
                let Some((start, end)) = family_recovery_token_span(
                    &family_method,
                    &recovery,
                    site.call_bci,
                    site.call_bci,
                    &needle,
                    budget,
                )?
                else {
                    return Ok(Err(format!(
                        "Outer.super source span is absent for method {} BCI {}",
                        method.item.index, site.call_bci
                    )));
                };
                let capture_field = child
                    .fields
                    .iter()
                    .find(|field| field.item.index == proof.field_index)
                    .expect("validated capture field");
                derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::OuterSuperCall,
                    start,
                    end,
                    anchors: vec![
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.caller.clone(),
                            bci: site.call_bci,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.caller.clone(),
                            bci: site.capture_read_bci,
                        },
                        MemberFamilyPhysicalAnchor::Field {
                            field: capture_field.item.identity.clone(),
                            index: capture_field.item.index,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: proof.constructor.clone(),
                            bci: proof.write_bci,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: site.bridge.bridge.clone(),
                            bci: site.bridge.invoke_bci,
                        },
                        MemberFamilyPhysicalAnchor::OuterSuperTarget {
                            method: site.bridge.target_method.clone(),
                            owner: site.bridge.target_owner.clone(),
                            name: site.bridge.target_name.clone(),
                            descriptor: site.bridge.target_descriptor.clone(),
                        },
                    ],
                });
            }
            for read in capture_reads {
                if outer_super_sites
                    .iter()
                    .any(|site| site.capture_read_bci == read.bci)
                {
                    continue;
                }
                let needle = format!("{root_source_name}.this");
                let Some((start, end)) = family_recovery_token_span(
                    &family_method,
                    &recovery,
                    read.bci,
                    read.bci,
                    &needle,
                    budget,
                )?
                else {
                    return Ok(Err(format!(
                        "captured outer source span is absent for method {} BCI {}",
                        method.item.index, read.bci
                    )));
                };
                let capture_field = child
                    .fields
                    .iter()
                    .find(|field| field.item.index == proof.field_index)
                    .expect("validated capture field");
                derived.push(MemberFamilyDerivedProjection {
                    kind: MemberFamilyDerivedKind::CapturedOuterRead,
                    start,
                    end,
                    anchors: vec![
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: read.method.clone(),
                            bci: read.bci,
                        },
                        MemberFamilyPhysicalAnchor::Field {
                            field: capture_field.item.identity.clone(),
                            index: capture_field.item.index,
                        },
                        MemberFamilyPhysicalAnchor::MethodPoint {
                            method: proof.constructor.clone(),
                            bci: proof.write_bci,
                        },
                    ],
                });
            }
            let projected = MemberFamilyMethodText {
                index: method.item.index,
                text,
                derived,
            };
            if physical.class == root.class {
                root_methods.push(projected);
            } else {
                child_methods.push(projected);
            }
        }
    }
    let member = MemberFamilyTextProjection {
        relation,
        child,
        capture: Some(proof),
        static_target: None,
        generic_static: None,
        root_methods,
        child_methods: &child_methods,
        outer_super_bridges: &outer_super_bridges,
    };
    let Some(source) = member_family_source_text(root, member) else {
        return Ok(Err(
            "physical class writer cannot re-emit the family without losing prior projections"
                .to_owned(),
        ));
    };
    budget.charge(
        CountedBudgetDimension::OutputBytes,
        source
            .candidate_len(&root.text)
            .saturating_sub(root.text.len()) as u64,
    )?;
    Ok(Ok(source))
}

/// Prepare the joint member fold: prove one non-static child's synthetic capture, hide the
/// javac access bridges the family proved, and census every physical use the elided members
/// have.
#[allow(clippy::too_many_arguments)]
pub fn prepare_class_source_instance_member_fold<
    P: NestedFamilyQueryPort,
    C: ClassScopeCensusPort,
>(
    port: &mut P,
    census_port: &mut C,
    root: &ClassSourceReport,
    relation: &ClassSourceMemberRelation,
    child_report: &ClassSourceReport,
    static_members: Vec<ClassSourceMemberChild>,
    root_generic_header: Option<&ClassGenericHeader>,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> std::result::Result<std::result::Result<MemberFoldPlan, String>, P::Failure> {
    port.on_capture_stop_prefix("instance", root, None);
    let Some(root_declaration) = root.declaration.as_ref() else {
        return Ok(Err("instance fold has no root declaration".to_owned()));
    };
    let Some(child_declaration) = child_report.declaration.as_ref() else {
        return Ok(Err("instance fold has no child declaration".to_owned()));
    };
    let root_binary = root_declaration.item.declaration.this_class.raw().0.clone();
    let child_binary = child_declaration
        .item
        .declaration
        .this_class
        .raw()
        .0
        .clone();
    let (Some(root_source_name), Some(_)) = (
        source_class_name(&JvmBytes(root_binary.clone())),
        source_class_name(&JvmBytes(child_binary.clone())),
    ) else {
        return Ok(Err(
            "instance fold identities have no exact Java source spelling".to_owned(),
        ));
    };
    if !matches!(root.execution, ExecutionReport::Complete { .. })
        || !matches!(child_report.execution, ExecutionReport::Complete { .. })
    {
        return Ok(Err(
            "instance fold physical preparation is incomplete".to_owned()
        ));
    }
    if !root.projection_inputs.hidden_fields.is_empty()
        || !child_report.projection_inputs.hidden_fields.is_empty()
    {
        return Ok(Err(
            "the instance fold re-runs members beside an assert projection".to_owned(),
        ));
    }
    let Some((definition, read)) =
        port.resolve_dependency_read_raw(None, &child_binary, execution, budget)?
    else {
        return Ok(Err(
            "instance fold cannot re-read the child definition".to_owned()
        ));
    };
    if definition != child_report.class {
        return Ok(Err(
            "instance fold re-read resolved another child definition".to_owned(),
        ));
    }
    let facts = port.take_read_facts(read);
    port.on_instance_capture_begin(&definition, &facts, root);
    let capture =
        match prove_instance_capture(&definition, &root_binary, &facts, budget, |id, budget| {
            port.analyze_capture_method_ir(id, execution, budget)
        })? {
            Ok(proof) => proof,
            Err(reason) => return Ok(Err(reason)),
        };
    port.on_instance_capture_point("proof");
    let target = MemberInnerTargetInput {
        definition: child_report.class.clone(),
        owner: JvmBytes(child_binary.clone()),
        outer: JvmBytes(root_binary.clone()),
        simple_name: relation.simple_name.clone(),
        constructor_descriptor: capture.constructor.descriptor.clone(),
        capture_field: capture.field_name.clone(),
        generic_diamond: false,
        source_type_path: vec![
            source_type_path_segment(
                &root.class,
                &JvmBytes(root_binary.clone()),
                root_source_name.clone(),
                root_generic_header.map_or(0, |header| header.scope.type_parameters.len()),
                None,
                true,
            ),
            source_type_path_segment(
                &child_report.class,
                &JvmBytes(child_binary.clone()),
                format!("{root_source_name}.{}", relation.simple_name),
                0,
                Some(JvmBytes(root_binary.clone())),
                false,
            ),
        ],
    };
    let reads: Vec<_> = capture
        .reads
        .iter()
        .map(|read| CapturedOuterReadInput {
            method: read.method.clone(),
            read_bci: read.bci,
            field_owner: JvmBytes(child_binary.clone()),
            field_name: capture.field_name.clone(),
            field_descriptor: JvmBytes([b"L".as_slice(), &root_binary, b";"].concat()),
            outer_internal_name: JvmBytes(root_binary.clone()),
            outer_source_name: root_source_name.clone(),
            constructor: capture.constructor.clone(),
            constructor_write_bci: capture.write_bci,
        })
        .collect();
    port.on_instance_capture_point("bridge");
    let bridges = match prove_fold_access_bridges(port, root, execution, budget)? {
        Ok(bridges) => bridges,
        Err(reason) => return Ok(Err(format!("access bridge proof refused: {reason}"))),
    };
    port.on_instance_capture_point("bridge-finished");
    // The static members keep the row order the scan stated; the instance child joins them.
    let mut members = static_members;
    members.push(ClassSourceMemberChild {
        relation: relation.clone(),
        child: Box::new(child_report.clone()),
    });
    let mut plan = MemberFoldPlan {
        members,
        instances: vec![InstanceFoldPlan {
            relation: relation.clone(),
            capture,
            target,
            reads,
        }],
        bridges,
        constructor_sites: Vec::new(),
    };
    port.on_instance_capture_point("census");
    if let Err(reason) =
        prove_fold_external_use_census(port, census_port, root, &mut plan, execution, budget)?
    {
        return Ok(Err(reason));
    }
    port.on_instance_capture_point("done");
    Ok(Ok(plan))
}

pub type MemberFoldProjection =
    std::result::Result<(String, Vec<MemberFamilyDerivedProjection>, Vec<PairedSpan>), String>;

/// The member fold projection: render every direct static and proved instance member inside the
/// root's own source unit with exact source-map anchored reference rewrites.
#[allow(clippy::too_many_arguments)]
pub fn project_class_source_member_fold<P: NestedFamilyQueryPort>(
    port: &mut P,
    root: &ClassSourceReport,
    plan: &MemberFoldPlan,
    child_type_parameters: &[(PhysicalDefinitionId, String)],
    child_non_sealed: &[PhysicalDefinitionId],
    child_folded_records: &[(PhysicalDefinitionId, FoldedRecordUnit)],
    sealed_base: Option<&(ProvedSealedBase, Vec<ProvedSealedChild>)>,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<MemberFoldProjection> {
    let members = &plan.members;
    let Some(declaration) = root.declaration.as_ref() else {
        return Ok(Err("member fold root has no source declaration".to_owned()));
    };
    let child_parameters = |child: &PhysicalDefinitionId| {
        child_type_parameters
            .iter()
            .find(|(definition, _)| definition == child)
            .map(|(_, parameters)| parameters.as_str())
    };
    let child_folded_record = |child: &PhysicalDefinitionId| {
        child_folded_records
            .iter()
            .find(|(definition, _)| definition == child)
            .map(|(_, record)| record)
    };
    let root_binary = declaration.item.declaration.this_class.raw().0.clone();
    if let Err(reason) = qualify_member_fold_sources(
        &root.execution,
        members,
        |member| (&member.child.execution, member.child.declaration.as_ref()),
        |declaration| {
            (
                declaration.generic_signature.as_ref(),
                declaration.generic_refusal.as_deref(),
            )
        },
        |declaration| child_parameters(&declaration.item.definition).is_some(),
        |member| member.child.projection_inputs.enum_projection.is_some(),
        |member| {
            initializer_field_order_from_proof(
                &member.child.initializer_proof,
                &member.child.fields,
            )
        },
        |member| &member.child.methods,
        |method| &method.item.identity,
    ) {
        return Ok(Err(reason));
    }
    let retained_enum_projection = root.projection_inputs.enum_projection.as_ref();
    let retained_initializer_order =
        initializer_field_order_from_proof(&root.initializer_proof, &root.fields);
    let context = ClassSourceTextContext {
        source_target: root.source_target,
        initializer_field_order: retained_initializer_order.as_deref(),
        declared_methods: root.methods.len() as u64,
        member_table: None,
        execution: &root.execution,
        enum_projection: retained_enum_projection,
        array_helper_indices: Some(&root.projection_inputs.omitted_methods),
        member_texts: Some(&root.projection_inputs.member_texts),
        array_helper_markers: Some(&root.projection_inputs.markers),
        hidden_fields: Some(&root.projection_inputs.hidden_fields),
    };
    let (baseline, baseline_group, baseline_body) =
        source_text_layout(declaration, &root.fields, &root.methods, &context);
    if baseline != root.text {
        return Ok(Err(
            "root class has another source projection outside the member fold".to_owned(),
        ));
    }
    let targets = match prepare_member_fold_targets(
        declaration.item.declaration.this_class.raw(),
        members,
        |member| {
            member
                .child
                .declaration
                .as_ref()
                .expect("completeness checked above")
                .item
                .declaration
                .this_class
                .raw()
        },
        |member| {
            let child_declaration = member
                .child
                .declaration
                .as_ref()
                .expect("completeness checked above");
            let child_enum_projection = member.child.projection_inputs.enum_projection.as_ref();
            let child_initializer_order = initializer_field_order_from_proof(
                &member.child.initializer_proof,
                &member.child.fields,
            );
            let child_context = ClassSourceTextContext {
                source_target: root.source_target,
                initializer_field_order: child_initializer_order.as_deref(),
                declared_methods: member.child.methods.len() as u64,
                member_table: None,
                execution: &member.child.execution,
                enum_projection: child_enum_projection,
                array_helper_indices: Some(&member.child.projection_inputs.omitted_methods),
                member_texts: Some(&member.child.projection_inputs.member_texts),
                array_helper_markers: Some(&member.child.projection_inputs.markers),
                hidden_fields: Some(&member.child.projection_inputs.hidden_fields),
            };
            source_text(
                child_declaration,
                &member.child.fields,
                &member.child.methods,
                &child_context,
            )
            .text
                == member.child.text
        },
        |member| &member.relation.simple_name,
        |member, binary, pool_dotted, dotted, simple| StaticFoldTarget {
            binary,
            pool_dotted,
            dotted,
            simple,
            relation: &member.relation,
        },
    ) {
        Ok(targets) => targets,
        Err(reason) => return Ok(Err(reason)),
    };
    let mut overrides: Vec<(PhysicalMethodId, RecoveryReport)> = Vec::new();
    if !plan.instances.is_empty() {
        let mut affected: Vec<PhysicalMethodId> = plan
            .constructor_sites
            .iter()
            .map(|(method, _)| method)
            .chain(
                plan.instances
                    .iter()
                    .flat_map(|instance| instance.reads.iter().map(|read| &read.method)),
            )
            .chain(
                plan.bridges
                    .iter()
                    .flat_map(|bridge| bridge.call_sites.iter().map(|(method, _)| method)),
            )
            .cloned()
            .collect();
        affected.sort_by_key(|method| format!("{method:?}"));
        affected.dedup();
        let member_targets: Vec<_> = plan
            .instances
            .iter()
            .map(|instance| instance.target.clone())
            .collect();
        for method in &affected {
            budget.poll()?;
            let analyzed = port.analyze_method_ir(method, budget)?;
            merge_execution(execution, analyzed.report().execution.clone());
            if analyzed.report().method != *method
                || !matches!(
                    analyzed.report().execution,
                    ExecutionReport::Complete { .. }
                )
            {
                return Ok(Err(
                    "member fold re-recovery analysis did not complete".to_owned()
                ));
            }
            let facts = recovery_facts(analyzed.ir().declaration(), analyzed.ir().code(), method);
            let captured: Vec<_> = plan
                .instances
                .iter()
                .flat_map(|instance| instance.reads.iter())
                .filter(|read| &read.method == method)
                .cloned()
                .collect();
            let Some(original) = std::iter::once(root)
                .chain(members.iter().map(|member| member.child.as_ref()))
                .flat_map(|owner| &owner.methods)
                .find(|record| record.item.identity == *method)
                .and_then(|record| match &record.outcome {
                    ClassSourceOutcome::Recovered { report, .. } => Some(report),
                    _ => None,
                })
            else {
                return Ok(Err(
                    "member fold has no original recovery selection".to_owned()
                ));
            };
            let recovery = recover_selected_unbound(
                &analyzed,
                &RecoveryRequest::new(
                    analyzed.ir(),
                    &facts,
                    root.source_target,
                    port.environment().runtime.profile.clone(),
                )
                .with_member_inner_targets(&member_targets)
                .with_captured_outer_reads(&captured)
                .with_evidence(original.evidence.requested().clone()),
                budget,
            )?;
            merge_execution(execution, recovery.execution.clone());
            if let Err(reason) = qualify_member_fold_recovery(&recovery, method) {
                return Ok(Err(reason));
            }
            overrides.push((method.clone(), recovery));
        }
    }
    let bridge_rewrite: Vec<(PhysicalMethodId, u32, usize)> = plan
        .bridges
        .iter()
        .enumerate()
        .flat_map(|(index, bridge)| {
            bridge
                .call_sites
                .iter()
                .map(move |(method, bci)| (method.clone(), *bci, index))
        })
        .collect();
    let ctor_removals: Vec<(PhysicalMethodId, u32)> = plan
        .instances
        .iter()
        .map(|instance| {
            (
                instance.capture.constructor.clone(),
                instance.capture.write_bci,
            )
        })
        .collect();
    let bridge_owner_dotted =
        match member_fold_bridge_owner(declaration.item.declaration.this_class.raw()) {
            Ok(name) => name,
            Err(reason) => return Ok(Err(reason)),
        };
    let root_texts = match project_static_fold_owner_texts(
        port,
        root,
        &root_binary,
        &targets,
        &overrides,
        &bridge_rewrite,
        &plan.bridges,
        &bridge_owner_dotted,
        &[],
        None,
        execution,
        budget,
    )? {
        Ok(texts) => texts,
        Err(reason) => return Ok(Err(reason)),
    };
    let fold_targets = targets
        .iter()
        .map(|target| (target.pool_dotted.as_str(), target.simple.as_str()))
        .collect::<Vec<_>>();
    let mut child_texts = Vec::with_capacity(members.len());
    for member in members {
        let child_declaration = member
            .child
            .declaration
            .as_ref()
            .expect("completeness checked above");
        let child_binary = child_declaration
            .item
            .declaration
            .this_class
            .raw()
            .0
            .clone();
        let texts = match project_static_fold_owner_texts(
            port,
            member.child.as_ref(),
            &child_binary,
            &targets,
            &overrides,
            &bridge_rewrite,
            &plan.bridges,
            &bridge_owner_dotted,
            &ctor_removals,
            child_folded_record(&member.relation.child),
            execution,
            budget,
        )? {
            Ok(texts) => texts,
            Err(reason) => return Ok(Err(reason)),
        };
        child_texts.push(texts);
    }
    let prepared = members
        .iter()
        .zip(&child_texts)
        .map(|(member, texts)| {
            let child_declaration = member
                .child
                .declaration
                .as_ref()
                .expect("completeness checked above");
            let instance = plan.instances.iter().find(|instance| {
                instance.relation.child == member.relation.child
                    && instance.relation.simple_name == member.relation.simple_name
            });
            prepared_folded_member(PreparedFoldedMemberInput {
                simple_name: &member.relation.simple_name,
                access_flags: member.relation.access_flags,
                non_sealed: child_non_sealed.contains(&member.relation.child),
                declaration: child_declaration,
                generic_type_parameters: child_parameters(&member.relation.child),
                fields: &member.child.fields,
                field_texts: &texts.fields,
                methods: &member.child.methods,
                method_texts: &texts.methods,
                fold_targets: &fold_targets,
                child_definition: &member.relation.child,
                root_definition: &member.relation.root,
                elision: instance.map(|instance| InstanceMemberElision {
                    capture_field_index: instance.capture.field_index,
                }),
                retained: NestedRetainedTexts {
                    omitted_methods: &member.child.projection_inputs.omitted_methods,
                    markers: &member.child.projection_inputs.markers,
                    member_texts: &member.child.projection_inputs.member_texts,
                    hidden_fields: &member.child.projection_inputs.hidden_fields,
                },
                folded_record: child_folded_record(&member.relation.child),
            })
        })
        .collect::<Vec<_>>();
    let folded = prepared
        .iter()
        .map(PreparedFoldedMember::unit)
        .collect::<Vec<_>>();
    let hidden: Vec<HiddenFoldMethod> = plan
        .bridges
        .iter()
        .filter_map(|bridge| {
            root.methods
                .iter()
                .find(|method| method.item.identity == bridge.method)
                .map(|method| HiddenFoldMethod {
                    index: method.item.index,
                    anchors: root
                        .fields
                        .iter()
                        .find(|field| field.item.index == bridge.field_index)
                        .map(|field| MemberFamilyPhysicalAnchor::Field {
                            field: field.item.identity.clone(),
                            index: bridge.field_index,
                        })
                        .into_iter()
                        .chain([
                            MemberFamilyPhysicalAnchor::MethodPoint {
                                method: bridge.method.clone(),
                                bci: bridge.read_bci,
                            },
                            MemberFamilyPhysicalAnchor::MethodSignature {
                                method: bridge.method.clone(),
                            },
                        ])
                        .collect(),
                })
        })
        .collect();
    let folded_declaration = sealed_base.and_then(|(base, children)| {
        let folded_internals: Vec<&[u8]> = members
            .iter()
            .filter_map(|member| {
                member
                    .child
                    .declaration
                    .as_ref()
                    .map(|decl| decl.item.declaration.this_class.raw().0.as_slice())
            })
            .collect();
        let names: Vec<String> = children
            .iter()
            .map(|child| {
                if folded_internals.contains(&child.internal_name.0.as_slice())
                    && let Some(nested) = &child.nested_name
                {
                    nested.clone()
                } else {
                    child.standalone_name.clone()
                }
            })
            .collect();
        let header = write_proved_sealed_declaration(base, &names)?;
        let mut updated = declaration.clone();
        updated.declaration = header;
        Some(updated)
    });
    let mut staged_body = RecordedRootBody::default();
    let Some(written) = source_text_with_nested_declarations(
        RootClassMembers {
            declaration: folded_declaration.as_ref().unwrap_or(declaration),
            fields: &root.fields,
            field_texts: &root_texts.fields,
            methods: &root.methods,
            method_texts: &root_texts.methods,
        },
        &context,
        RootNestedDeclarations::FoldedSiblings(&folded),
        &hidden,
        Some(&mut staged_body),
    ) else {
        return Ok(Err(
            "member records could not be rendered atomically".to_owned()
        ));
    };
    let spans = baseline_body.as_ref().map_or_else(Vec::new, |old| {
        member_fold_writer_spans(
            RecordedRootSnapshot {
                text: &root.text,
                body: old,
            },
            RecordedRootSnapshot {
                text: &written.text,
                body: &staged_body,
            },
            &root_texts.fields,
            &root_texts.methods,
            baseline_group.start,
            &written.nested_group,
        )
    });
    budget.poll()?;
    let added_output = written
        .text
        .len()
        .saturating_sub(root.text.len())
        .try_into()
        .unwrap_or(u64::MAX);
    budget.charge(CountedBudgetDimension::OutputBytes, added_output)?;
    Ok(Ok((written.text, written.map.records().to_vec(), spans)))
}

/// Re-spell every fold-target reference in one physical class's member texts.
#[allow(clippy::too_many_arguments)]
pub fn project_static_fold_owner_texts<P: NestedFamilyQueryPort>(
    port: &mut P,
    owner: &ClassSourceReport,
    owner_binary: &[u8],
    targets: &[StaticFoldTarget<'_>],
    overrides: &[(PhysicalMethodId, RecoveryReport)],
    bridge_calls: &[(PhysicalMethodId, u32, usize)],
    bridges: &[AccessBridgeProof],
    bridge_owner_dotted: &str,
    ctor_removals: &[(PhysicalMethodId, u32)],
    folded_record: Option<&FoldedRecordUnit>,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<StaticFoldOwnerTexts, String>> {
    let mut staged_fields = Vec::new();
    for field in &owner.fields {
        // Component fields of a folded nested record are omitted by the record header.
        if folded_record
            .is_some_and(|record| record.proved.field_indices.contains(&field.item.index))
        {
            continue;
        }
        let result = project_static_fold_field(
            field.declaration.as_ref(),
            &field.item.descriptor.raw().0,
            &field.item.identity,
            field.item.index,
            &field.markers,
            targets,
            |target| {
                (
                    &target.binary,
                    &target.pool_dotted,
                    &target.simple,
                    &target.relation.root,
                    &target.relation.child,
                )
            },
            |start, end, identity, index, root, child| MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::StaticMemberTypeReference,
                start,
                end,
                anchors: vec![
                    MemberFamilyPhysicalAnchor::Field {
                        field: identity.clone(),
                        index,
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: root.clone(),
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: child.clone(),
                    },
                ],
            },
            |declaration| field_member_text(field, declaration),
            budget,
        )?;
        match result {
            Ok(Some((text, derived))) => staged_fields.push(MemberFamilyMethodText {
                index: field.item.index,
                text,
                derived,
            }),
            Ok(None) => {}
            Err(reason) => return Ok(Err(reason)),
        }
    }
    let mut staged_methods = Vec::new();
    for method in &owner.methods {
        if let Some(record) = folded_record {
            let idx = method.item.index;
            if record.proved.accessor_indices.contains(&idx)
                || idx == record.proved.object_methods.equals_index
                || idx == record.proved.object_methods.hash_code_index
                || idx == record.proved.object_methods.to_string_index
                || matches!(
                    record.proved.canonical_constructor,
                    RecordCanonicalConstructor::Generated(gen_idx) if gen_idx == idx
                )
            {
                continue;
            }
            if matches!(
                record.proved.canonical_constructor,
                RecordCanonicalConstructor::Custom { index, .. } if index == idx
            ) {
                let Some(custom) = record.custom_constructor.as_ref() else {
                    return Ok(Err(
                        "folded record is missing its custom canonical constructor".to_owned(),
                    ));
                };
                if custom.index != idx
                    || custom.body_start > custom.body_end
                    || custom.body_end > custom.text.len()
                {
                    return Ok(Err(
                        "folded record custom canonical constructor range is invalid".to_owned(),
                    ));
                }
                if overrides.iter().any(|(id, _)| *id == method.item.identity)
                    || bridge_calls
                        .iter()
                        .any(|(id, _, _)| *id == method.item.identity)
                    || ctor_removals
                        .iter()
                        .any(|(id, _)| *id == method.item.identity)
                {
                    return Ok(Err(
                        "folded record custom canonical constructor cannot compose with instance-fold edits".to_owned(),
                    ));
                }
                let ClassSourceOutcome::Recovered {
                    report: physical, ..
                } = &method.outcome
                else {
                    return Ok(Err(
                        "folded record custom canonical constructor has no physical recovery"
                            .to_owned(),
                    ));
                };
                let custom_body = &custom.text[custom.body_start..custom.body_end];
                let edits = match scan_static_fold_body_references(
                    targets,
                    |target| (&target.pool_dotted, &target.dotted),
                    &method.item.identity,
                    method.item.index,
                    physical,
                    custom_body,
                    Some(custom.body_segments.as_slice()),
                    |(start, end, bcis)| (*start, *end, bcis.as_slice()),
                    budget,
                )? {
                    Ok(edits) => edits,
                    Err(reason) => return Ok(Err(reason)),
                };
                if !edits.is_empty() {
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
                            "static fold custom record constructor analysis did not complete"
                                .to_owned(),
                        ));
                    }
                    let mut replacements = match prove_static_fold_body_references(
                        analyzed.ir(),
                        method.item.index,
                        edits,
                        |target| {
                            (
                                &target.binary,
                                &target.simple,
                                &target.relation.root,
                                &target.relation.child,
                            )
                        },
                    ) {
                        Ok(replacements) => replacements,
                        Err(reason) => return Ok(Err(reason)),
                    };
                    replacements.sort_by_key(|replacement| replacement.0);
                    if replacements.windows(2).any(|pair| pair[0].1 > pair[1].0) {
                        return Ok(Err(
                            "static fold custom record constructor references overlap".to_owned(),
                        ));
                    }
                    let mut rewritten_body = String::with_capacity(custom_body.len());
                    let mut cursor = 0usize;
                    let mut derived = Vec::with_capacity(replacements.len());
                    for (start, end, simple, anchor_bci, root_def, child_def) in replacements {
                        rewritten_body.push_str(&custom_body[cursor..start]);
                        let derived_start = custom.body_start + rewritten_body.len();
                        rewritten_body.push_str(&simple);
                        let derived_end = custom.body_start + rewritten_body.len();
                        cursor = end;
                        derived.push(MemberFamilyDerivedProjection {
                            kind: MemberFamilyDerivedKind::StaticMemberTypeReference,
                            start: derived_start,
                            end: derived_end,
                            anchors: vec![
                                MemberFamilyPhysicalAnchor::MethodPoint {
                                    method: method.item.identity.clone(),
                                    bci: anchor_bci,
                                },
                                MemberFamilyPhysicalAnchor::ClassDefinition {
                                    definition: root_def,
                                },
                                MemberFamilyPhysicalAnchor::ClassDefinition {
                                    definition: child_def,
                                },
                            ],
                        });
                    }
                    rewritten_body.push_str(&custom_body[cursor..]);
                    let full_text = format!(
                        "{}{}{}",
                        &custom.text[..custom.body_start],
                        rewritten_body,
                        &custom.text[custom.body_end..]
                    );
                    budget.charge(
                        CountedBudgetDimension::OutputBytes,
                        u64::try_from(full_text.len()).unwrap_or(u64::MAX),
                    )?;
                    staged_methods.push(MemberFamilyMethodText {
                        index: method.item.index,
                        text: full_text,
                        derived,
                    });
                }
                continue;
            }
        }
        let ClassSourceOutcome::Recovered {
            report: physical, ..
        } = &method.outcome
        else {
            continue;
        };
        let recovery = overrides
            .iter()
            .find(|(id, _)| *id == method.item.identity)
            .map_or(&**physical, |(_, report)| report);
        let projected_text = owner
            .projection_inputs
            .member_texts
            .iter()
            .find(|projected| projected.member == method.item.index);
        let projected_emission = projected_text.and_then(|projected| projected.emission.as_ref());
        let body_text = match static_fold_body_source(
            &method.item.identity,
            method.item.index,
            recovery,
            projected_text.is_some(),
            projected_emission.map(|e| &e.body),
            overrides,
            bridge_calls,
            ctor_removals,
        ) {
            Ok(text) => text,
            Err(reason) => return Ok(Err(reason)),
        };
        let mut owner_read: Option<(Vec<u8>, Vec<jarde_reader::classfile::MemberHeader>)> = None;
        let edits = match scan_static_fold_body_references(
            targets,
            |target| (&target.pool_dotted, &target.dotted),
            &method.item.identity,
            method.item.index,
            recovery,
            body_text,
            projected_emission.map(|e| e.segments.as_slice()),
            |segment| (segment.start, segment.end, segment.bcis.as_slice()),
            budget,
        )? {
            Ok(edits) => edits,
            Err(reason) => return Ok(Err(reason)),
        };
        let mut declaration_edits = Vec::new();
        if let Some(declaration) = method.declaration.as_ref() {
            for target in targets {
                let descriptor_names = static_fold_declaration_descriptor_names(
                    declaration,
                    &method.item.descriptor.raw().0,
                    &target.binary,
                    budget,
                )?;
                let throws_names = if !descriptor_names {
                    if owner_read.is_none() {
                        let Some((_, read)) = port.resolve_dependency_read_raw(
                            None,
                            owner_binary,
                            execution,
                            budget,
                        )?
                        else {
                            return Ok(Err(
                                "static fold owner re-read did not uniquely resolve".to_owned()
                            ));
                        };
                        let bytes = port.read_bytes(&read).to_vec();
                        let headers = port.read_facts(&read).methods.clone();
                        owner_read = Some((bytes, headers));
                    }
                    let Some((bytes, headers)) = owner_read.as_ref() else {
                        unreachable!("the owner read is established above")
                    };
                    let Some(header) = headers.get(
                        usize::try_from(method.item.index)
                            .expect("a member index is a table position"),
                    ) else {
                        return Ok(Err(
                            "static fold member is missing from its own class read".to_owned()
                        ));
                    };
                    let pool = class_constant_pool(bytes, budget)?;
                    let attributes = declared_member_attributes(bytes, header, &pool, budget)?;
                    attributes
                        .throws_raw
                        .iter()
                        .any(|name| name == &target.binary)
                } else {
                    false
                };
                if let Err(reason) = append_static_fold_declaration_edits(
                    declaration,
                    &target.pool_dotted,
                    &target.simple,
                    target.relation,
                    descriptor_names || throws_names,
                    &mut declaration_edits,
                ) {
                    return Ok(Err(reason));
                }
            }
        }
        let (rewritten_declaration, this_bridge_calls, this_ctor_removal) =
            match prepare_static_fold_method_edits(
                method.declaration.as_ref(),
                declaration_edits,
                &method.item.identity,
                method.item.index,
                edits.is_empty(),
                projected_text.is_some(),
                projected_emission.is_some(),
                overrides,
                bridge_calls,
                ctor_removals,
            ) {
                Ok(Some(ready)) => ready,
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
                    "static fold source reference analysis did not complete".to_owned(),
                ));
            }
            match prove_static_fold_body_references(
                analyzed.ir(),
                method.item.index,
                edits,
                |target| {
                    (
                        &target.binary,
                        &target.simple,
                        &target.relation.root,
                        &target.relation.child,
                    )
                },
            ) {
                Ok(replacements) => replacements,
                Err(reason) => return Ok(Err(reason)),
            }
        } else {
            Vec::new()
        };
        let (text, derived) = match render_static_fold_method(
            &method.item.identity,
            method.item.index,
            recovery,
            body_text,
            projected_emission.is_some(),
            rewritten_declaration.as_deref(),
            method.declaration.as_deref(),
            replacements,
            &this_bridge_calls,
            this_ctor_removal,
            bridges,
            |bridge| (&bridge.method, bridge.source_field_name.as_str()),
            bridge_owner_dotted,
            |text, rewritten, declaration, start, end| match projected_emission {
                Some(emission) => method.projected_body_span(
                    text,
                    declaration,
                    &emission.extra_markers,
                    start,
                    end,
                ),
                None => rewritten.and_then(|r| {
                    member_family_recovered_span_with_declaration(
                        method,
                        r,
                        declaration,
                        start,
                        end,
                    )
                }),
            },
            |start, end, bci, root, child| MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::StaticMemberTypeReference,
                start,
                end,
                anchors: vec![
                    MemberFamilyPhysicalAnchor::MethodPoint {
                        method: method.item.identity.clone(),
                        bci,
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: root.clone(),
                    },
                    MemberFamilyPhysicalAnchor::ClassDefinition {
                        definition: child.clone(),
                    },
                ],
            },
            |start, end, bci, bridge| MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::AccessBridgeCall,
                start,
                end,
                anchors: vec![
                    MemberFamilyPhysicalAnchor::MethodPoint {
                        method: method.item.identity.clone(),
                        bci,
                    },
                    MemberFamilyPhysicalAnchor::MethodSignature {
                        method: bridge.method.clone(),
                    },
                ],
            },
            |end, bci| MemberFamilyDerivedProjection {
                kind: MemberFamilyDerivedKind::HiddenCaptureWrite,
                start: 0,
                end,
                anchors: vec![MemberFamilyPhysicalAnchor::MethodPoint {
                    method: method.item.identity.clone(),
                    bci,
                }],
            },
            |text, rewritten, declaration| match projected_emission {
                Some(emission) => {
                    method.projected_body_method_text(text, declaration, &emission.extra_markers)
                }
                None => rewritten.and_then(|r| {
                    member_family_recovered_method_text_with_declaration(method, r, declaration)
                }),
            },
            budget,
        )? {
            Ok(rendered) => rendered,
            Err(reason) => return Ok(Err(reason)),
        };
        staged_methods.push(MemberFamilyMethodText {
            index: method.item.index,
            text,
            derived,
        });
    }
    Ok(Ok(StaticFoldOwnerTexts {
        fields: staged_fields,
        methods: staged_methods,
    }))
}

/// Locate a unique recovered token span tied to an exact physical method and BCI.
pub fn family_recovery_token_span(
    method: &ClassSourceMethod,
    recovery: &RecoveryReport,
    bci: u32,
    primary_bci: u32,
    needle: &str,
    budget: &mut Budget,
) -> Result<Option<(usize, usize)>> {
    let Some((start, end)) = source_proof_family_recovery_token_span(
        &method.item.identity,
        recovery,
        bci,
        primary_bci,
        needle,
        budget,
    )?
    else {
        return Ok(None);
    };
    Ok(member_family_recovered_span(method, recovery, start, end))
}

/// Whether `root` and `child` match the supported one-variable generic member-family header slice.
pub fn has_supported_generic_member_family_header(
    root: &ClassSourceReport,
    child: &ClassSourceReport,
    root_generic_header: Option<&ClassGenericHeader>,
) -> bool {
    let (Some(root_declaration), Some(child_declaration)) =
        (root.declaration.as_ref(), child.declaration.as_ref())
    else {
        return false;
    };
    let Some(root_generic_header) = root_generic_header else {
        return false;
    };
    supported_generic_member_family_header(
        root_declaration
            .generic_signature
            .as_ref()
            .map(|signature| signature.0.as_slice()),
        root_declaration.generic_refusal.is_some(),
        root_declaration.item.declaration.access_flags,
        root_declaration
            .item
            .declaration
            .super_class
            .as_ref()
            .map(|name| name.raw().0.as_slice()),
        root_declaration.item.declaration.interfaces.is_empty(),
        &root_declaration.item.declaration.this_class.raw().0,
        &root_generic_header.scope.type_parameters,
        child_declaration.generic_signature.is_some(),
        child_declaration.generic_refusal.is_some(),
    )
}

/// Reread class bytes and parsed metadata used to project one family method signature.
pub struct FamilySignatureReread<'a> {
    pub read_bytes: &'a [u8],
    pub read_facts: &'a ClassMemberFacts,
    pub pool: &'a [CpEntryFacts],
    pub scope: &'a [TypeParameterErasure],
}

/// Family-level projection inputs for [`project_family_signature_record`].
pub struct FamilySignatureProjectionContext<'a> {
    pub root: &'a ClassSourceReport,
    pub target: &'a MemberInnerTargetInput,
    pub root_return: bool,
    pub generic_returns: &'a GenericReturnCandidates,
    pub body_proofs: &'a GenericMethodBodyProofs,
    pub signature_dispositions: &'a GenericSignatureDispositions,
}

/// Project one generic family method signature record using the reread class bytes and facts.
pub fn project_family_signature_record(
    record: &mut ClassSourceMethod,
    reread: FamilySignatureReread<'_>,
    context: FamilySignatureProjectionContext<'_>,
    budget: &mut Budget,
) -> Result<MemberFamilyDerivedProjection> {
    let FamilySignatureReread {
        read_bytes,
        read_facts,
        pool,
        scope,
    } = reread;
    let FamilySignatureProjectionContext {
        root,
        target,
        root_return,
        generic_returns,
        body_proofs,
        signature_dispositions,
    } = context;
    let member = read_facts
        .methods
        .get(usize::try_from(record.item.index).unwrap_or(usize::MAX))
        .ok_or_else(|| {
            Error::unsupported(
                "generic_member_family_signature_unproved",
                "method table position is absent on Signature reread",
            )
        })?;
    if member.name.raw().0 != record.item.name.raw().0
        || member.descriptor.raw().0 != record.item.descriptor.raw().0
    {
        return Err(Error::unsupported(
            "generic_member_family_signature_unproved",
            "method identity changed on Signature reread",
        ));
    }
    let class_internal = &read_facts.this_class.raw().0;
    let attributes = declared_member_attributes(read_bytes, member, pool, budget)?;
    let class_superclass = read_facts
        .super_class
        .as_ref()
        .map(|name| name.raw().0.as_slice());
    let class_interfaces = read_facts
        .interfaces
        .iter()
        .map(|name| name.raw().0.clone())
        .collect::<Vec<_>>();
    project_member_family_generic_signature(
        record,
        MemberFamilySignatureInput {
            disposition: signature_dispositions.of(&record.item.identity, record.item.index),
            generic_returns,
            body_proof: body_proofs.of(&record.item.identity, record.item.index),
            member,
            attributes: &attributes,
            target,
            root_return,
            source_target: root.source_target,
        },
        ClassSignatureOwnerContext {
            bytes: read_bytes,
            pool,
            class_internal,
            class_flags: read_facts.access_flags,
            class_superclass,
            class_interfaces: &class_interfaces,
            class_scope: scope,
        },
        budget,
    )?;
    let declaration = record.declaration.as_ref().ok_or_else(|| {
        Error::unsupported(
            "generic_member_family_signature_unproved",
            "projected family method has no declaration",
        )
    })?;
    let mut start = 0usize;
    for annotation in &record.annotations.uses {
        start += 4 + annotation.len() + 1;
    }
    for marker in &record.markers {
        let line = indent(&format!("{marker}\n"), 1);
        if record
            .text
            .get(start..)
            .is_some_and(|rest| rest.starts_with(&line))
        {
            start += line.len();
        } else {
            break;
        }
    }
    start += 4;
    let end = start + declaration.len();
    if record.text.get(start..end) != Some(declaration.as_str()) {
        return Err(Error::unsupported(
            "generic_member_family_signature_unproved",
            "projected method declaration placement is ambiguous",
        ));
    }
    Ok(MemberFamilyDerivedProjection {
        kind: MemberFamilyDerivedKind::MemberGenericSignature,
        start,
        end,
        anchors: vec![
            MemberFamilyPhysicalAnchor::MethodSignature {
                method: record.item.identity.clone(),
            },
            MemberFamilyPhysicalAnchor::ClassDefinition {
                definition: root.class.clone(),
            },
        ],
    })
}

/// Borrowed inputs for proving allocation call sites of a non-static member child.
pub struct MemberCallsProofInput<'a> {
    pub root: &'a ClassSourceReport,
    pub child: &'a ClassSourceReport,
    pub root_name: &'a [u8],
    pub candidate: &'a FamilyRootCandidate,
    pub capture: &'a MemberCaptureProof,
    pub root_generic_header: Option<&'a ClassGenericHeader>,
}

/// Prove every allocation call site of a non-static member child across root and child methods.
pub fn prove_class_source_member_calls<P: NestedFamilyQueryPort>(
    port: &mut P,
    input: MemberCallsProofInput<'_>,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<ClassSourceMemberCalls> {
    let MemberCallsProofInput {
        root,
        child,
        root_name,
        candidate,
        capture,
        root_generic_header,
    } = input;
    use ClassSourceMemberCalls as Calls;
    let root_source =
        match member_family_root_source_name(root_name, &JvmBytes(candidate.child_name.clone())) {
            Ok(source) => source,
            Err(reason) => {
                return Ok(Calls::Refused {
                    reason: reason.to_owned(),
                    sites: Vec::new(),
                    refusals: Vec::new(),
                });
            }
        };
    if capture.constructor.owner != child.class {
        return Ok(Calls::Refused {
            reason: "capture constructor belongs to another physical definition".to_owned(),
            sites: Vec::new(),
            refusals: Vec::new(),
        });
    }
    if [root, child].iter().any(|physical| {
        physical
            .declaration
            .as_ref()
            .is_none_or(|declaration| declaration.generic_refusal.is_some())
    }) || ([root, child].iter().any(|physical| {
        physical
            .declaration
            .as_ref()
            .is_some_and(|declaration| declaration.generic_signature.is_some())
    }) && !has_supported_generic_member_family_header(root, child, root_generic_header))
    {
        return Ok(Calls::Refused {
            reason: "family generic headers do not match the proved one-variable root/member slice"
                .to_owned(),
            sites: Vec::new(),
            refusals: Vec::new(),
        });
    }
    let target = MemberInnerTargetInput {
        definition: child.class.clone(),
        owner: JvmBytes(candidate.child_name.clone()),
        outer: JvmBytes(root_name.to_vec()),
        simple_name: candidate.simple_name.clone(),
        constructor_descriptor: capture.constructor.descriptor.clone(),
        capture_field: capture.field_name.clone(),
        generic_diamond: false,
        source_type_path: vec![
            source_type_path_segment(
                &root.class,
                &JvmBytes(root_name.to_vec()),
                root_source.clone(),
                root_generic_header.map_or(0, |header| header.scope.type_parameters.len()),
                None,
                true,
            ),
            source_type_path_segment(
                &child.class,
                &JvmBytes(candidate.child_name.clone()),
                format!("{root_source}.{}", candidate.simple_name),
                0,
                Some(JvmBytes(root_name.to_vec())),
                false,
            ),
        ],
    };
    let targets = [target];
    let mut sites = Vec::new();
    let mut refusals = Vec::new();
    for physical in [root, child] {
        for method in &physical.methods {
            match &method.outcome {
                ClassSourceOutcome::Recovered { .. } => {}
                ClassSourceOutcome::NoBody => continue,
                _ => {
                    return Ok(Calls::Refused {
                        reason: "a family method with unknown body prevents a complete call census"
                            .to_owned(),
                        sites,
                        refusals,
                    });
                }
            }
            if let Err(error) = budget.poll() {
                merge_execution(execution, stop_execution(&error, budget));
                return Ok(Calls::Refused {
                    reason: "member call scan stopped".to_owned(),
                    sites,
                    refusals,
                });
            }
            let caller = method.item.identity.clone();
            if caller.owner != root.class && caller.owner != child.class {
                return Ok(Calls::Refused {
                    reason: "candidate caller is outside the proved source family".to_owned(),
                    sites,
                    refusals,
                });
            }
            let analyzed = match port.analyze_method_ir(&caller, budget) {
                Ok(analyzed) => analyzed,
                Err(error) => {
                    merge_execution(execution, stop_execution(&error, budget));
                    return Ok(Calls::Refused {
                        reason: "member call analysis stopped".to_owned(),
                        sites,
                        refusals,
                    });
                }
            };
            merge_execution(execution, analyzed.report().execution.clone());
            if analyzed.report().method != caller
                || !matches!(
                    analyzed.report().execution,
                    ExecutionReport::Complete { .. }
                )
            {
                return Ok(Calls::Refused {
                    reason: "member call analysis did not complete".to_owned(),
                    sites,
                    refusals,
                });
            }
            let Some(code) = analyzed.ir().code() else {
                return Ok(Calls::Refused {
                    reason: "recovered family method has no complete bytecode".to_owned(),
                    sites,
                    refusals,
                });
            };
            let mut allocations = Vec::new();
            for instruction in &code.instructions {
                if let Err(error) = budget.charge(CountedBudgetDimension::AnalysisSteps, 1) {
                    merge_execution(execution, stop_execution(&error, budget));
                    return Ok(Calls::Refused {
                        reason: "member allocation scan stopped".to_owned(),
                        sites,
                        refusals,
                    });
                }
                if instruction.opcode == 0xbb
                    && instruction.constant_pool_index.is_some_and(|index| {
                        cp_class_name(analyzed.ir().constant_pool(), index)
                            .is_ok_and(|name| name.0 == candidate.child_name)
                    })
                {
                    allocations.push(instruction.bci);
                }
            }
            if allocations.is_empty() {
                continue;
            }
            let facts = recovery_facts(analyzed.ir().declaration(), Some(code), &caller);
            let proof_request = RecoveryRequest::new(
                analyzed.ir(),
                &facts,
                root.source_target,
                port.environment().runtime.profile.clone(),
            )
            .with_member_inner_targets(&targets)
            .with_evidence(RecoveryEvidenceRequest::essential());
            let recovery = recover_selected_unbound(&analyzed, &proof_request, budget)?;
            merge_execution(execution, recovery.execution.clone());
            if !matches!(recovery.execution, ExecutionReport::Complete { .. })
                || !recovery.produced()
            {
                return Ok(Calls::Refused {
                    reason: "member call new@1 proof did not complete".to_owned(),
                    sites,
                    refusals,
                });
            }
            for head in allocations {
                let Some(record) = recovery
                    .projection_allocations()
                    .iter()
                    .find(|record| record.head == head && record.class.0 == candidate.child_name)
                else {
                    refusals.push(MemberCallRefusal {
                        caller: caller.clone(),
                        allocation_bci: head,
                        reason: "new@1 did not publish this child allocation".to_owned(),
                    });
                    continue;
                };
                match prove_family_call_site(
                    &caller,
                    analyzed.ir(),
                    record,
                    &capture.constructor,
                    &candidate.child_name,
                    &root.class,
                    root_name,
                ) {
                    Ok(site) => sites.push(site),
                    Err(reason) => refusals.push(MemberCallRefusal {
                        caller: caller.clone(),
                        allocation_bci: head,
                        reason,
                    }),
                }
            }
        }
    }
    if refusals.is_empty() {
        Ok(Calls::Proved { sites })
    } else {
        Ok(Calls::Refused {
            reason: "one or more family member allocations lack a closed new@1 proof".to_owned(),
            sites,
            refusals,
        })
    }
}
