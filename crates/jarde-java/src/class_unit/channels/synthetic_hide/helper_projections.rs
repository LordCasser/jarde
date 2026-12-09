//! Array-constructor helper and lambda-companion staging, aliasing, inlining, and omission.

use jarde_jvm::ir::Quality;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{ClassMemberFacts, MemberHeader};
use jarde_reader::model::{
    Diagnostic, ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId, Provenance,
};

use crate::RecoveryContent;
use crate::ast::LambdaBody;
use crate::bridge::ClassSourceBridgeCandidate;
use crate::class_unit::channels::synthetic_hide::{
    ArrayHelperUseScan, CachedClosedJarReferences, ClosedJarReferenceWithhold, LambdaHelperUseSite,
    RawMethodCall, RawMethodReference, SameClassMemberUses, SameClassScanOutcome,
    array_helper_census_refusal, array_helper_may_omit, lambda_companion_may_hide,
    lambda_helper_census_refusal, lambda_helper_refusal_diagnostic, same_raw_target,
    staged_companion_alias_taken,
};
use crate::class_unit::plan::{
    CandidatePlan, Declaration, Edit, HiddenRendering, ProjectionKind, RelatedUses, Slot,
    UseDisposition, UseScope, UseSite, member_slots_plan, method_bci_origin,
    method_signature_origin,
};
use crate::class_unit::source_model::{
    ClassSourceBodySegment, ClassSourceMethod, ClassSourceOutcome,
};
use crate::class_unit::{
    code_shell, ends_the_request, merge_execution, stop_diagnostic, stop_execution,
};
use crate::facts::{CallTarget, InvokeKind, display_jvm_bytes};
use crate::generic_source_proof::MemberUseScan;
use crate::names::method_declaration_name;
use crate::pass::SourceTarget;
use crate::report::{
    AnonymousAllocationScan, ClassSourceArrayConstructorCandidate, ClassSourceCandidates,
    ClassSourceInvokeKey, ClassSourceLambdaHelperCandidate, ClassSourceLambdaInline,
    ClassSourceLambdaSiteEdit, ClassSourceMethodAst, GenericConstructorCandidate,
    class_source_parameter_names, emit_class_source_array_constructors,
    emit_class_source_lambda_member, emit_class_source_method_artifact,
    plan_class_source_lambda_inline,
};
use crate::source_proof::{ClassSourceEnumSwitchProof, enum_projection_stop_error};

/// Which first-pass helper boundary produced a deferred [`StagedHelperDraft`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HelperDraftKind {
    ArrayConstructorHelper,
    LambdaCompanion,
}

/// One staged array-helper or lambda-companion draft held until the late first-pass commit check.
pub struct StagedHelperDraft {
    pub kind: HelperDraftKind,
    pub helper_indices: Vec<u64>,
    pub member_indices: Vec<u64>,
    pub candidate: CandidatePlan<()>,
}

/// Shared mutable staging buffers updated by array-constructor and lambda-companion channels.
pub struct HelperProjectionOutput<'a> {
    pub array_projection_method_texts: &'a mut Vec<(u64, String)>,
    pub array_original_member_texts: &'a mut Vec<(u64, String)>,
    pub array_helper_method_indices: &'a mut Vec<u64>,
    pub array_projection_markers: &'a mut Vec<String>,
    pub array_projection_members: &'a mut Vec<(u64, Vec<u64>)>,
    pub staged_member_emissions:
        &'a mut Vec<(u64, String, Vec<String>, Vec<ClassSourceBodySegment>)>,
    pub helper_drafts: &'a mut Vec<StagedHelperDraft>,
    pub same_class_member_uses: &'a mut SameClassMemberUses,
    pub closed_jar_references: &'a mut Option<CachedClosedJarReferences>,
    pub execution: &'a mut ExecutionReport,
    pub diagnostics: &'a mut Vec<Diagnostic>,
}

/// Retained per-method AST bundle passed to lambda companion staging.
pub type HelperMethodAst = (
    PhysicalMethodId,
    ClassSourceMethodAst,
    Option<GenericConstructorCandidate>,
    Option<AnonymousAllocationScan>,
);

/// Shared read-only class facts for staging synthetic helper projections.
pub struct HelperProjectionInput<'a> {
    pub definition: &'a PhysicalDefinitionId,
    pub class_facts: &'a ClassMemberFacts,
    pub methods: &'a [ClassSourceMethod],
    pub accumulated_candidates: &'a ClassSourceCandidates,
    pub array_helper_use_runs: &'a [ArrayHelperUseScan],
    pub member_use_scans: &'a [MemberUseScan],
    pub selected_scope_is_closed_jar: bool,
    pub class_provenance: Option<Provenance>,
}

/// Stage array-constructor helper projections and closed-jar helper omissions.
pub(crate) fn stage_array_constructor_projections<FScan, FClosedJar>(
    input: HelperProjectionInput<'_>,
    enum_switch_proofs: &[ClassSourceEnumSwitchProof],
    bridge_candidate_runs: &[ClassSourceBridgeCandidate],
    out: &mut HelperProjectionOutput<'_>,
    mut collect_member_uses: FScan,
    mut check_closed_jar_references: FClosedJar,
    budget: &mut Budget,
) where
    FScan: FnMut(&[MemberUseScan], bool, &mut Budget) -> SameClassScanOutcome,
    FClosedJar:
        FnMut(&mut Budget) -> crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck,
{
    let HelperProjectionInput {
        definition,
        class_facts,
        methods,
        accumulated_candidates,
        array_helper_use_runs,
        member_use_scans,
        selected_scope_is_closed_jar,
        class_provenance,
    } = input;
    let Some(array_constructor_candidate_runs) =
        accumulated_candidates.array_constructors.as_deref()
    else {
        return;
    };
    if array_constructor_candidate_runs.is_empty() {
        return;
    }
    let mut array_projection_stopped = false;
    let mut by_helper: Vec<(PhysicalMethodId, Vec<ClassSourceArrayConstructorCandidate>)> =
        Vec::new();
    for candidate in array_constructor_candidate_runs.iter().cloned() {
        if let Some((_, sites)) = by_helper
            .iter_mut()
            .find(|(helper, _)| *helper == candidate.helper)
        {
            sites.push(candidate);
        } else {
            by_helper.push((candidate.helper.clone(), vec![candidate]));
        }
    }
    for (helper, candidates) in by_helper {
        if array_projection_stopped {
            break;
        }
        let census =
            array_helper_census_refusal(&candidates[0], &candidates, array_helper_use_runs, budget);
        let refusal = match census {
            Ok(refusal) => refusal,
            Err(error) => {
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                break;
            }
        };
        if refusal.is_some() {
            continue;
        }
        let collides_with_enum_switch = candidates.iter().any(|candidate| {
            enum_switch_proofs
                .iter()
                .any(|proof| proof.projected && proof.member == candidate.member)
        });
        let collides_with_bridge = candidates.iter().any(|candidate| {
            bridge_candidate_runs
                .iter()
                .any(|bridge| bridge.presented && bridge.member.as_ref() == Some(&candidate.member))
        });
        if collides_with_enum_switch || collides_with_bridge {
            continue;
        }
        let mut helper_members = methods
            .iter()
            .filter(|method| method.item.identity == helper);
        let Some(helper_method) = helper_members.next() else {
            continue;
        };
        if helper_members.next().is_some() {
            continue;
        }
        let mut candidate_by_member: Vec<(PhysicalMethodId, ClassSourceArrayConstructorCandidate)> =
            Vec::new();
        for candidate in candidates {
            if let Some((_, grouped)) = candidate_by_member
                .iter_mut()
                .find(|(member, _)| *member == candidate.member)
            {
                grouped.sites.extend(candidate.sites);
            } else {
                candidate_by_member.push((candidate.member.clone(), candidate));
            }
        }
        let mut staged = Vec::new();
        let mut staged_sites: Vec<(PhysicalMethodId, Vec<u32>)> = Vec::new();
        let mut accepted = true;
        for (member, candidate) in candidate_by_member {
            let mut member_matches = methods
                .iter()
                .enumerate()
                .filter(|(_, method)| method.item.identity == member);
            let Some((method_index, method)) = member_matches.next() else {
                accepted = false;
                break;
            };
            if member_matches.next().is_some() {
                accepted = false;
                break;
            }
            let ClassSourceOutcome::Recovered { report, analysis } = &method.outcome else {
                accepted = false;
                break;
            };
            if !matches!(analysis.execution, ExecutionReport::Complete { .. })
                || !report.outcome.produced()
                || report.quality != Quality::Structured
                || !report.fallbacks.is_empty()
            {
                accepted = false;
                break;
            }
            let projected_body = match emit_class_source_array_constructors(
                &candidate,
                method.declaration.as_deref(),
                budget,
            ) {
                Ok(Some(text)) => text,
                Ok(None) => {
                    accepted = false;
                    break;
                }
                Err(stop) => {
                    let error = enum_projection_stop_error(
                        stop,
                        "array-constructor projection",
                        "array_constructor_projection_stopped",
                    );
                    merge_execution(out.execution, stop_execution(&error, budget));
                    out.diagnostics
                        .push(stop_diagnostic(&error, class_provenance.clone()));
                    accepted = false;
                    array_projection_stopped = true;
                    break;
                }
            };
            let marker = format!(
                "// jarde: projected {} array-constructor site(s) at {:?} from exact helper {:?}",
                candidate.sites.len(),
                candidate
                    .sites
                    .iter()
                    .map(|site| site.use_site)
                    .collect::<Vec<_>>(),
                helper.name,
            );
            let Some(full_text) = method.array_projection_text(&projected_body, marker) else {
                accepted = false;
                break;
            };
            if let Err(error) = budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(full_text.len()).unwrap_or(u64::MAX),
            ) {
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                accepted = false;
                array_projection_stopped = true;
                break;
            }
            staged.push((method_index, method.item.index, full_text));
            staged_sites.push((
                member,
                candidate.sites.iter().map(|site| site.use_site).collect(),
            ));
        }
        let overlaps_existing = staged.iter().any(|(_, member_index, _)| {
            out.array_projection_members
                .iter()
                .any(|(_, members)| members.contains(member_index))
        });
        let helper_omission_proved = if !(accepted && !staged.is_empty() && !overlaps_existing) {
            false
        } else if ends_the_request(out.execution) {
            array_projection_stopped = true;
            false
        } else {
            if matches!(out.same_class_member_uses, SameClassMemberUses::Unknown) {
                match collect_member_uses(member_use_scans, false, budget) {
                    SameClassScanOutcome::Ready {
                        scans,
                        bootstrap_captured,
                    } => {
                        *out.same_class_member_uses = SameClassMemberUses::Ready {
                            scans,
                            bootstrap_captured,
                        };
                    }
                    SameClassScanOutcome::Incomplete => {
                        *out.same_class_member_uses = SameClassMemberUses::Incomplete;
                    }
                    SameClassScanOutcome::Stopped {
                        execution: stop,
                        diagnostics: scan_diagnostics,
                    } => {
                        merge_execution(out.execution, stop);
                        out.diagnostics.extend(scan_diagnostics);
                        *out.same_class_member_uses = SameClassMemberUses::Incomplete;
                        array_projection_stopped = true;
                    }
                }
            }
            match out.same_class_member_uses {
                SameClassMemberUses::Ready { scans, .. } if !array_projection_stopped => {
                    let allowed = staged_sites
                        .iter()
                        .flat_map(|(caller, sites)| {
                            sites
                                .iter()
                                .copied()
                                .map(|use_site| (caller.clone(), use_site))
                        })
                        .collect::<Vec<_>>();
                    array_helper_may_omit(scans, &class_facts.this_class.raw().0, &helper, &allowed)
                }
                _ => false,
            }
        };
        if helper_omission_proved
            && selected_scope_is_closed_jar
            && out.closed_jar_references.is_none()
        {
            match check_closed_jar_references(budget) {
                crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck::Present => {
                    *out.closed_jar_references = Some(CachedClosedJarReferences::Present);
                }
                crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck::Withhold(
                    reason,
                ) => {
                    *out.closed_jar_references = Some(CachedClosedJarReferences::Withhold(reason));
                }
                crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck::Stopped {
                    execution: stopped,
                    diagnostics: stopped_diagnostics,
                } => {
                    merge_execution(out.execution, *stopped);
                    out.diagnostics.extend(stopped_diagnostics);
                    array_projection_stopped = true;
                }
            }
        }
        let omit_helper = helper_omission_proved
            && selected_scope_is_closed_jar
            && matches!(
                out.closed_jar_references,
                Some(CachedClosedJarReferences::Present)
            );
        if omit_helper {
            let marker = format!(
                "// jarde: omitted physical helper {:?} after proving all same-class uses are projected",
                helper.name,
            );
            if let Err(error) = budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(marker.len()).unwrap_or(u64::MAX),
            ) {
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                array_projection_stopped = true;
            } else {
                out.array_projection_method_texts
                    .extend(staged.iter().map(|(_, index, text)| (*index, text.clone())));
                out.array_helper_method_indices
                    .push(helper_method.item.index);
                out.array_projection_markers.push(marker.clone());
                let member_indices: Vec<u64> = staged
                    .iter()
                    .map(|(method_index, member_index, _)| {
                        out.array_original_member_texts
                            .push((*member_index, methods[*method_index].text.clone()));
                        *member_index
                    })
                    .collect();
                out.array_projection_members
                    .push((helper_method.item.index, member_indices.clone()));
                let mut edits = Vec::new();
                let mut sites = Vec::new();
                let mut origins = vec![method_signature_origin(&helper_method.item.identity)];
                for (caller, bcis) in &staged_sites {
                    let Some(method) = methods
                        .iter()
                        .find(|method| method.item.identity == *caller)
                    else {
                        continue;
                    };
                    let call_origins = bcis
                        .iter()
                        .copied()
                        .map(|bci| method_bci_origin(caller, bci))
                        .collect::<Vec<_>>();
                    origins.extend(call_origins.iter().cloned());
                    edits.push(Edit::Write {
                        slot: Slot::MethodBody {
                            id: caller.clone(),
                            index: method.item.index,
                        },
                        payload: (),
                        compose: None,
                        origins: call_origins,
                    });
                    for bci in bcis {
                        sites.push(UseSite::MethodPoint {
                            caller: caller.clone(),
                            bci: *bci,
                            disposition: UseDisposition::Rewritten,
                        });
                    }
                }
                edits.push(Edit::Hide {
                    target: Declaration::Method {
                        id: helper_method.item.identity.clone(),
                        index: helper_method.item.index,
                    },
                    rendering: HiddenRendering::Omitted,
                    origins: vec![method_signature_origin(&helper_method.item.identity)],
                });
                edits.push(Edit::Marker {
                    line: marker.clone(),
                    origins: vec![method_signature_origin(&helper_method.item.identity)],
                });
                out.helper_drafts.push(StagedHelperDraft {
                    kind: HelperDraftKind::ArrayConstructorHelper,
                    helper_indices: vec![helper_method.item.index],
                    member_indices,
                    candidate: member_slots_plan(
                        ProjectionKind::ArrayConstructorHelper,
                        Declaration::Method {
                            id: helper_method.item.identity.clone(),
                            index: helper_method.item.index,
                        },
                        RelatedUses::Closed {
                            scope: UseScope::CurrentClass(definition.clone()),
                            sites,
                        },
                        Vec::new(),
                        edits,
                        true,
                    ),
                });
            }
        }
    }
}

/// Stage lambda-companion inline, rename, direct-call rewrite, and closed-jar omission drafts.
pub fn stage_lambda_companion_projections<FScan, FClosedJar>(
    input: HelperProjectionInput<'_>,
    method_asts: &[HelperMethodAst],
    source_target: SourceTarget,
    out: &mut HelperProjectionOutput<'_>,
    mut collect_member_uses: FScan,
    mut check_closed_jar_references: FClosedJar,
    budget: &mut Budget,
) where
    FScan: FnMut(&[MemberUseScan], bool, &mut Budget) -> SameClassScanOutcome,
    FClosedJar:
        FnMut(&mut Budget) -> crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck,
{
    let HelperProjectionInput {
        definition,
        class_facts,
        methods,
        accumulated_candidates,
        array_helper_use_runs,
        member_use_scans,
        selected_scope_is_closed_jar,
        class_provenance,
    } = input;
    let relevant_lambda_headers: Vec<_> = class_facts
        .methods
        .iter()
        .filter(|member| {
            member.name.raw().0.starts_with(b"lambda$")
                && member.access_flags & 0x1000 != 0
                && code_shell(member).is_some()
        })
        .collect();
    if relevant_lambda_headers.is_empty() {
        return;
    }
    let lambda_helper_candidate_runs: &[ClassSourceLambdaHelperCandidate] = accumulated_candidates
        .lambda_helpers
        .as_deref()
        .unwrap_or(&[]);
    let mut lambda_projection_stopped = false;
    let owned_candidates: Vec<_> = lambda_helper_candidate_runs
        .iter()
        .filter(|candidate| {
            relevant_lambda_headers.iter().any(|header| {
                candidate.owns_declaration(
                    class_facts.this_class.raw(),
                    header,
                    &class_facts.attributes,
                )
            })
        })
        .cloned()
        .collect();
    let all_owned = relevant_lambda_headers.iter().all(|header| {
        owned_candidates.iter().any(|candidate| {
            candidate.owns_declaration(
                class_facts.this_class.raw(),
                header,
                &class_facts.attributes,
            )
        })
    });
    if !all_owned {
        for header in &relevant_lambda_headers {
            let has_exact_handle = owned_candidates.iter().any(|candidate| {
                candidate.owns_declaration(
                    class_facts.this_class.raw(),
                    header,
                    &class_facts.attributes,
                )
            });
            if !has_exact_handle {
                let flags_mismatch = lambda_helper_candidate_runs.iter().any(|candidate| {
                    candidate.helper_owner == class_facts.this_class.raw().clone()
                        && candidate.helper.name == *header.name.raw()
                        && candidate.helper.descriptor == *header.descriptor.raw()
                });
                out.diagnostics.push(lambda_helper_refusal_diagnostic(
                    &String::from_utf8_lossy(&header.name.raw().0),
                    None,
                    if flags_mismatch {
                        "synthetic helper access flags disagree with private/synthetic status or exact implementation handle kind"
                    } else {
                        "synthetic helper has no exact supported owned LambdaMetafactory site"
                    },
                    class_provenance.clone(),
                ));
            }
        }
        return;
    }
    let mut by_helper: Vec<(PhysicalMethodId, Vec<ClassSourceLambdaHelperCandidate>)> = Vec::new();
    for candidate in owned_candidates {
        if let Some((_, grouped)) = by_helper
            .iter_mut()
            .find(|(helper, _)| *helper == candidate.helper)
        {
            grouped.push(candidate);
        } else {
            by_helper.push((candidate.helper.clone(), vec![candidate]));
        }
    }
    enum CompanionRetention {
        Omit,
        Alias { name: String, declaration: String },
    }
    struct CompanionProjection {
        helper: PhysicalMethodId,
        helper_vec_index: usize,
        caller_vec_index: usize,
        retention: CompanionRetention,
        edit: ClassSourceLambdaSiteEdit,
        note: String,
        direct_calls: Vec<CompanionDirectCall>,
    }
    #[derive(Clone)]
    struct CompanionDirectCall {
        caller_vec_index: usize,
        bcis: Vec<u32>,
        aliased_ast: ClassSourceMethodAst,
    }
    fn invoke_kind(opcode: u8) -> Option<InvokeKind> {
        match opcode {
            0xb6 => Some(InvokeKind::Virtual),
            0xb7 => Some(InvokeKind::Special),
            0xb8 => Some(InvokeKind::Static),
            0xb9 => Some(InvokeKind::Interface),
            _ => None,
        }
    }
    fn companion_alias(
        helper: &PhysicalMethodId,
        helper_method: &ClassSourceMethod,
        declared: &[MemberHeader],
        projections: &[CompanionProjection],
    ) -> std::result::Result<(String, String), &'static str> {
        let (declared_name, _) = method_declaration_name(&helper.name);
        let new_name = format!("{declared_name}$jarde");
        let Some(renamed) = helper_method.renamed_declaration(&declared_name, &new_name) else {
            return Err(
                "the companion's declaration does not name it exactly once, so no rename is made",
            );
        };
        let raw_new_name = JvmBytes::from_unicode(&new_name);
        let taken = declared.iter().any(|member| {
            member.name.raw() == &raw_new_name
                || method_declaration_name(member.name.raw()).0 == new_name
        }) || staged_companion_alias_taken(
            projections
                .iter()
                .filter_map(|projection| match &projection.retention {
                    CompanionRetention::Alias { name, .. } => {
                        Some((name.as_str(), &projection.helper))
                    }
                    CompanionRetention::Omit => None,
                }),
            helper,
            &new_name,
        );
        if taken {
            return Err("the renamed companion name is already declared or staged in this class");
        }
        Ok((renamed, new_name))
    }
    let mut projections: Vec<CompanionProjection> = Vec::new();
    for (helper, candidates) in &by_helper {
        if lambda_projection_stopped {
            break;
        }
        let helper_name = display_jvm_bytes(&helper.name);
        let Some((helper_vec_index, helper_method)) = methods
            .iter()
            .enumerate()
            .find(|(_, method)| method.item.identity == *helper)
        else {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &helper_name,
                candidates.first().map(|candidate| candidate.use_site),
                "the helper's own member record is absent from the presentation",
                class_provenance.clone(),
            ));
            continue;
        };
        if out
            .array_projection_members
            .iter()
            .any(|(index, _)| *index == helper_method.item.index)
        {
            continue;
        }
        let helper_target = RawMethodReference {
            owner: candidates[0].helper_owner.clone(),
            name: helper.name.clone(),
            descriptor: helper.descriptor.clone(),
        };
        let direct_calls: Vec<(usize, &RawMethodCall)> = array_helper_use_runs
            .iter()
            .filter(|scan| scan.complete)
            .filter_map(|scan| {
                let caller = scan.member.as_ref()?;
                let vec_index = methods
                    .iter()
                    .position(|method| method.item.identity == *caller)?;
                Some(
                    scan.direct_calls
                        .iter()
                        .filter(|call| same_raw_target(&call.target, &helper_target))
                        .map(move |call| (vec_index, call)),
                )
            })
            .flatten()
            .collect();
        let mut direct_call_rewrites: Vec<CompanionDirectCall> = Vec::new();
        let mut direct_refused = false;
        if !direct_calls.is_empty() && candidates.len() == 1 {
            let mut by_caller: Vec<(usize, Vec<&RawMethodCall>)> = Vec::new();
            for (vec_index, call) in &direct_calls {
                match by_caller.iter_mut().find(|(index, _)| index == vec_index) {
                    Some((_, calls)) => calls.push(call),
                    None => by_caller.push((*vec_index, vec![call])),
                }
            }
            'caller: for (caller_vec_index, calls) in by_caller {
                let use_site = candidates[0].use_site;
                let mut refuse = |reason: &str| {
                    out.diagnostics.push(lambda_helper_refusal_diagnostic(
                        &helper_name,
                        Some(use_site),
                        reason,
                        class_provenance.clone(),
                    ))
                };
                if methods[caller_vec_index].item.identity == candidates[0].member {
                    refuse(
                        "the arrow's own member also calls the companion directly, which one re-emission cannot carry; the physical presentation is kept",
                    );
                    direct_refused = true;
                    break 'caller;
                }
                let Some(ast) = method_asts
                    .iter()
                    .find(|(member, _, _, _)| member == &methods[caller_vec_index].item.identity)
                    .map(|(_, ast, _, _)| ast)
                else {
                    refuse(
                        "a direct caller has no complete same-run AST, so its call cannot be renamed; the physical presentation is kept",
                    );
                    direct_refused = true;
                    break 'caller;
                };
                let Some(keys) = calls
                    .iter()
                    .map(|call| {
                        let kind = invoke_kind(call.opcode)?;
                        Some(ClassSourceInvokeKey {
                            call_bci: call.bci,
                            opcode: call.opcode,
                            target: CallTarget::from_raw(
                                kind,
                                call.target.owner.clone(),
                                call.target.name.clone(),
                                call.target.descriptor.clone(),
                                call.interface,
                            ),
                        })
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    refuse(
                        "an ordinary reference to the companion is not a call opcode this presentation renames; the physical presentation is kept",
                    );
                    direct_refused = true;
                    break 'caller;
                };
                match candidates[0].project_direct_invoke_aliases(ast, &keys, budget) {
                    Ok(Some(aliased_ast)) => direct_call_rewrites.push(CompanionDirectCall {
                        caller_vec_index,
                        bcis: calls.iter().map(|call| call.bci).collect(),
                        aliased_ast,
                    }),
                    Ok(None) => {
                        refuse(
                            "an ordinary call of the companion is not proved at its physical coordinate in the caller's same-run AST, so the physical presentation is kept",
                        );
                        direct_refused = true;
                        break 'caller;
                    }
                    Err(stop) => {
                        let error = enum_projection_stop_error(
                            stop,
                            "lambda helper direct-call projection",
                            "lambda_helper_projection_stopped",
                        );
                        merge_execution(out.execution, stop_execution(&error, budget));
                        out.diagnostics
                            .push(stop_diagnostic(&error, class_provenance.clone()));
                        lambda_projection_stopped = true;
                        break 'caller;
                    }
                }
            }
        }
        if lambda_projection_stopped {
            break;
        }
        if direct_refused || !direct_calls.is_empty() && candidates.len() != 1 {
            if !direct_refused {
                out.diagnostics.push(lambda_helper_refusal_diagnostic(
                    &helper_name,
                    candidates.first().map(|candidate| candidate.use_site),
                    "the companion serves several lambda sites and is also called directly; the physical presentation is kept",
                    class_provenance.clone(),
                ));
            }
            continue;
        }
        let census_without_direct: Vec<ArrayHelperUseScan> = if direct_calls.is_empty() {
            Vec::new()
        } else {
            array_helper_use_runs
                .iter()
                .cloned()
                .map(|mut scan| {
                    scan.direct_calls
                        .retain(|call| !same_raw_target(&call.target, &helper_target));
                    scan
                })
                .collect()
        };
        let census_scans: &[ArrayHelperUseScan] = if direct_calls.is_empty() {
            array_helper_use_runs
        } else {
            &census_without_direct
        };
        let census_sites = candidates
            .iter()
            .map(|candidate| LambdaHelperUseSite {
                member: candidate.member.clone(),
                helper: RawMethodReference {
                    owner: candidate.helper_owner.clone(),
                    name: candidate.helper.name.clone(),
                    descriptor: candidate.helper.descriptor.clone(),
                },
                bootstrap_index: candidate.bootstrap_index,
                implementation_index: candidate.implementation_index,
                use_site: candidate.use_site,
                site_cp: candidate.site_cp,
            })
            .collect::<Vec<_>>();
        let refusal = match lambda_helper_census_refusal(&census_sites, census_scans, budget) {
            Ok(refusal) => refusal,
            Err(error) => {
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                lambda_projection_stopped = true;
                break;
            }
        };
        if let Some(reason) = refusal {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &helper_name,
                candidates.first().map(|candidate| candidate.use_site),
                &reason,
                class_provenance.clone(),
            ));
            continue;
        }
        if candidates.len() != 1 {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &helper_name,
                candidates.first().map(|candidate| candidate.use_site),
                &format!(
                    "the companion serves {} lambda sites; the physical presentation is kept",
                    candidates.len()
                ),
                class_provenance.clone(),
            ));
            continue;
        }
        let candidate = &candidates[0];
        let Some((caller_vec_index, caller_method)) = methods
            .iter()
            .enumerate()
            .find(|(_, method)| method.item.identity == candidate.member)
        else {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &helper_name,
                Some(candidate.use_site),
                "the site's own member record is absent from the presentation",
                class_provenance.clone(),
            ));
            continue;
        };
        if out.array_projection_members.iter().any(|(_, members)| {
            members.contains(&caller_method.item.index)
                || members.contains(&helper_method.item.index)
        }) {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &helper_name,
                Some(candidate.use_site),
                "the site's member is already covered by an array-constructor projection",
                class_provenance.clone(),
            ));
            continue;
        }
        let Some(helper_ast) = method_asts
            .iter()
            .find(|(member, _, _, _)| member == helper)
            .map(|(_, ast, _, _)| ast)
        else {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &helper_name,
                Some(candidate.use_site),
                "complete same-run helper AST is absent",
                class_provenance.clone(),
            ));
            continue;
        };
        let caller_parameter_names: Vec<Option<String>> = method_asts
            .iter()
            .find(|(member, _, _, _)| member == &candidate.member)
            .map(|(_, ast, _, _)| class_source_parameter_names(ast))
            .unwrap_or_default();
        let plan = match plan_class_source_lambda_inline(
            candidate,
            helper_ast,
            &caller_parameter_names,
            budget,
        ) {
            Ok(plan) => plan,
            Err(stop) => {
                out.diagnostics.push(lambda_helper_refusal_diagnostic(
                    &helper_name,
                    Some(candidate.use_site),
                    &format!("the inline projection stopped before atomic commit: {stop:?}"),
                    class_provenance.clone(),
                ));
                let error = enum_projection_stop_error(
                    stop,
                    "lambda helper projection",
                    "lambda_helper_projection_stopped",
                );
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                lambda_projection_stopped = true;
                break;
            }
        };
        let block_body_admitted = |plan: &ClassSourceLambdaInline| {
            matches!(plan.body, LambdaBody::Block(_))
                && matches!(
                    &helper_method.outcome,
                    ClassSourceOutcome::Recovered { report, .. }
                        if report.quality == Quality::Structured
                            && report.content == RecoveryContent::ContainsStatements
                            && report.fallbacks.is_empty()
                )
        };
        let plan = match plan {
            Some(plan) if matches!(plan.body, LambdaBody::Block(_)) => {
                if block_body_admitted(&plan) {
                    Some(plan)
                } else {
                    out.diagnostics.push(lambda_helper_refusal_diagnostic(
                        &helper_name,
                        Some(candidate.use_site),
                        "the companion's own recovery is not a complete structured statement presentation, so its statements stay in the renamed declaration",
                        class_provenance.clone(),
                    ));
                    None
                }
            }
            plan => plan,
        };
        match plan {
            Some(plan)
                if matches!(plan.body, LambdaBody::Expression(_))
                    && direct_calls.is_empty()
                    && selected_scope_is_closed_jar =>
            {
                if out.closed_jar_references.is_none() {
                    match check_closed_jar_references(budget) {
                        crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck::Present => {
                            *out.closed_jar_references = Some(CachedClosedJarReferences::Present);
                        }
                        crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck::Withhold(reason) => {
                            *out.closed_jar_references =
                                Some(CachedClosedJarReferences::Withhold(reason));
                        }
                        crate::class_unit::channels::synthetic_hide::ClosedJarReferenceCheck::Stopped {
                            execution: stop,
                            diagnostics: stop_diagnostics,
                        } => {
                            merge_execution(out.execution, *stop);
                            out.diagnostics.extend(stop_diagnostics);
                            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                                &helper_name,
                                Some(candidate.use_site),
                                "the closed jar reference check stopped before omission",
                                class_provenance.clone(),
                            ));
                            lambda_projection_stopped = true;
                            break;
                        }
                    }
                }
                match out.closed_jar_references {
                    Some(CachedClosedJarReferences::Present) => {}
                    Some(CachedClosedJarReferences::Withhold(
                        ClosedJarReferenceWithhold::Missing,
                    )) => {
                        out.diagnostics.push(lambda_helper_refusal_diagnostic(
                            &helper_name,
                            Some(candidate.use_site),
                            "a referenced class is not in the closed jar",
                            class_provenance.clone(),
                        ));
                        continue;
                    }
                    Some(CachedClosedJarReferences::Withhold(
                        ClosedJarReferenceWithhold::Unreadable,
                    ))
                    | None => {
                        out.diagnostics.push(lambda_helper_refusal_diagnostic(
                            &helper_name,
                            Some(candidate.use_site),
                            "referenced classes could not be checked against the closed jar",
                            class_provenance.clone(),
                        ));
                        continue;
                    }
                }
                if matches!(out.same_class_member_uses, SameClassMemberUses::Unknown) {
                    match collect_member_uses(member_use_scans, false, budget) {
                        SameClassScanOutcome::Ready {
                            scans,
                            bootstrap_captured,
                        } => {
                            *out.same_class_member_uses = SameClassMemberUses::Ready {
                                scans,
                                bootstrap_captured,
                            };
                        }
                        SameClassScanOutcome::Incomplete => {
                            *out.same_class_member_uses = SameClassMemberUses::Incomplete;
                        }
                        SameClassScanOutcome::Stopped {
                            execution: stop,
                            diagnostics: stop_diagnostics,
                        } => {
                            merge_execution(out.execution, stop);
                            out.diagnostics.extend(stop_diagnostics);
                            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                                &helper_name,
                                Some(candidate.use_site),
                                "the use scan did not complete or an unprojected call of the companion remains",
                                class_provenance.clone(),
                            ));
                            *out.same_class_member_uses = SameClassMemberUses::Incomplete;
                            lambda_projection_stopped = true;
                            break;
                        }
                    }
                }
                let hide = match out.same_class_member_uses {
                    SameClassMemberUses::Ready { scans, .. } => {
                        let allowed = [(candidate.member.clone(), candidate.use_site)];
                        lambda_companion_may_hide(
                            scans,
                            &class_facts.this_class.raw().0,
                            helper,
                            &allowed,
                        )
                    }
                    SameClassMemberUses::Incomplete | SameClassMemberUses::Unknown => false,
                };
                if !hide {
                    out.diagnostics.push(lambda_helper_refusal_diagnostic(
                        &helper_name,
                        Some(candidate.use_site),
                        "the use scan did not complete or an unprojected call of the companion remains",
                        class_provenance.clone(),
                    ));
                    continue;
                }
                projections.push(CompanionProjection {
                    helper: helper.clone(),
                    helper_vec_index,
                    caller_vec_index,
                    retention: CompanionRetention::Omit,
                    edit: ClassSourceLambdaSiteEdit::Inline {
                        use_site: candidate.use_site,
                        site_cp: candidate.site_cp,
                        params: plan.params,
                        body: plan.body,
                    },
                    note: format!(
                        "lambda companion body inlined at invokedynamic@{}",
                        candidate.use_site
                    ),
                    direct_calls: Vec::new(),
                });
            }
            Some(plan) if matches!(plan.body, LambdaBody::Block(_)) || !direct_calls.is_empty() => {
                let (renamed, new_name) = match companion_alias(
                    helper,
                    helper_method,
                    &class_facts.methods,
                    &projections,
                ) {
                    Ok(alias) => alias,
                    Err(reason) => {
                        out.diagnostics.push(lambda_helper_refusal_diagnostic(
                            &helper_name,
                            Some(candidate.use_site),
                            reason,
                            class_provenance.clone(),
                        ));
                        continue;
                    }
                };
                projections.push(CompanionProjection {
                    helper: helper.clone(),
                    helper_vec_index,
                    caller_vec_index,
                    retention: CompanionRetention::Alias {
                        name: new_name,
                        declaration: renamed,
                    },
                    edit: ClassSourceLambdaSiteEdit::Inline {
                        use_site: candidate.use_site,
                        site_cp: candidate.site_cp,
                        params: plan.params,
                        body: plan.body,
                    },
                    note: format!(
                        "lambda companion body inlined at invokedynamic@{}",
                        candidate.use_site
                    ),
                    direct_calls: direct_call_rewrites.clone(),
                });
            }
            Some(_) | None => {
                let (renamed, new_name) = match companion_alias(
                    helper,
                    helper_method,
                    &class_facts.methods,
                    &projections,
                ) {
                    Ok(alias) => alias,
                    Err(reason) => {
                        out.diagnostics.push(lambda_helper_refusal_diagnostic(
                            &helper_name,
                            Some(candidate.use_site),
                            reason,
                            class_provenance.clone(),
                        ));
                        continue;
                    }
                };
                projections.push(CompanionProjection {
                    helper: helper.clone(),
                    helper_vec_index,
                    caller_vec_index,
                    retention: CompanionRetention::Alias {
                        name: new_name.clone(),
                        declaration: renamed,
                    },
                    edit: ClassSourceLambdaSiteEdit::RenameCall {
                        use_site: candidate.use_site,
                        site_cp: candidate.site_cp,
                        to: new_name,
                    },
                    note: format!(
                        "lambda companion call renamed at invokedynamic@{}",
                        candidate.use_site
                    ),
                    direct_calls: direct_call_rewrites.clone(),
                });
            }
        }
    }
    let mut staged_member_texts: Vec<(usize, u64, String)> = Vec::new();
    let mut dropped_callers: Vec<usize> = Vec::new();
    let mut caller_order: Vec<usize> = projections
        .iter()
        .map(|projection| projection.caller_vec_index)
        .collect();
    caller_order.sort_unstable();
    caller_order.dedup();
    for (left_idx, projection) in projections.iter().enumerate() {
        let touches = projection.direct_calls.iter().any(|direct| {
            projections
                .iter()
                .any(|other| other.helper_vec_index == direct.caller_vec_index)
        });
        if touches {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &display_jvm_bytes(&projection.helper.name),
                None,
                "a direct caller of the companion is itself a companion this class projects, so its renamed body cannot be staged independently; the physical presentation is kept",
                class_provenance.clone(),
            ));
            dropped_callers.push(projection.caller_vec_index);
            continue;
        }
        let shared_direct_caller = projection.direct_calls.iter().any(|direct| {
            projections.iter().enumerate().any(|(right_idx, other)| {
                right_idx != left_idx
                    && other.direct_calls.iter().any(|other_direct| {
                        other_direct.caller_vec_index == direct.caller_vec_index
                    })
            })
        });
        if shared_direct_caller {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &display_jvm_bytes(&projection.helper.name),
                None,
                "the shared member component could not stage all of its edits; the physical presentation is kept",
                class_provenance.clone(),
            ));
            dropped_callers.push(projection.caller_vec_index);
            continue;
        }
        let collides_with_site_caller = projection
            .direct_calls
            .iter()
            .any(|direct| caller_order.contains(&direct.caller_vec_index));
        if collides_with_site_caller {
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &display_jvm_bytes(&projection.helper.name),
                None,
                "a direct caller of the companion also carries another projection's text, which one re-emission cannot compose; the physical presentation is kept",
                class_provenance.clone(),
            ));
            dropped_callers.push(projection.caller_vec_index);
        }
    }
    dropped_callers.sort_unstable();
    dropped_callers.dedup();
    for caller_vec_index in caller_order.iter().copied() {
        if lambda_projection_stopped {
            break;
        }
        if dropped_callers.contains(&caller_vec_index) {
            continue;
        }
        let edits: Vec<ClassSourceLambdaSiteEdit> = projections
            .iter()
            .filter(|projection| projection.caller_vec_index == caller_vec_index)
            .map(|projection| projection.edit.clone())
            .collect();
        let Some(projection) = projections
            .iter()
            .find(|projection| projection.caller_vec_index == caller_vec_index)
        else {
            continue;
        };
        let Some(candidate) = lambda_helper_candidate_runs
            .iter()
            .find(|candidate| candidate.member == methods[caller_vec_index].item.identity)
        else {
            dropped_callers.push(caller_vec_index);
            continue;
        };
        let method = &methods[caller_vec_index];
        let notes: Vec<String> = projections
            .iter()
            .filter(|projection| projection.caller_vec_index == caller_vec_index)
            .map(|projection| format!("// jarde: {}", projection.note))
            .collect();
        let emitted = match emit_class_source_lambda_member(candidate, &edits, budget) {
            Ok(Some((unmodified, edited, edited_map))) => {
                if !method.matches_current_text(&unmodified) {
                    out.diagnostics.push(lambda_helper_refusal_diagnostic(
                        &display_jvm_bytes(&projection.helper.name),
                        None,
                        "the member's current text is not its own AST's emission, so the physical presentation is kept",
                        class_provenance.clone(),
                    ));
                    dropped_callers.push(caller_vec_index);
                    continue;
                }
                out.staged_member_emissions.push((
                    method.item.index,
                    edited.clone(),
                    notes.clone(),
                    edited_map
                        .segments()
                        .iter()
                        .filter(|segment| {
                            segment.origin().primary().method() == Some(&method.item.identity)
                        })
                        .map(|segment| ClassSourceBodySegment {
                            start: u64::try_from(segment.start()).unwrap_or(u64::MAX),
                            end: u64::try_from(segment.end()).unwrap_or(u64::MAX),
                            bcis: segment.origin().bcis().iter().copied().collect(),
                        })
                        .collect(),
                ));
                edited
            }
            Ok(None) => {
                dropped_callers.push(caller_vec_index);
                continue;
            }
            Err(stop) => {
                out.diagnostics.push(lambda_helper_refusal_diagnostic(
                    &display_jvm_bytes(&projection.helper.name),
                    None,
                    &format!("the member projection stopped before atomic commit: {stop:?}"),
                    class_provenance.clone(),
                ));
                let error = enum_projection_stop_error(
                    stop,
                    "lambda helper projection",
                    "lambda_helper_projection_stopped",
                );
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                lambda_projection_stopped = true;
                break;
            }
        };
        let Some(full_text) = method.lambda_projection_text(&emitted, &notes) else {
            dropped_callers.push(caller_vec_index);
            continue;
        };
        staged_member_texts.push((caller_vec_index, method.item.index, full_text));
    }
    if !lambda_projection_stopped {
        'direct: for projection in &projections {
            if dropped_callers.contains(&projection.caller_vec_index) {
                continue;
            }
            for direct in &projection.direct_calls {
                let helper_name = display_jvm_bytes(&projection.helper.name);
                let mut refuse = |dropped_callers: &mut Vec<usize>, reason: &str| {
                    out.diagnostics.push(lambda_helper_refusal_diagnostic(
                        &helper_name,
                        None,
                        reason,
                        class_provenance.clone(),
                    ));
                    dropped_callers.push(projection.caller_vec_index);
                };
                if caller_order.contains(&direct.caller_vec_index)
                    || staged_member_texts
                        .iter()
                        .any(|(vec_index, _, _)| *vec_index == direct.caller_vec_index)
                {
                    refuse(
                        &mut dropped_callers,
                        "a direct caller of the companion also carries another projection's text, which one re-emission cannot compose; the physical presentation is kept",
                    );
                    continue 'direct;
                }
                let method = &methods[direct.caller_vec_index];
                let Some(ast) = method_asts
                    .iter()
                    .find(|(member, _, _, _)| member == &method.item.identity)
                    .map(|(_, ast, _, _)| ast)
                else {
                    refuse(
                        &mut dropped_callers,
                        "a direct caller's same-run AST is absent at publication; the physical presentation is kept",
                    );
                    continue 'direct;
                };
                let unmodified = match emit_class_source_method_artifact(
                    ast,
                    method.item.access_flags,
                    source_target,
                    budget,
                ) {
                    Ok((text, _)) => text,
                    Err(stop) => {
                        let error = enum_projection_stop_error(
                            stop,
                            "lambda helper direct-call emission",
                            "lambda_helper_projection_stopped",
                        );
                        merge_execution(out.execution, stop_execution(&error, budget));
                        out.diagnostics
                            .push(stop_diagnostic(&error, class_provenance.clone()));
                        lambda_projection_stopped = true;
                        break 'direct;
                    }
                };
                if !method.matches_current_text(&unmodified) {
                    refuse(
                        &mut dropped_callers,
                        "a direct caller's current text is not its own AST's emission, so the physical presentation is kept",
                    );
                    continue 'direct;
                }
                let notes: Vec<String> = direct
                    .bcis
                    .iter()
                    .map(|bci| {
                        format!(
                            "// jarde: direct call of physical lambda helper {helper_name:?} renamed to its alias at BCI {bci}"
                        )
                    })
                    .collect();
                let edited = match emit_class_source_method_artifact(
                    &direct.aliased_ast,
                    method.item.access_flags,
                    source_target,
                    budget,
                ) {
                    Ok((text, _)) => text,
                    Err(stop) => {
                        let error = enum_projection_stop_error(
                            stop,
                            "lambda helper direct-call emission",
                            "lambda_helper_projection_stopped",
                        );
                        merge_execution(out.execution, stop_execution(&error, budget));
                        out.diagnostics
                            .push(stop_diagnostic(&error, class_provenance.clone()));
                        lambda_projection_stopped = true;
                        break 'direct;
                    }
                };
                let Some(full_text) = method.lambda_projection_text(&edited, &notes) else {
                    if !lambda_projection_stopped {
                        refuse(
                            &mut dropped_callers,
                            "a direct caller's renamed body could not be placed; the physical presentation is kept",
                        );
                    }
                    continue 'direct;
                };
                staged_member_texts.push((direct.caller_vec_index, method.item.index, full_text));
            }
        }
        if !dropped_callers.is_empty() {
            staged_member_texts.retain(|(vec_index, _, _)| !dropped_callers.contains(vec_index));
            let dropped_indices: Vec<u64> = dropped_callers
                .iter()
                .map(|&vec_index| methods[vec_index].item.index)
                .collect();
            out.staged_member_emissions
                .retain(|(member, _, _, _)| !dropped_indices.contains(member));
        }
    }
    for projection in &projections {
        let CompanionRetention::Alias {
            declaration: renamed_declaration,
            ..
        } = &projection.retention
        else {
            continue;
        };
        let method = &methods[projection.helper_vec_index];
        let body_at_site = match &projection.edit {
            ClassSourceLambdaSiteEdit::Inline {
                body: LambdaBody::Block(_),
                use_site,
                ..
            } => Some(*use_site),
            _ => None,
        };
        let marker = match body_at_site {
            Some(use_site) => format!(
                "// jarde: renamed physical lambda helper {:?} to its non-conflicting source name (javac re-synthesizes the physical one beside the lambda expression) (body also presented at the lambda use site invokedynamic@{use_site})",
                display_jvm_bytes(&projection.helper.name)
            ),
            None => format!(
                "// jarde: renamed physical lambda helper {:?} to its non-conflicting source name (javac re-synthesizes the physical one beside the lambda expression)",
                display_jvm_bytes(&projection.helper.name)
            ),
        };
        let base = staged_member_texts
            .iter()
            .find(|(_, index, _)| *index == method.item.index)
            .map(|(_, _, text)| text.clone());
        let Some(text) = method.lambda_rename_text(renamed_declaration, &marker, base.as_deref())
        else {
            continue;
        };
        match base {
            Some(_) => {
                if let Some(entry) = staged_member_texts
                    .iter_mut()
                    .find(|(_, index, _)| *index == method.item.index)
                {
                    entry.2 = text;
                }
            }
            None => {
                staged_member_texts.push((projection.helper_vec_index, method.item.index, text))
            }
        }
        out.staged_member_emissions
            .retain(|(member, _, _, _)| *member != method.item.index);
    }
    let mut commit_ready = !lambda_projection_stopped;
    if commit_ready {
        for (_, _, text) in &staged_member_texts {
            if let Err(error) = budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(text.len()).unwrap_or(u64::MAX),
            ) {
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                commit_ready = false;
                break;
            }
        }
    }
    let mut commit_plan: Vec<(String, u64, bool, Vec<u64>)> = Vec::new();
    if commit_ready {
        'plan: for projection in &projections {
            let helper_index = methods[projection.helper_vec_index].item.index;
            let caller_index = methods[projection.caller_vec_index].item.index;
            let staged_of = |member_index: u64| {
                staged_member_texts
                    .iter()
                    .find(|(_, index, _)| *index == member_index)
            };
            let helper_name = display_jvm_bytes(&projection.helper.name);
            if dropped_callers.contains(&projection.caller_vec_index) {
                out.diagnostics.push(lambda_helper_refusal_diagnostic(
                    &helper_name,
                    None,
                    "the companion's site member could not take its projection; the physical presentation is kept",
                    class_provenance.clone(),
                ));
                continue;
            }
            let omitted = matches!(projection.retention, CompanionRetention::Omit);
            let (marker, group_members): (String, Vec<u64>) = if omitted {
                (
                    format!(
                        "// jarde: omitted physical lambda helper {helper_name:?} after proving its single class-wide use"
                    ),
                    vec![caller_index],
                )
            } else if staged_of(helper_index).is_some() {
                let mut group = vec![helper_index, caller_index];
                for direct in &projection.direct_calls {
                    let index = methods[direct.caller_vec_index].item.index;
                    if !group.contains(&index) {
                        group.push(index);
                    }
                }
                (
                    format!(
                        "// jarde: renamed physical lambda helper {helper_name:?} after proving its single class-wide use"
                    ),
                    group,
                )
            } else {
                out.diagnostics.push(lambda_helper_refusal_diagnostic(
                    &helper_name,
                    None,
                    "the companion's renamed declaration could not be composed; the physical presentation is kept",
                    class_provenance.clone(),
                ));
                continue;
            };
            if let Err(error) = budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(marker.len()).unwrap_or(u64::MAX),
            ) {
                merge_execution(out.execution, stop_execution(&error, budget));
                out.diagnostics
                    .push(stop_diagnostic(&error, class_provenance.clone()));
                commit_ready = false;
                break 'plan;
            }
            commit_plan.push((marker, helper_index, omitted, group_members));
        }
    }
    let mut published_helpers: Vec<PhysicalMethodId> = Vec::new();
    if commit_ready && !commit_plan.is_empty() {
        let mut committed_members: Vec<u64> = Vec::new();
        let mut installed_lambda: Vec<(String, u64, bool, Vec<u64>)> = Vec::new();
        for (marker, helper_index, omit, group_members) in commit_plan {
            let mut group_texts = Vec::new();
            let mut complete = true;
            for member_index in &group_members {
                if committed_members.contains(member_index) {
                    continue;
                }
                match staged_member_texts
                    .iter()
                    .find(|(_, index, _)| *index == *member_index)
                {
                    Some((vec_index, _, text)) => {
                        group_texts.push((*member_index, *vec_index, text.clone()));
                    }
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
            if !complete {
                out.diagnostics.push(lambda_helper_refusal_diagnostic(
                    &String::from_utf8_lossy(
                        &methods
                            .iter()
                            .find(|method| method.item.index == helper_index)
                            .map(|method| method.item.identity.name.0.clone())
                            .unwrap_or_default(),
                    ),
                    None,
                    "the companion's group text could not be staged; the physical presentation is kept",
                    class_provenance.clone(),
                ));
                continue;
            }
            for (member_index, vec_index, text) in group_texts {
                out.array_projection_method_texts
                    .push((member_index, text.clone()));
                out.array_original_member_texts
                    .push((member_index, methods[vec_index].text.clone()));
                committed_members.push(member_index);
            }
            if omit {
                out.array_helper_method_indices.push(helper_index);
            }
            if let Some(method) = methods
                .iter()
                .find(|method| method.item.index == helper_index)
            {
                published_helpers.push(method.item.identity.clone());
            }
            installed_lambda.push((marker.clone(), helper_index, omit, group_members.clone()));
            out.array_projection_markers.push(marker);
            out.array_projection_members
                .push((helper_index, group_members));
        }
        let mut component_of: Vec<usize> = (0..installed_lambda.len()).collect();
        for left in 0..installed_lambda.len() {
            for right in (left + 1)..installed_lambda.len() {
                let shares = installed_lambda[left]
                    .3
                    .iter()
                    .any(|member| installed_lambda[right].3.contains(member));
                if !shares {
                    continue;
                }
                let mut root_left = left;
                while component_of[root_left] != root_left {
                    root_left = component_of[root_left];
                }
                let mut root_right = right;
                while component_of[root_right] != root_right {
                    root_right = component_of[root_right];
                }
                component_of[root_right] = root_left;
            }
        }
        let mut seen_roots = Vec::new();
        for index in 0..installed_lambda.len() {
            let mut root = index;
            while component_of[root] != root {
                root = component_of[root];
            }
            if seen_roots.contains(&root) {
                continue;
            }
            seen_roots.push(root);
            let group = installed_lambda
                .iter()
                .enumerate()
                .filter(|(item, _)| {
                    let mut item_root = *item;
                    while component_of[item_root] != item_root {
                        item_root = component_of[item_root];
                    }
                    item_root == root
                })
                .map(|(_, item)| item)
                .collect::<Vec<_>>();
            let mut member_indices = Vec::new();
            let mut helper_indices = Vec::new();
            for (_, helper_index, _, members) in &group {
                helper_indices.push(*helper_index);
                for member in members.iter().copied() {
                    if !member_indices.contains(&member) {
                        member_indices.push(member);
                    }
                }
            }
            let mut edits = Vec::new();
            let mut sites = Vec::new();
            let mut written_methods = Vec::new();
            for member_index in &member_indices {
                let Some(method) = methods
                    .iter()
                    .find(|method| method.item.index == *member_index)
                else {
                    continue;
                };
                let renamed = group
                    .iter()
                    .any(|(_, helper_index, omit, _)| !*omit && *helper_index == *member_index);
                let origins = vec![method_signature_origin(&method.item.identity)];
                if renamed {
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
                edits.push(Edit::Write {
                    slot: Slot::MethodBody {
                        id: method.item.identity.clone(),
                        index: method.item.index,
                    },
                    payload: (),
                    compose: None,
                    origins,
                });
                written_methods.push(method.item.identity.clone());
            }
            for (marker, helper_index, omit, _) in &group {
                let Some(method) = methods
                    .iter()
                    .find(|method| method.item.index == *helper_index)
                else {
                    continue;
                };
                if *omit && !written_methods.contains(&method.item.identity) {
                    edits.push(Edit::Hide {
                        target: Declaration::Method {
                            id: method.item.identity.clone(),
                            index: method.item.index,
                        },
                        rendering: HiddenRendering::Omitted,
                        origins: vec![method_signature_origin(&method.item.identity)],
                    });
                }
                edits.push(Edit::Marker {
                    line: (*marker).clone(),
                    origins: vec![method_signature_origin(&method.item.identity)],
                });
                if let Some(projection) = projections.iter().find(|projection| {
                    methods[projection.helper_vec_index].item.index == *helper_index
                }) {
                    let bci = match &projection.edit {
                        ClassSourceLambdaSiteEdit::Inline { use_site, .. }
                        | ClassSourceLambdaSiteEdit::RenameCall { use_site, .. } => *use_site,
                    };
                    sites.push(UseSite::MethodPoint {
                        caller: methods[projection.caller_vec_index].item.identity.clone(),
                        bci,
                        disposition: UseDisposition::Rewritten,
                    });
                    for direct in &projection.direct_calls {
                        for bci in &direct.bcis {
                            sites.push(UseSite::MethodPoint {
                                caller: methods[direct.caller_vec_index].item.identity.clone(),
                                bci: *bci,
                                disposition: UseDisposition::Rewritten,
                            });
                        }
                    }
                }
            }
            let Some(primary_method) = methods
                .iter()
                .find(|method| method.item.index == helper_indices[0])
            else {
                continue;
            };
            out.helper_drafts.push(StagedHelperDraft {
                kind: HelperDraftKind::LambdaCompanion,
                helper_indices,
                member_indices,
                candidate: member_slots_plan(
                    ProjectionKind::LambdaCompanion,
                    Declaration::Method {
                        id: primary_method.item.identity.clone(),
                        index: primary_method.item.index,
                    },
                    RelatedUses::Closed {
                        scope: UseScope::CurrentClass(definition.clone()),
                        sites,
                    },
                    Vec::new(),
                    edits,
                    true,
                ),
            });
        }
        out.staged_member_emissions
            .retain(|(member, _, _, _)| committed_members.contains(member));
    } else {
        out.staged_member_emissions.clear();
    }
    if !lambda_projection_stopped {
        for (helper, candidates) in &by_helper {
            if candidates.is_empty()
                || published_helpers.contains(helper)
                || out.array_projection_members.iter().any(|(index, _)| {
                    methods.iter().any(|method| {
                        method.item.index == *index && method.item.identity == *helper
                    })
                })
            {
                continue;
            }
            out.diagnostics.push(lambda_helper_refusal_diagnostic(
                &display_jvm_bytes(&helper.name),
                candidates.first().map(|candidate| candidate.use_site),
                "the retained name may conflict with the compiler-generated lambda helper on recompilation",
                class_provenance.clone(),
            ));
        }
    }
}
