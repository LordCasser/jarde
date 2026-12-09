//! Bridge admission, closed-jar hiding, and `Outer.super` bridge use-closure proofs.

use std::collections::{BTreeMap, HashMap};

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::method_ir::MethodIrAnalysis;
use jarde_jvm::resolver::{ReferenceUse, ResolutionReport, ResolvedMemberRef};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::ClassMemberFacts;
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    Diagnostic, ExecutionReport, OriginMember, PhysicalDefinitionId, PhysicalMethodId, Provenance,
    SymbolRef,
};
use jarde_reader::view::LoaderId;

use crate::bridge::{
    ClassSourceBridgeCandidate, ClassSourceBridgeProof, stage_class_source_projections,
};
use crate::class_unit::channels::nested_family::prove_outer_super_call;
use crate::class_unit::channels::synthetic_hide::{
    AdmittedBridgeDetail, BridgeForwardKind, ClosedJarPresentClasses, SameClassMemberUses,
    SameClassScanOutcome, closed_jar_bridge_references_present, covariant_bridge_may_hide,
    environment_is_closed_jar,
};
use crate::class_unit::plan::{
    CandidatePlan, Declaration, Edit, HiddenRendering, ProjectionKind, RelatedUses,
    member_slots_plan, method_bci_origin, method_signature_origin,
};
use crate::class_unit::source_model::{
    ClassSourceMethod, ClassSourceOutcome, ClassSourceReport, MemberCaptureProof,
    OuterSuperBridgeClosureProof, OuterSuperBridgeProof, OuterSuperCallProof,
};
use crate::class_unit::{
    GenericSignatureDispositions, ends_the_request, java8_class_path_runtime, merge_execution,
    stop_diagnostic, stop_execution,
};
use crate::generic_source_proof::MemberUseScan;
use crate::port::{
    CensusConsumer, CensusOperation, ClassScopeCensusPort, ExternalMentionOutcome,
    ReferenceClassHeader,
};
use crate::source_proof::{
    OuterSuperSourceReads, prove_class_source_bridges,
    prove_outer_super_source_binding as prove_outer_super_source_binding_core,
};

/// One bridge hiding proposal ready for first-pass commit in the class modification ledger.
pub struct StagedBridgeCommit {
    pub method_index: usize,
    pub marker: String,
    pub candidate: CandidatePlan<()>,
}

/// Narrow dependency callbacks required during bridge admission and closed-jar hiding.
pub trait BridgeAdmissionEnvironment {
    fn resolve_reference_header(
        &mut self,
        loader: &LoaderId,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> Result<Option<ReferenceClassHeader>>;

    fn read_definition_bytes_and_facts(
        &mut self,
        definition: &PhysicalDefinitionId,
        budget: &mut Budget,
    ) -> Result<Option<(Vec<u8>, ClassMemberFacts)>>;

    fn resolve_symbol_for_bridge(
        &mut self,
        member: &PhysicalMethodId,
        owner: &[u8],
        use_kind: ReferenceUse,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> Result<ResolutionReport>;

    fn present_classes_in_closed_jar(
        &mut self,
        provenance: Option<Provenance>,
        budget: &mut Budget,
    ) -> ClosedJarPresentClasses;

    fn collect_member_uses(
        &mut self,
        existing: &[MemberUseScan],
        capture_bootstrap: bool,
        budget: &mut Budget,
    ) -> SameClassScanOutcome;

    fn on_stop_error(&mut self, error: &Error, execution: &mut ExecutionReport, budget: &Budget) {
        merge_execution(execution, stop_execution(error, budget));
    }
}

/// Borrowed read-only class facts and scope flags for bridge evaluation and hiding.
pub(crate) struct BridgeEvaluationInput<'a> {
    pub(crate) class_bytes: &'a [u8],
    pub(crate) class_facts: &'a ClassMemberFacts,
    pub(crate) definition: &'a PhysicalDefinitionId,
    pub(crate) bridge_candidate_runs: &'a [ClassSourceBridgeCandidate],
    pub(crate) methods: &'a [ClassSourceMethod],
    pub(crate) environment: &'a ResolutionEnvironment,
    pub(crate) is_single_class_policy: bool,
    pub(crate) has_generic_header: bool,
    pub(crate) header_interface_arguments: &'a [Vec<u8>],
    pub(crate) selected_scope_is_closed_jar: bool,
    pub(crate) member_use_scans: &'a [MemberUseScan],
    pub(crate) class_provenance: Option<Provenance>,
}

/// Evaluate all same-run bridge candidates, stage their proof comments, verify closed-jar bridge
/// reference closure + same-class use closure + external mention absence via [`ClassScopeCensusPort`],
/// and return the proof list beside eligible hiding commits.
pub(crate) fn evaluate_and_stage_class_source_bridges<E, C>(
    input: BridgeEvaluationInput<'_>,
    same_class_member_uses: &mut SameClassMemberUses,
    env: &mut E,
    census_port: &mut C,
    execution: &mut ExecutionReport,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget,
) -> (Vec<ClassSourceBridgeProof>, Vec<StagedBridgeCommit>)
where
    E: BridgeAdmissionEnvironment,
    C: ClassScopeCensusPort,
{
    let BridgeEvaluationInput {
        class_bytes,
        class_facts,
        definition,
        bridge_candidate_runs,
        methods,
        environment,
        is_single_class_policy,
        has_generic_header,
        header_interface_arguments,
        selected_scope_is_closed_jar,
        member_use_scans,
        class_provenance,
    } = input;
    let mut bridge_read_cache: HashMap<PhysicalDefinitionId, (Vec<u8>, ClassMemberFacts)> =
        HashMap::new();
    let mut bridge_state = (env, &mut bridge_read_cache, execution);
    let evaluated_bridges = prove_class_source_bridges(
        class_bytes,
        class_facts,
        definition,
        bridge_candidate_runs,
        methods.iter().map(|method| {
            let body = match &method.outcome {
                ClassSourceOutcome::Recovered { report, analysis } => {
                    Some((report.as_ref(), &analysis.execution))
                }
                _ => None,
            };
            (
                &method.item.identity,
                method.item.access_flags,
                method.declaration.is_some(),
                body,
            )
        }),
        &environment.runtime.load_domain.loader,
        is_single_class_policy,
        java8_class_path_runtime(environment),
        has_generic_header,
        header_interface_arguments,
        &mut bridge_state,
        budget,
        |state, loader, owner, budget| {
            state
                .0
                .resolve_reference_header(loader, owner, state.2, budget)
        },
        |state, target_definition, budget| {
            if let Some(cached) = state.1.get(target_definition) {
                return Ok(Some(cached.clone()));
            }
            if target_definition == definition {
                return Ok(Some((class_bytes.to_vec(), class_facts.clone())));
            }
            let read = state
                .0
                .read_definition_bytes_and_facts(target_definition, budget)?;
            if let Some(pair) = read {
                state.1.insert(target_definition.clone(), pair.clone());
                return Ok(Some(pair));
            }
            Ok(None)
        },
        |state, member, owner, use_kind, budget| {
            state
                .0
                .resolve_symbol_for_bridge(member, owner, use_kind, state.2, budget)
        },
        |state, error, budget| {
            state.0.on_stop_error(error, state.2, budget);
        },
    );
    let (env, _, execution) = bridge_state;

    let bridge_proofs: Vec<ClassSourceBridgeProof> = evaluated_bridges
        .iter()
        .map(|entry| entry.proof.clone())
        .collect();
    let bridge_details: Vec<Option<AdmittedBridgeDetail>> = evaluated_bridges
        .into_iter()
        .map(|entry| entry.detail)
        .collect();

    let staged_bridge_projections =
        stage_class_source_projections(&bridge_proofs, methods, |method| {
            (
                method.item.index,
                &method.item.identity,
                &method.item.name,
                &method.item.descriptor,
            )
        });
    let mut bridge_projection_ready = staged_bridge_projections.is_some();
    if let Some(staged) = &staged_bridge_projections {
        for (_, marker) in staged {
            if let Err(error) = budget.charge(
                CountedBudgetDimension::OutputBytes,
                u64::try_from(marker.len()).unwrap_or(u64::MAX),
            ) {
                env.on_stop_error(&error, execution, budget);
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                bridge_projection_ready = false;
                break;
            }
        }
    }

    let mut commits = Vec::new();
    if bridge_projection_ready
        && !ends_the_request(execution)
        && selected_scope_is_closed_jar
        && let Some(staged) = staged_bridge_projections
    {
        let closed_staged: Vec<(usize, String, &AdmittedBridgeDetail)> = if staged.is_empty() {
            Vec::new()
        } else {
            match env.present_classes_in_closed_jar(class_provenance.clone(), budget) {
                ClosedJarPresentClasses::Present(present_classes) => staged
                    .into_iter()
                    .filter_map(|(method_index, marker)| {
                        let method = &methods[method_index];
                        let proof_index = bridge_proofs.iter().position(|proof| {
                            proof.admitted && proof.member == method.item.identity
                        })?;
                        let detail = bridge_details
                            .get(proof_index)
                            .and_then(|detail| detail.as_ref())?;
                        closed_jar_bridge_references_present(
                            &bridge_proofs[proof_index],
                            detail,
                            &present_classes,
                        )
                        .then_some((method_index, marker, detail))
                    })
                    .collect(),
                ClosedJarPresentClasses::Withhold(_) => Vec::new(),
                ClosedJarPresentClasses::Stopped {
                    execution: stopped,
                    diagnostics: stopped_diagnostics,
                } => {
                    merge_execution(execution, stopped);
                    diagnostics.extend(stopped_diagnostics);
                    Vec::new()
                }
            }
        };
        let has_same_class_bridge = closed_staged.iter().any(|(_, _, detail)| {
            matches!(detail.kind, BridgeForwardKind::SameClassForward { .. })
        });
        let need_bridge_scans = match same_class_member_uses {
            SameClassMemberUses::Unknown => true,
            SameClassMemberUses::Ready {
                bootstrap_captured, ..
            } => !*bootstrap_captured,
            SameClassMemberUses::Incomplete => false,
        };
        if has_same_class_bridge && !ends_the_request(execution) && need_bridge_scans {
            let existing_scans = match same_class_member_uses {
                SameClassMemberUses::Ready { scans, .. } => scans.as_slice(),
                _ => member_use_scans,
            };
            match env.collect_member_uses(existing_scans, true, budget) {
                SameClassScanOutcome::Ready {
                    scans,
                    bootstrap_captured,
                } => {
                    *same_class_member_uses = SameClassMemberUses::Ready {
                        scans,
                        bootstrap_captured,
                    };
                }
                SameClassScanOutcome::Incomplete => {
                    *same_class_member_uses = SameClassMemberUses::Incomplete;
                }
                SameClassScanOutcome::Stopped {
                    execution: stop,
                    diagnostics: scan_diagnostics,
                } => {
                    merge_execution(execution, stop);
                    diagnostics.extend(scan_diagnostics);
                    *same_class_member_uses = SameClassMemberUses::Incomplete;
                }
            }
        }
        let mut eligible_bridges: Vec<(usize, String)> = Vec::new();
        if !closed_staged.is_empty() && !ends_the_request(execution) {
            for (method_index, marker, detail) in closed_staged {
                if matches!(detail.kind, BridgeForwardKind::VisibilityForward { .. }) {
                    eligible_bridges.push((method_index, marker));
                    continue;
                }
                let SameClassMemberUses::Ready { scans, .. } = &*same_class_member_uses else {
                    continue;
                };
                let method = &methods[method_index];
                if !covariant_bridge_may_hide(
                    scans,
                    &class_facts.this_class.raw().0,
                    &method.item.identity,
                ) {
                    continue;
                }
                if method.item.access_flags & 0x0002 == 0 {
                    match census_port.has_external_method_mentions(
                        &class_facts.this_class.raw().0,
                        &method.item.identity,
                        class_provenance.clone(),
                        budget,
                    ) {
                        ExternalMentionOutcome::None => {}
                        ExternalMentionOutcome::PresentOrIncomplete => continue,
                        ExternalMentionOutcome::Stopped {
                            execution: stop,
                            diagnostics: stop_diagnostics,
                        } => {
                            merge_execution(execution, *stop);
                            diagnostics.extend(stop_diagnostics);
                            eligible_bridges.clear();
                            break;
                        }
                    }
                }
                eligible_bridges.push((method_index, marker));
            }
        }
        for (method_index, marker) in eligible_bridges {
            let method = &methods[method_index];
            let Some(proof) = bridge_proofs
                .iter()
                .find(|proof| proof.admitted && proof.member == method.item.identity)
            else {
                continue;
            };
            let mut origins = Vec::new();
            if let Some(bci) = proof.call_bci {
                origins.push(method_bci_origin(&proof.member, bci));
            }
            if let Some(target) = &proof.target {
                origins.push(method_signature_origin(target));
            }
            origins.push(method_signature_origin(&proof.member));
            let candidate = member_slots_plan(
                ProjectionKind::Bridge,
                Declaration::Method {
                    id: method.item.identity.clone(),
                    index: method.item.index,
                },
                RelatedUses::BridgeRegenerationContract,
                Vec::new(),
                vec![Edit::Hide {
                    target: Declaration::Method {
                        id: method.item.identity.clone(),
                        index: method.item.index,
                    },
                    rendering: HiddenRendering::ProofComment,
                    origins,
                }],
                false,
            );
            commits.push(StagedBridgeCommit {
                method_index,
                marker,
                candidate,
            });
        }
    }

    (bridge_proofs, commits)
}

/// Borrowed lookup target for cached bridge-admission reference header resolution.
pub struct BridgeHeaderLookup<'a> {
    pub environment: &'a ResolutionEnvironment,
    pub facts: &'a ClassMemberFacts,
    pub definition: &'a PhysicalDefinitionId,
    pub loader: &'a LoaderId,
    pub owner: &'a [u8],
}

/// Cached reference-header lookup for bridge admission: answers from already-read class facts for
/// the current class and loader, or delegates to `resolve_dependency`.
pub fn bridge_admission_reference_header<FResolve>(
    lookup: BridgeHeaderLookup<'_>,
    cache: &mut BTreeMap<(String, Vec<u8>), ReferenceClassHeader>,
    execution: &mut ExecutionReport,
    mut resolve_dependency: FResolve,
    budget: &mut Budget,
) -> Result<Option<ReferenceClassHeader>>
where
    FResolve: FnMut(
        &LoaderId,
        &[u8],
        &mut ExecutionReport,
        &mut Budget,
    ) -> Result<Option<(LoaderId, PhysicalDefinitionId, ClassMemberFacts)>>,
{
    let BridgeHeaderLookup {
        environment,
        facts,
        definition,
        loader,
        owner,
    } = lookup;
    budget.poll()?;
    budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
    let key = (loader.0.clone(), owner.to_vec());
    if let Some(cached) = cache.get(&key) {
        return Ok(Some(cached.clone()));
    }
    let header = if loader == &environment.runtime.load_domain.loader
        && owner == facts.this_class.raw().0.as_slice()
    {
        ReferenceClassHeader::from_facts(facts, loader.clone(), definition.clone())
    } else {
        resolve_dependency(loader, owner, execution, budget)?.and_then(
            |(bound_loader, bound_def, dep_facts)| {
                ReferenceClassHeader::from_facts(&dep_facts, bound_loader, bound_def)
            },
        )
    };
    if let Some(header) = &header {
        cache.insert(key, header.clone());
    }
    Ok(header)
}

/// Verify that a single declaration-reference hit is a direct static invocation of the member bridge
/// inside `child`.
pub fn direct_member_bridge_invocation(
    consumer: CensusConsumer,
    operation: CensusOperation,
    origin: &[OriginMember],
    child: &ClassSourceReport,
) -> Option<(PhysicalMethodId, u32)> {
    let [OriginMember::MethodPoint { method, bci }] = origin else {
        return None;
    };
    (consumer == CensusConsumer::Invocation
        && operation == CensusOperation::InvokeStatic
        && method.owner == child.class
        && child
            .methods
            .iter()
            .any(|member| member.item.identity == *method))
    .then(|| (method.clone(), *bci))
}

/// Borrowed inputs for proving `Outer.super` bridge use closure across a closed JAR.
pub struct OuterSuperBridgeClosureInput<'a> {
    pub snapshot_count: usize,
    pub environment: &'a ResolutionEnvironment,
    pub root: &'a ClassSourceReport,
    pub child: &'a ClassSourceReport,
    pub capture: &'a MemberCaptureProof,
    pub bridge: &'a OuterSuperBridgeProof,
}

/// Prove that every reference to an `Outer.super` bridge across a closed JAR is an exact member
/// call site inside `child`, consuming [`ClassScopeCensusPort`].
pub fn prove_outer_super_bridge_use_closure<C, FAnalyze>(
    input: OuterSuperBridgeClosureInput<'_>,
    census_port: &mut C,
    mut analyze_method: FAnalyze,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<std::result::Result<OuterSuperBridgeClosureProof, String>>
where
    C: ClassScopeCensusPort,
    FAnalyze: FnMut(&PhysicalMethodId, &mut Budget) -> Result<MethodIrAnalysis>,
{
    let OuterSuperBridgeClosureInput {
        snapshot_count,
        environment,
        root,
        child,
        capture,
        bridge,
    } = input;
    let refuse = |reason: &str| Ok(Err(reason.to_owned()));
    budget.poll()?;
    if !environment_is_closed_jar(snapshot_count, environment)
        || bridge.bridge.owner != root.class
        || child.class != capture.constructor.owner
        || root.class.snapshot() != &environment.runtime.physical.snapshot
        || child.class.snapshot() != &environment.runtime.physical.snapshot
    {
        return refuse(
            "bridge use closure cannot prove the selected input and visible dependency scope",
        );
    }
    let declaration = ResolvedMemberRef {
        loader: environment.runtime.load_domain.loader.clone(),
        definition: root.class.clone(),
        member: SymbolRef::Method {
            owner: bridge.outer_name.clone(),
            name: bridge.bridge.name.clone(),
            descriptor: bridge.bridge.descriptor.clone(),
        },
    };
    const BRIDGE_CONSUMERS: [CensusConsumer; 3] = [
        CensusConsumer::Invocation,
        CensusConsumer::Constant,
        CensusConsumer::Bootstrap,
    ];
    let scanned =
        census_port.census_declaration_references(&declaration, &BRIDGE_CONSUMERS, budget)?;
    merge_execution(execution, scanned.execution);
    if !scanned.complete {
        return refuse("bridge reference census is incomplete in selected physical scope");
    }
    let mut calls = Vec::new();
    for item in &scanned.hits {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        let Some((method, bci)) = direct_member_bridge_invocation(
            item.consumer,
            item.operation,
            &item.origin.members,
            child,
        ) else {
            return refuse("bridge has a non-member, handle, bootstrap or non-static consumer");
        };
        let analyzed = analyze_method(&method, budget)?;
        merge_execution(execution, analyzed.report().execution.clone());
        if analyzed.report().method != method
            || !matches!(
                analyzed.report().execution,
                ExecutionReport::Complete { .. }
            )
        {
            return refuse("bridge caller analysis is incomplete");
        }
        let call =
            match prove_outer_super_call(&method, analyzed.ir(), capture, bridge, bci, budget)? {
                Ok(call) => call,
                Err(reason) => return Ok(Err(reason)),
            };
        if calls.iter().any(|prior: &OuterSuperCallProof| {
            prior.caller == call.caller && prior.call_bci == call.call_bci
        }) {
            return refuse("bridge census repeated one physical call point");
        }
        calls.push(call);
    }
    if calls.is_empty() {
        return refuse("bridge has no proved member call site");
    }
    Ok(Ok(OuterSuperBridgeClosureProof {
        bridge: bridge.clone(),
        calls,
    }))
}

/// Borrowed class and closure facts for validating `Outer.super` source binding.
pub struct OuterSuperSourceBindingInput<'a> {
    pub outer: &'a ClassMemberFacts,
    pub parent_definition: &'a PhysicalDefinitionId,
    pub parent: &'a ClassMemberFacts,
    pub child: &'a ClassSourceReport,
    pub child_signature_dispositions: &'a GenericSignatureDispositions,
    pub closure: &'a OuterSuperBridgeClosureProof,
}

/// Check the physical handoff, then ask Java to decide `Outer.super` source applicability.
pub fn prove_outer_super_source_binding<R: OuterSuperSourceReads>(
    input: OuterSuperSourceBindingInput<'_>,
    reads: &mut R,
    budget: &mut Budget,
) -> Result<std::result::Result<(), String>> {
    let OuterSuperSourceBindingInput {
        outer,
        parent_definition,
        parent,
        child,
        child_signature_dispositions,
        closure,
    } = input;
    let bridge = &closure.bridge;
    if bridge.target_method.owner != *parent_definition
        || bridge.target_owner.0 != parent.this_class.raw().0
        || bridge.target_method.name != bridge.target_name
        || bridge.target_method.descriptor != bridge.target_descriptor
    {
        return Ok(Err(
            "bridge target or Outer generic declaration cannot bind as Java source".to_owned(),
        ));
    }
    prove_outer_super_source_binding_core(
        outer,
        parent_definition,
        parent,
        &bridge.target_method,
        &child.class,
        child
            .declaration
            .as_ref()
            .map(|declaration| declaration.item.declaration.this_class.raw().0.as_slice()),
        closure
            .calls
            .iter()
            .map(|call| (&call.caller, call.argument_bcis.as_slice())),
        child.methods.iter().map(|source| {
            (
                &source.item.identity,
                source.declaration.is_some(),
                child_signature_dispositions
                    .of(&source.item.identity, source.item.index)
                    .is_refused(),
            )
        }),
        reads,
        budget,
    )
}
