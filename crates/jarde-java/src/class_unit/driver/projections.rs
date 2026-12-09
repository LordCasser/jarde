//! Class-source projection drivers: record, sealed, assert-flag, enum-switch, generic
//! declarations/calls, bridge admission, integer constant names, direct `@Override`, enum constant
//! body relations, and pool-spelled structural-reflection reruns.

use std::collections::BTreeMap;
use std::ops::Range;

use jarde_jvm::engine::{HeaderDemandOutcome, HeaderDemandReport, SelectedHeader};
use jarde_jvm::environment::{CallerContext, EnvironmentProblem, ResolutionEnvironment};
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest, Quality};
use jarde_jvm::method_ir::MethodIrAnalysis;
use jarde_jvm::resolver::{ReferenceUse, ResolutionRequest};
use jarde_reader::budget::Budget;
use jarde_reader::classfile::{
    AttributeShell, ClassMemberFacts, CpEntryFacts, MemberHeader, class_constant_pool,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    Diagnostic, ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId, Provenance,
};
use jarde_reader::prepared::PreparedClass;
use jarde_reader::view::LoaderId;

use crate::class_unit::channels::enum_unit::{
    EnumConstantBodyRelationInput, EnumMethodCodeCandidate, EnumSwitchEnvironment,
    EnumSwitchStagingInput, FoldedEnumSwitchHelpersInput, PendingEnumConstantBodyRelation,
    ProvedEnumConstant, census_enum_constant_body_uses as census_enum_constant_body_uses_core,
    certify_enum_int_static_fields as certify_enum_int_static_fields_core,
    prove_folded_enum_switch_helpers as prove_folded_enum_switch_helpers_core,
    resolve_enum_constant_body_relations as resolve_enum_constant_body_relations_core,
    stage_enum_switch_method_groups as stage_enum_switch_method_groups_core,
    validate_enum_constant_child_report,
};
use crate::class_unit::channels::generic_decl::{
    DeclaredBodiesCandidates, DeclaredBodiesClassInput, DeclaredBodiesMutState,
    DeclaredClassTypesInput, GenericCallClassContext, GenericCallMemberInputs, GenericCallMutState,
    GenericCallProjectionInput, GenericPlanCommitter, HeaderInterfaceQuery, MemberUseScan,
    project_declared_method_bodies as project_declared_method_bodies_core,
    project_generic_call_components as project_generic_call_components_core,
    prove_header_interface_definition as prove_header_interface_definition_core,
    prove_selected_direct_generic_superclass,
    stage_declared_class_types as stage_declared_class_types_core,
};
use crate::class_unit::channels::initializers::InitializerProjectionFailure;
use crate::class_unit::channels::override_proof::project_direct_override_annotations as project_direct_override_annotations_core;
use crate::class_unit::channels::record_unit::{
    ProvedRecord, RecordCanonicalConstructor, emit_custom_canonical_record_constructor,
    emit_folded_custom_canonical_record_constructor,
};
use crate::class_unit::channels::sealed_unit::{
    ProvedSealedBase, ProvedSealedChild, SealedBaseDecision, prove_prepared_sealed_base,
    prove_sealed_child_detail, write_proved_sealed_declaration,
};
use crate::class_unit::channels::source_proof::{
    DependencyResult, PreparedEnumSwitchMap, ProvedEnumSwitchMap, ReferenceClassHeader,
    enum_projection_stop_error, integer_constant_publication_len,
    stage_class_source_assert_statements, stage_integer_constant_method_group,
    stage_integer_constant_publication,
};
use crate::class_unit::channels::synthetic_hide::{
    BridgeAdmissionEnvironment, BridgeHeaderLookup, ClosedJarPresentClasses,
    ClosedJarReferenceCheck, ClosedJarReferenceWithhold, MemberUseClosure, SameClassScanOutcome,
    bridge_admission_reference_header, collect_member_use_scans, collect_referenced_class_names,
    environment_is_closed_jar, referenced_classes_are_present,
};
use crate::class_unit::commit::{
    FirstPassBoundary, FirstPassLedger, PlanCommitObserver, bind_report_class_map,
    class_definition_origin, commit_first_pass, commit_post, declaration_hidden,
    derived_origin_seeds, member_slots_plan, method_body_written, method_signature_origin,
    record_post_commit_conflict,
};
use crate::class_unit::driver::method_recovery::{
    CalleeClass, MethodRecoveryCall, MethodRecoveryOptions, recover_method_unit,
};
use crate::class_unit::driver::{
    ClassSourceDriverConfig, ClassSourceHostPort, MethodRecoveryHostPort, SealedHeaderScope,
    run_class_source, to_u64,
};
use crate::class_unit::model::{
    ClassSourceAssemblyContext, FieldDeclaration, FoldedRecordCustomConstructor, MethodDeclaration,
    PhysicalFieldDeclaration, RootFieldDisposition, SlotDisposition, WrittenRoot,
};
use crate::class_unit::plan::{
    CandidatePlan, ClassModificationPlan, CompositionContract, Declaration, Dependency, Edit,
    HiddenRendering, OriginSeed, Placement, ProjectionKind, RelatedUses, Slot,
};
use crate::class_unit::source_model::{
    ClassHeaderParentProof, ClassSourceBodySegment, ClassSourceDeclaration,
    ClassSourceEnumSwitchProof, ClassSourceField, ClassSourceMethod, ClassSourceOutcome,
    ClassSourceReport, ClassSourceRunFacts, MemberFamilyDerivedKind, MemberFamilyDerivedProjection,
    MemberFamilyMethodText, MemberFamilyPhysicalAnchor, ResolvedInnerClass, SameClassFieldUse,
    SameClassInvokeUse, SameClassUseFacts, method_projection_local_edits,
    replayed_method_declaration_ranges,
};
use crate::class_unit::{
    ClassRecoveryWorkspace, ClassWriteError, GenericMethodBodyProofs, GenericReturnCandidates,
    GenericSignatureDispositions, IntegerConstantCandidate, RootClassHeader, code_shell,
    definition_provenance, ends_the_request, member_identity, merge_execution, stop_diagnostic,
    stop_execution, write_proved_record_with_members,
};
use crate::enumswitch::ClassSourceEnumSwitchCandidate;
use crate::evidence::RecoveryEvidenceRequest;
use crate::facts::STRUCTURAL_REFLECTION_METHODS;
use crate::names::SourceClassNames;
use crate::pass::SourceTarget;
use crate::port::{DependencyProofFailure, DependencyProofResult, RecoveryFactPort};
use crate::report::{
    AnonymousAllocationScan, ClassSourceEnumSwitchFieldUse, ClassSourceMethodAst,
    GenericConstructorCandidate,
};
use crate::stop::StopReason;

const POOL_SPELLED_GUARD_PHRASE: &str = "which this text spells in the pool's form";

/// What the record channel published for one class: the regenerated header text and the
/// physical methods and fields it stands for, which the member records keep beside it.
pub(crate) struct RecordSourceProjection {
    pub(crate) written: WrittenRoot,
    pub(crate) methods: Vec<u64>,
    pub(crate) fields: Vec<u64>,
}

/// What the sealed channel settled for one base: the proved header and the bytes it bills, a
/// refusal, or a stop of a header demand.
pub(crate) enum SealedSource {
    Proved {
        base: Box<ProvedSealedBase>,
        children: Vec<ProvedSealedChild>,
        header: String,
        bytes: u64,
    },
    Refused(&'static str, String),
    Stopped(Box<ExecutionReport>, Vec<Diagnostic>),
}

/// One class's proved javac assert pattern: the synthetic switch field this projection hides.
pub struct AssertSugarProjection {
    pub field_index: u64,
}

fn dependency_header_resolution(
    outcome: HeaderDemandOutcome,
    execution: &ExecutionReport,
    environment_problems: &[EnvironmentProblem],
) -> DependencyResult<SelectedHeader> {
    if !matches!(execution, ExecutionReport::Complete { .. }) || !environment_problems.is_empty() {
        return DependencyResult::Unknown;
    }
    match outcome {
        HeaderDemandOutcome::Found(selected) => DependencyResult::Found(selected),
        HeaderDemandOutcome::Missing { uncertain: false } => DependencyResult::Missing,
        HeaderDemandOutcome::Ambiguous { .. } => DependencyResult::Ambiguous,
        HeaderDemandOutcome::Missing { uncertain: true } | HeaderDemandOutcome::Unknown { .. } => {
            DependencyResult::Unknown
        }
    }
}

pub(crate) fn resolve_dependency_read_raw<'a, H: MethodRecoveryHostPort<'a>>(
    host: &mut H,
    enclosing: Option<&PhysicalMethodId>,
    owner: &[u8],
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<Option<(PhysicalDefinitionId, H::ClassRead)>> {
    let loader = host.environment().runtime.load_domain.loader.clone();
    Ok(host
        .resolve_dependency_binding(
            super::DependencyBindingQuery {
                loader: &loader,
                enclosing,
                owner,
            },
            execution,
            None,
            None,
            budget,
        )?
        .found()
        .map(|(binding, read)| (binding.definition, read)))
}

pub(crate) fn resolve_dependency_proof_read<'a, H: MethodRecoveryHostPort<'a>>(
    host: &mut H,
    enclosing: Option<&PhysicalMethodId>,
    owner: &[u8],
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> DependencyProofResult<Option<(PhysicalDefinitionId, H::ClassRead)>> {
    let loader = host.environment().runtime.load_domain.loader.clone();
    let mut stopped = None;
    let result = host.resolve_dependency_binding(
        super::DependencyBindingQuery {
            loader: &loader,
            enclosing,
            owner,
        },
        execution,
        Some(&mut stopped),
        None,
        budget,
    );
    match stopped {
        Some(stop) => Err(stop),
        None => Ok(result
            .map_err(DependencyProofFailure::from)?
            .found()
            .map(|(binding, read)| (binding.definition, read))),
    }
}

pub(crate) fn header_selection(
    report: HeaderDemandReport,
) -> std::result::Result<Option<SelectedHeader>, SealedSource> {
    let HeaderDemandReport {
        outcome,
        execution,
        diagnostics,
        environment_problems,
        ..
    } = report;
    if ends_the_request(&execution) {
        return Err(SealedSource::Stopped(Box::new(execution), diagnostics));
    }
    Ok(
        match dependency_header_resolution(outcome, &execution, &environment_problems) {
            DependencyResult::Found(selected) => Some(selected),
            DependencyResult::Missing | DependencyResult::Ambiguous | DependencyResult::Unknown => {
                None
            }
        },
    )
}

pub(crate) fn prove_sealed_base_and_children<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    definition: &PhysicalDefinitionId,
    prepared: &PreparedClass<'_>,
    budget: &mut Budget,
) -> std::result::Result<SealedSource, StopReason> {
    let base = match prove_prepared_sealed_base(prepared, budget)? {
        SealedBaseDecision::Proved(base) => base,
        SealedBaseDecision::NotSealed => {
            return Ok(SealedSource::Refused(
                "sealed_projection_refused",
                "the PermittedSubclasses attribute is not a legal sealed base".to_owned(),
            ));
        }
        SealedBaseDecision::Refused(reason) => {
            return Ok(SealedSource::Refused("sealed_projection_refused", reason));
        }
    };
    let loader = host.environment().runtime.load_domain.loader.clone();
    let Some(mut scope) = host.open_sealed_header_scope(loader.clone()) else {
        return Ok(SealedSource::Refused(
            "sealed_projection_refused",
            "the request's environment does not open a header demand scope".to_owned(),
        ));
    };
    let base_demand = match scope.demand(&base.internal_name.0, budget) {
        Ok(report) => report,
        Err(error) => {
            host.on_raw_stop_error(&error);
            return Ok(SealedSource::Stopped(
                Box::new(stop_execution(&error, budget)),
                vec![stop_diagnostic(&error, None)],
            ));
        }
    };
    let base_selected = match header_selection(base_demand) {
        Ok(selected) => selected,
        Err(stopped) => return Ok(stopped),
    };
    if base_selected.as_ref().map(|selected| &selected.definition) != Some(definition) {
        return Ok(SealedSource::Refused(
            "sealed_projection_refused",
            "the selected physical base is not the class this request presents".to_owned(),
        ));
    }
    let mut children = Vec::with_capacity(base.permitted.len());
    let mut names = Vec::with_capacity(base.permitted.len());
    for expected in &base.permitted {
        let demand_report = match scope.demand(&expected.0, budget) {
            Ok(report) => report,
            Err(error) => {
                host.on_raw_stop_error(&error);
                return Ok(SealedSource::Stopped(
                    Box::new(stop_execution(&error, budget)),
                    vec![stop_diagnostic(&error, None)],
                ));
            }
        };
        let selected = match header_selection(demand_report) {
            Ok(Some(selected)) => selected,
            Ok(None) => {
                return Ok(SealedSource::Refused(
                    "sealed_projection_refused",
                    format!(
                        "permitted class `{}` is not uniquely present in this JAR",
                        String::from_utf8_lossy(&expected.0)
                    ),
                ));
            }
            Err(stopped) => return Ok(stopped),
        };
        if selected.defining_loader != loader
            || selected.definition.location.snapshot() != definition.location.snapshot()
        {
            return Ok(SealedSource::Refused(
                "sealed_projection_refused",
                format!(
                    "permitted class `{}` is not of this JAR's own loader and snapshot",
                    String::from_utf8_lossy(&expected.0)
                ),
            ));
        }
        let Some(bytes) = selected.bytes() else {
            return Ok(SealedSource::Refused(
                "sealed_projection_refused",
                "a permitted class was selected without its bytes".to_owned(),
            ));
        };
        let proved = prove_sealed_child_detail(&base, expected, &selected.facts, bytes, budget)?;
        let Some(child) = proved else {
            return Ok(SealedSource::Refused(
                "sealed_projection_refused",
                format!(
                    "permitted class `{}` does not meet the supported direct sealed subtype shape",
                    String::from_utf8_lossy(&expected.0)
                ),
            ));
        };
        names.push(child.standalone_name.clone());
        children.push(child);
    }
    let Some(header) = write_proved_sealed_declaration(&base, &names) else {
        return Ok(SealedSource::Refused(
            "sealed_projection_refused",
            "the proved permitted list does not spell a sealed header".to_owned(),
        ));
    };
    Ok(SealedSource::Proved {
        bytes: u64::try_from(header.len()).unwrap_or(u64::MAX),
        base: Box::new(base),
        children,
        header,
    })
}

pub(crate) fn emit_record_custom_constructor<'a>(
    methods: &[ClassSourceMethod],
    find_ast: impl Fn(&PhysicalMethodId) -> Option<&'a ClassSourceMethodAst>,
    source_names: SourceClassNames<'_>,
    proved: &ProvedRecord,
    budget: &mut Budget,
) -> std::result::Result<Option<Option<(u64, String)>>, Error> {
    let RecordCanonicalConstructor::Custom {
        index: ctor_index, ..
    } = proved.canonical_constructor
    else {
        return Ok(Some(None));
    };
    let Some(ctor_method) = methods
        .iter()
        .find(|method| method.item.index == ctor_index)
    else {
        return Ok(None);
    };
    let complete_ctor = matches!(
        &ctor_method.outcome,
        ClassSourceOutcome::Recovered { report, analysis }
            if report.produced()
                && report.quality == Quality::Structured
                && report.fallbacks.is_empty()
                && matches!(&report.execution, ExecutionReport::Complete { .. })
                && matches!(&analysis.execution, ExecutionReport::Complete { .. })
    );
    if !complete_ctor {
        return Ok(None);
    }
    let Some(ast) = find_ast(&ctor_method.item.identity) else {
        return Ok(None);
    };
    match emit_custom_canonical_record_constructor(proved, ast, source_names, budget) {
        Ok(Some(text)) => Ok(Some(Some((ctor_index, text)))),
        Ok(None) => Ok(None),
        Err(stop) => Err(enum_projection_stop_error(
            stop,
            "record custom constructor source emission",
            "record_constructor_emission_stopped",
        )),
    }
}

pub(crate) fn emit_folded_record_custom_constructor<'a>(
    methods: &[ClassSourceMethod],
    find_ast: impl Fn(&PhysicalMethodId) -> Option<&'a ClassSourceMethodAst>,
    source_names: SourceClassNames<'_>,
    proved: &ProvedRecord,
    budget: &mut Budget,
) -> std::result::Result<Option<Option<FoldedRecordCustomConstructor>>, Error> {
    let RecordCanonicalConstructor::Custom {
        index: ctor_index, ..
    } = proved.canonical_constructor
    else {
        return Ok(Some(None));
    };
    let Some(ctor_method) = methods
        .iter()
        .find(|method| method.item.index == ctor_index)
    else {
        return Ok(None);
    };
    let complete_ctor = matches!(
        &ctor_method.outcome,
        ClassSourceOutcome::Recovered { report, analysis }
            if report.produced()
                && report.quality == Quality::Structured
                && report.fallbacks.is_empty()
                && matches!(&report.execution, ExecutionReport::Complete { .. })
                && matches!(&analysis.execution, ExecutionReport::Complete { .. })
    );
    if !complete_ctor {
        return Ok(None);
    }
    let Some(ast) = find_ast(&ctor_method.item.identity) else {
        return Ok(None);
    };
    match emit_folded_custom_canonical_record_constructor(proved, ast, source_names, budget) {
        Ok(Some(custom)) => Ok(Some(Some(custom))),
        Ok(None) => Ok(None),
        Err(stop) => Err(enum_projection_stop_error(
            stop,
            "folded record custom constructor source emission",
            "record_constructor_emission_stopped",
        )),
    }
}

pub(crate) struct RecordSourceProjectionInput<'a> {
    pub(crate) declaration: &'a ClassSourceDeclaration,
    pub(crate) fields: &'a [ClassSourceField],
    pub(crate) methods: &'a [ClassSourceMethod],
    pub(crate) source_names: SourceClassNames<'a>,
    pub(crate) proved: &'a ProvedRecord,
    pub(crate) execution: &'a ExecutionReport,
}

pub(crate) fn project_record_source<'a, O: PlanCommitObserver + ?Sized>(
    ledger: &mut FirstPassLedger,
    input: RecordSourceProjectionInput<'_>,
    find_ast: impl Fn(&PhysicalMethodId) -> Option<&'a ClassSourceMethodAst>,
    budget: &mut Budget,
    observer: &mut O,
) -> std::result::Result<Option<RecordSourceProjection>, Error> {
    let RecordSourceProjectionInput {
        declaration,
        fields,
        methods,
        source_names,
        proved,
        execution,
    } = input;
    let Some(custom_constructor_text) =
        emit_record_custom_constructor(methods, find_ast, source_names, proved, budget)?
    else {
        return Ok(None);
    };

    let mut omitted_method_indices: Vec<u64> = proved.accessor_indices.clone();
    omitted_method_indices.extend([
        proved.object_methods.equals_index,
        proved.object_methods.hash_code_index,
        proved.object_methods.to_string_index,
    ]);
    if let RecordCanonicalConstructor::Generated(ctor_index) = proved.canonical_constructor {
        omitted_method_indices.push(ctor_index);
    }

    let kept_fields = fields.iter().map(|field| {
        if proved.field_indices.contains(&field.item.index) {
            (field.item.index, RootFieldDisposition::OmittedByEnum)
        } else {
            (
                field.item.index,
                RootFieldDisposition::Visible {
                    annotations: field.annotations.uses.as_slice(),
                    declaration: FieldDeclaration::Physical(PhysicalFieldDeclaration {
                        declaration: field.declaration.as_deref(),
                        markers: field.markers.as_slice(),
                    }),
                },
            )
        }
    });
    let kept_methods = methods.iter().map(|method| {
        if omitted_method_indices.contains(&method.item.index) {
            (method.item.index, SlotDisposition::HiddenByProof)
        } else if let Some((ctor_idx, ref text)) = custom_constructor_text
            && method.item.index == ctor_idx
        {
            (
                method.item.index,
                SlotDisposition::ProjectedDeclaration(MethodDeclaration {
                    text: text.as_str(),
                    derived: &[],
                }),
            )
        } else {
            (
                method.item.index,
                SlotDisposition::PhysicalBaseline(method.text.as_str()),
            )
        }
    });
    let presented_methods = methods
        .iter()
        .filter(|method| !omitted_method_indices.contains(&method.item.index))
        .count() as u64;
    let written = match write_proved_record_with_members(
        RootClassHeader {
            this_class: &declaration.item.declaration.this_class,
            name: &proved.simple_name,
            declaration: "",
            annotation_uses: &declaration.annotation_uses,
            annotation_refusals: &declaration.annotation_refusals,
            generic_signature: None,
            generic_refusal: None,
        },
        proved,
        kept_fields,
        kept_methods,
        presented_methods,
        presented_methods,
        execution,
        budget,
    ) {
        Ok(written) => written,
        Err(ClassWriteError::InvalidUnit) => return Ok(None),
        Err(ClassWriteError::Stopped(error)) => return Err(error),
    };
    let definition = &declaration.item.definition;
    let mut edits = vec![Edit::Write {
        slot: Slot::ClassHeader(definition.clone()),
        payload: (),
        compose: None,
        origins: vec![class_definition_origin(definition)],
    }];
    let mut field_indices = Vec::new();
    for index in &proved.field_indices {
        let Some(field) = fields.iter().find(|field| field.item.index == *index) else {
            return Ok(None);
        };
        field_indices.push(*index);
        edits.push(Edit::Hide {
            target: Declaration::Field {
                id: field.item.identity.clone(),
                index: *index,
            },
            rendering: HiddenRendering::Omitted,
            origins: vec![OriginSeed::Metadata(MemberFamilyPhysicalAnchor::Field {
                field: field.item.identity.clone(),
                index: *index,
            })],
        });
    }
    let mut method_indices = Vec::new();
    for index in &omitted_method_indices {
        let Some(method) = methods.iter().find(|method| method.item.index == *index) else {
            return Ok(None);
        };
        method_indices.push(*index);
        edits.push(Edit::Hide {
            target: Declaration::Method {
                id: method.item.identity.clone(),
                index: *index,
            },
            rendering: HiddenRendering::Omitted,
            origins: vec![method_signature_origin(&method.item.identity)],
        });
    }
    let candidate = member_slots_plan(
        ProjectionKind::RecordDeclaration,
        Declaration::Class(definition.clone()),
        RelatedUses::NoAffectedUses,
        Vec::new(),
        edits,
        false,
    );
    Ok(commit_first_pass(
        ledger,
        FirstPassBoundary::RecordDeclaration,
        definition,
        candidate,
        observer,
    )
    .then_some(RecordSourceProjection {
        written,
        methods: method_indices,
        fields: field_indices,
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn project_class_source_assert_statements(
    class_flags: u16,
    this_class: &[u8],
    fields: &[ClassSourceField],
    methods: &mut [ClassSourceMethod],
    method_asts: &[(PhysicalMethodId, ClassSourceMethodAst)],
    field_uses: &[ClassSourceEnumSwitchFieldUse],
    nesting: &ClassSourceAssemblyContext,
    initializer_field_order: Option<&[usize]>,
    enum_projection_taken: bool,
    anonymous_candidate: bool,
    integer_constant_candidates: &[IntegerConstantCandidate],
    staged_member_texts: &[(u64, String)],
    structure_complete: bool,
    execution: &ExecutionReport,
    member_texts: &mut Vec<(u64, String)>,
    member_emissions: &mut Vec<(u64, String, Vec<String>, Vec<ClassSourceBodySegment>)>,
    omitted_methods: &mut Vec<u64>,
    budget: &mut Budget,
) -> std::result::Result<Option<AssertSugarProjection>, InitializerProjectionFailure> {
    let Some((field_index, staged, omitted)) = stage_class_source_assert_statements(
        class_flags,
        this_class,
        fields,
        methods,
        method_asts,
        field_uses,
        nesting.major_version,
        &nesting.resolved_inner_classes,
        initializer_field_order,
        enum_projection_taken,
        anonymous_candidate,
        integer_constant_candidates.len(),
        staged_member_texts.len(),
        structure_complete,
        execution,
        |field| {
            (
                &field.item.name.raw().0,
                &field.item.descriptor.raw().0,
                field.item.access_flags,
                field.item.index,
            )
        },
        |method| {
            (
                method.item.index,
                &method.item.identity,
                match &method.outcome {
                    ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                    _ => None,
                },
            )
        },
        |method| {
            (
                method.declaration.as_deref(),
                method.text.as_str(),
                method.markers.as_slice(),
                &method.annotations,
                &method.item.name,
                &method.item.descriptor,
            )
        },
        budget,
    )?
    else {
        return Ok(None);
    };
    for (position, text, body) in staged {
        let method = &mut methods[position];
        let index = method.item.index;
        method.text = text.clone();
        member_texts.push((index, text));
        member_emissions.push((index, body, Vec::new(), Vec::new()));
    }
    if let Some(position) = omitted {
        omitted_methods.push(methods[position].item.index);
    }
    Ok(Some(AssertSugarProjection { field_index }))
}

struct DriverEnumSwitchEnv<'h, 'a, H: ClassSourceHostPort<'a>> {
    host: &'h mut H,
    diagnostics: &'h mut Vec<Diagnostic>,
    provenance: Option<&'h Provenance>,
    _marker: std::marker::PhantomData<&'a ()>,
}

impl<'a, H: ClassSourceHostPort<'a>> EnumSwitchEnvironment for DriverEnumSwitchEnv<'_, 'a, H> {
    type Failure = DependencyProofFailure;

    fn resolve_header(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> DependencyProofResult<Option<(PhysicalDefinitionId, ClassMemberFacts)>> {
        Ok(
            resolve_dependency_proof_read(self.host, enclosing, owner, execution, budget)?
                .map(|(definition, read)| (definition, self.host.take_read_facts(read))),
        )
    }

    fn analyze_method(
        &mut self,
        method: &PhysicalMethodId,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> DependencyProofResult<MethodIrAnalysis> {
        let analysis = self
            .host
            .analyze_method_ir(method, &AnalysisStage::ALL, budget)?;
        if ends_the_request(&analysis.report().execution) {
            return Err(DependencyProofFailure::Report {
                execution: Box::new(analysis.report().execution.clone()),
                diagnostics: analysis.report().diagnostics.clone(),
            });
        }
        merge_execution(execution, analysis.report().execution.clone());
        Ok(analysis)
    }

    fn analyze_helper_initializer(
        &mut self,
        initializer: &PhysicalMethodId,
        budget: &mut Budget,
    ) -> DependencyProofResult<MethodIrAnalysis> {
        self.host
            .analyze_enum_switch_helper_initializer(initializer, budget)
    }

    fn on_stop(
        &mut self,
        failure: DependencyProofFailure,
        execution: &mut ExecutionReport,
        budget: &Budget,
    ) {
        self.host.on_enum_switch_stop(&failure, budget);
        self.host.on_dependency_stop_consumed(budget, &failure);
        let (stop, stopped_diagnostics) = failure.into_execution(budget, self.provenance.cloned());
        merge_execution(execution, stop);
        self.diagnostics.extend(stopped_diagnostics);
    }

    fn on_prepared(
        &mut self,
        prepared: &mut [(usize, PreparedEnumSwitchMap)],
        budget: &mut Budget,
    ) {
        self.host.on_enum_switch_prepared(prepared, budget);
    }

    fn on_maps(
        &mut self,
        results: &mut [std::result::Result<ProvedEnumSwitchMap, String>],
        budget: &mut Budget,
    ) {
        self.host.on_enum_switch_maps(results, budget);
    }

    fn placement_declaration<'s>(
        &self,
        method: &PhysicalMethodId,
        declaration: Option<&'s str>,
    ) -> Option<&'s str> {
        self.host
            .enum_switch_placement_declaration(method, declaration)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stage_enum_switch_method_groups<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    has_cross_class_scope: bool,
    target: &PhysicalDefinitionId,
    complete: bool,
    methods: &[ClassSourceMethod],
    candidates: &[ClassSourceEnumSwitchCandidate],
    field_uses: &[ClassSourceEnumSwitchFieldUse],
    proofs: &mut Vec<ClassSourceEnumSwitchProof>,
    execution: &mut ExecutionReport,
    diagnostics: &mut Vec<Diagnostic>,
    provenance: Option<&Provenance>,
    budget: &mut Budget,
) -> Option<(Vec<ClassSourceMethod>, Vec<usize>)> {
    let mut env = DriverEnumSwitchEnv {
        host,
        diagnostics,
        provenance,
        _marker: std::marker::PhantomData,
    };
    stage_enum_switch_method_groups_core(
        EnumSwitchStagingInput {
            has_cross_class_scope,
            target,
            complete,
            methods,
            candidates,
            field_uses,
        },
        proofs,
        &mut env,
        execution,
        budget,
    )
}

pub(crate) fn prove_folded_enum_switch_helpers<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    input: FoldedEnumSwitchHelpersInput<'_>,
    execution: &mut ExecutionReport,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget,
) -> Result<Vec<PhysicalDefinitionId>> {
    let mut census_port = host.open_census_port();
    prove_folded_enum_switch_helpers_core(
        input,
        &mut census_port,
        |definition, budget| host.read_definition_bytes_and_facts(definition, budget),
        execution,
        diagnostics,
        budget,
    )
}

struct DriverGenericPlanCommitter<'l, 'o, O: PlanCommitObserver + ?Sized> {
    ledger: &'l mut FirstPassLedger,
    boundary: FirstPassBoundary,
    observer: &'o mut O,
}

impl<O: PlanCommitObserver + ?Sized> GenericPlanCommitter
    for DriverGenericPlanCommitter<'_, '_, O>
{
    fn plan(&self) -> &ClassModificationPlan {
        self.ledger
    }

    fn commit(&mut self, definition: &PhysicalDefinitionId, candidate: CandidatePlan<()>) -> bool {
        commit_first_pass(
            self.ledger,
            self.boundary,
            definition,
            candidate,
            self.observer,
        )
    }
}

pub(crate) fn stage_declared_class_types<P>(
    input: DeclaredClassTypesInput<'_>,
    headers: &mut P,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> DependencyProofResult<
    crate::class_unit::channels::generic_decl::declared_bodies::StagedDeclaredClassTypes,
>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
{
    headers.set_enclosing(None);
    let projected = stage_declared_class_types_core(input, headers, budget);
    let effects = headers.take_effects();
    if let Some(report) = effects.execution {
        merge_execution(execution, report);
    }
    projected
}

pub(crate) fn project_declared_method_bodies<O: PlanCommitObserver + ?Sized>(
    plan: &mut FirstPassLedger,
    input: DeclaredBodiesClassInput<'_>,
    staged: DeclaredBodiesCandidates,
    state: DeclaredBodiesMutState<'_>,
    observer: &mut O,
    budget: &mut Budget,
) -> Result<()> {
    let mut committer = DriverGenericPlanCommitter {
        ledger: plan,
        boundary: FirstPassBoundary::DeclaredGenericTypes,
        observer,
    };
    project_declared_method_bodies_core(&mut committer, input, staged, state, budget)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn project_generic_call_components<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    inputs: Vec<GenericCallProjectionInput>,
    methods: &mut [ClassSourceMethod],
    body_proofs: &mut GenericMethodBodyProofs,
    dispositions: &mut GenericSignatureDispositions,
    generic_returns: &GenericReturnCandidates,
    method_headers: &[MemberHeader],
    invokes: &[SameClassInvokeUse],
    field_uses: &[SameClassFieldUse],
    member_use_scans: &[MemberUseScan],
    method_asts: &[(
        PhysicalMethodId,
        ClassSourceMethodAst,
        Option<GenericConstructorCandidate>,
        Option<AnonymousAllocationScan>,
    )],
    class_internal: &[u8],
    class_scope: &[jarde_reader::signature::TypeParameterErasure],
    class_parameters: &[jarde_reader::signature::TypeParameter],
    class_signature_present: bool,
    class_flags: u16,
    class_superclass: Option<&[u8]>,
    class_interfaces: &[Vec<u8>],
    resolved_inner_classes: &[ResolvedInnerClass],
    physical_fields: &[MemberHeader],
    bytes: &[u8],
    pool: &[CpEntryFacts],
    use_facts: SameClassUseFacts<'_>,
    definition: &PhysicalDefinitionId,
    plan: &mut FirstPassLedger,
    source_target: SourceTarget,
    budget: &mut Budget,
) -> Result<()> {
    // Capture the observer and fault hook through one `RefCell<&mut H>` so both `committer`
    // and the fault closure borrow `host` sequentially without double-mutable-borrow conflict.
    let host_cell = std::cell::RefCell::new(host);
    struct CellCommitter<'l, 'c, H> {
        ledger: &'l mut FirstPassLedger,
        host: &'c std::cell::RefCell<&'c mut H>,
    }
    impl<'a, H: ClassSourceHostPort<'a>> GenericPlanCommitter for CellCommitter<'_, '_, H> {
        fn plan(&self) -> &ClassModificationPlan {
            self.ledger
        }

        fn commit(
            &mut self,
            definition: &PhysicalDefinitionId,
            candidate: CandidatePlan<()>,
        ) -> bool {
            let mut host = self.host.borrow_mut();
            commit_first_pass(
                self.ledger,
                FirstPassBoundary::GenericCallComponent,
                definition,
                candidate,
                *host,
            )
        }
    }
    let mut committer = CellCommitter {
        ledger: plan,
        host: &host_cell,
    };
    project_generic_call_components_core(
        inputs,
        GenericCallClassContext {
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
        },
        GenericCallMemberInputs {
            generic_returns,
            method_headers,
            invokes,
            field_uses,
            member_use_scans,
            method_asts,
            use_facts,
        },
        GenericCallMutState {
            methods,
            body_proofs,
            dispositions,
        },
        &mut committer,
        |owner, caller| {
            host_cell
                .borrow_mut()
                .next_generic_call_inventory_fault(owner, caller)
        },
        budget,
    )
}

enum LambdaCompanionUseFailure {
    Stopped {
        execution: Box<ExecutionReport>,
        error: Option<Box<Error>>,
        diagnostics: Vec<Diagnostic>,
    },
    Incomplete,
}

#[allow(clippy::too_many_arguments)]
fn collect_lambda_companion_use_scans<P>(
    port: &mut P,
    loader: &LoaderId,
    stages: &[AnalysisStage],
    definition: &PhysicalDefinitionId,
    methods: &[MemberHeader],
    existing: &[MemberUseScan],
    capture_bootstrap: bool,
    budget: &mut Budget,
) -> std::result::Result<Vec<MemberUseScan>, LambdaCompanionUseFailure>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
{
    let members: Vec<PhysicalMethodId> = methods
        .iter()
        .filter(|member| code_shell(member).is_some())
        .map(|member| member_identity(definition, member))
        .collect();
    let result = match collect_member_use_scans(
        port,
        loader,
        stages,
        &members,
        existing,
        capture_bootstrap,
        budget,
    ) {
        Ok(MemberUseClosure::Ready(scans)) => Ok(scans),
        Ok(MemberUseClosure::Incomplete) => Err(LambdaCompanionUseFailure::Incomplete),
        Err(DependencyProofFailure::Error(error))
            if ends_the_request(&stop_execution(&error, budget)) =>
        {
            Err(LambdaCompanionUseFailure::Stopped {
                execution: Box::new(stop_execution(&error, budget)),
                error: Some(Box::new(error)),
                diagnostics: Vec::new(),
            })
        }
        Err(DependencyProofFailure::Error(_)) => Err(LambdaCompanionUseFailure::Incomplete),
        Err(DependencyProofFailure::Report {
            execution,
            diagnostics,
        }) => Err(LambdaCompanionUseFailure::Stopped {
            execution,
            error: None,
            diagnostics,
        }),
    };
    let _effects = port.take_effects();
    result
}

pub(crate) struct SameClassMemberUseQuery<'a> {
    pub(crate) loader: &'a LoaderId,
    pub(crate) stages: &'a [AnalysisStage],
    pub(crate) definition: &'a PhysicalDefinitionId,
    pub(crate) methods: &'a [MemberHeader],
    pub(crate) existing: &'a [MemberUseScan],
    pub(crate) capture_bootstrap: bool,
}

pub(crate) fn collect_same_class_member_uses<P>(
    class_port: Option<&mut P>,
    query: SameClassMemberUseQuery<'_>,
    class_provenance: Option<Provenance>,
    budget: &mut Budget,
) -> SameClassScanOutcome
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
{
    let SameClassMemberUseQuery {
        loader,
        stages,
        definition,
        methods,
        existing,
        capture_bootstrap,
    } = query;
    let Some(port) = class_port else {
        return SameClassScanOutcome::Incomplete;
    };
    match collect_lambda_companion_use_scans(
        port,
        loader,
        stages,
        definition,
        methods,
        existing,
        capture_bootstrap,
        budget,
    ) {
        Ok(scans) => {
            let bootstrap_captured = scans.iter().any(|scan| scan.bootstrap_captured);
            SameClassScanOutcome::Ready {
                scans,
                bootstrap_captured,
            }
        }
        Err(LambdaCompanionUseFailure::Incomplete) => SameClassScanOutcome::Incomplete,
        Err(LambdaCompanionUseFailure::Stopped {
            execution,
            error,
            mut diagnostics,
        }) => {
            if let Some(error) = error {
                diagnostics.push(stop_diagnostic(&error, class_provenance));
            }
            SameClassScanOutcome::Stopped {
                execution: *execution,
                diagnostics,
            }
        }
    }
}

pub(crate) struct DriverBridgeAdmissionEnv<'h, 'p, 'a, H: ClassSourceHostPort<'a>, P> {
    pub(crate) host: &'h mut H,
    pub(crate) facts: &'h ClassMemberFacts,
    pub(crate) definition: &'h PhysicalDefinitionId,
    pub(crate) stages: &'h [AnalysisStage],
    pub(crate) class_port: Option<&'p mut P>,
    pub(crate) class_provenance: Option<Provenance>,
    pub(crate) walk_cache: BTreeMap<(String, Vec<u8>), ReferenceClassHeader>,
    pub(crate) _marker: std::marker::PhantomData<&'a ()>,
}

impl<'a, H, P> BridgeAdmissionEnvironment for DriverBridgeAdmissionEnv<'_, '_, 'a, H, P>
where
    H: ClassSourceHostPort<'a>,
    P: RecoveryFactPort<Error = DependencyProofFailure>,
{
    fn resolve_reference_header(
        &mut self,
        loader: &LoaderId,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> Result<Option<ReferenceClassHeader>> {
        let environment = self.host.environment().clone();
        bridge_admission_reference_header(
            BridgeHeaderLookup {
                environment: &environment,
                facts: self.facts,
                definition: self.definition,
                loader,
                owner,
            },
            &mut self.walk_cache,
            execution,
            |loader, owner, execution, budget| {
                let selected = self.host.resolve_dependency_binding(
                    super::DependencyBindingQuery {
                        loader,
                        enclosing: None,
                        owner,
                    },
                    execution,
                    None,
                    None,
                    budget,
                )?;
                Ok(selected.found().map(|(binding, read)| {
                    (
                        binding.loader,
                        binding.definition,
                        self.host.take_read_facts(read),
                    )
                }))
            },
            budget,
        )
    }

    fn read_definition_bytes_and_facts(
        &mut self,
        target_definition: &PhysicalDefinitionId,
        budget: &mut Budget,
    ) -> Result<Option<(Vec<u8>, ClassMemberFacts)>> {
        match self
            .host
            .read_definition_bytes_and_facts(target_definition, budget)
        {
            Ok(read) => Ok(read),
            Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => Err(error),
            Err(_) => Ok(None),
        }
    }

    fn resolve_symbol_for_bridge(
        &mut self,
        member: &PhysicalMethodId,
        owner: &[u8],
        use_kind: ReferenceUse,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> Result<jarde_jvm::resolver::ResolutionReport> {
        let environment = self.host.environment().clone();
        let target = if use_kind == ReferenceUse::ClassReference {
            jarde_reader::model::SymbolRef::Class {
                owner: JvmBytes(owner.to_vec()),
            }
        } else {
            jarde_reader::model::SymbolRef::Method {
                owner: JvmBytes(owner.to_vec()),
                name: member.name.clone(),
                descriptor: member.descriptor.clone(),
            }
        };
        let resolution = self.host.resolve_symbol(
            &ResolutionRequest {
                environment: environment.clone(),
                target,
                use_kind,
                caller: CallerContext {
                    loader: environment.runtime.load_domain.loader,
                    enclosing: Some(member.clone()),
                },
                dispatch: None,
            },
            budget,
        )?;
        merge_execution(execution, resolution.execution.clone());
        Ok(resolution)
    }

    fn present_classes_in_closed_jar(
        &mut self,
        provenance: Option<Provenance>,
        budget: &mut Budget,
    ) -> ClosedJarPresentClasses {
        self.host.closed_jar_present_classes(provenance, budget)
    }

    fn collect_member_uses(
        &mut self,
        existing: &[MemberUseScan],
        capture_bootstrap: bool,
        budget: &mut Budget,
    ) -> SameClassScanOutcome {
        let loader = self.host.environment().runtime.load_domain.loader.clone();
        collect_same_class_member_uses(
            self.class_port.as_deref_mut(),
            SameClassMemberUseQuery {
                loader: &loader,
                stages: self.stages,
                definition: self.definition,
                methods: &self.facts.methods,
                existing,
                capture_bootstrap,
            },
            self.class_provenance.clone(),
            budget,
        )
    }
}

pub(crate) fn closed_jar_reference_check<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    class_bytes: &[u8],
    field_descriptors: &[&[u8]],
    method_descriptors: &[&[u8]],
    provenance: Option<Provenance>,
    budget: &mut Budget,
) -> ClosedJarReferenceCheck {
    let pool = match class_constant_pool(class_bytes, budget) {
        Ok(pool) => pool,
        Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
            host.on_raw_stop_error(&error);
            return ClosedJarReferenceCheck::Stopped {
                execution: Box::new(stop_execution(&error, budget)),
                diagnostics: vec![stop_diagnostic(&error, provenance)],
            };
        }
        Err(_) => return ClosedJarReferenceCheck::Withhold(ClosedJarReferenceWithhold::Unreadable),
    };
    let Some(referenced) =
        collect_referenced_class_names(&pool, field_descriptors, method_descriptors)
    else {
        return ClosedJarReferenceCheck::Withhold(ClosedJarReferenceWithhold::Unreadable);
    };
    let present = match host.closed_jar_present_classes(provenance, budget) {
        ClosedJarPresentClasses::Present(present) => present,
        ClosedJarPresentClasses::Withhold(reason) => {
            return ClosedJarReferenceCheck::Withhold(reason);
        }
        ClosedJarPresentClasses::Stopped {
            execution,
            diagnostics,
        } => {
            return ClosedJarReferenceCheck::Stopped {
                execution: Box::new(execution),
                diagnostics,
            };
        }
    };
    if referenced_classes_are_present(&referenced, &present) {
        ClosedJarReferenceCheck::Present
    } else {
        ClosedJarReferenceCheck::Withhold(ClosedJarReferenceWithhold::Missing)
    }
}

pub(crate) fn selected_scope_is_closed_jar(
    snapshot_count: usize,
    environment: &ResolutionEnvironment,
) -> bool {
    environment_is_closed_jar(snapshot_count, environment)
}

pub(crate) fn project_direct_override_annotations<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    report: &mut ClassSourceReport,
    plan: &mut ClassModificationPlan,
    budget: &mut Budget,
) -> Result<()> {
    let host_cell = std::cell::RefCell::new(host);
    project_direct_override_annotations_core(
        report,
        plan,
        |definition, budget| {
            Ok(host_cell
                .borrow_mut()
                .read_definition_bytes_and_facts(definition, budget)?
                .map(|(_, facts)| facts))
        },
        |parent_name, execution, budget| {
            let mut host = host_cell.borrow_mut();
            let resolved =
                resolve_dependency_read_raw(*host, None, parent_name, execution, budget)?;
            Ok(resolved.map(|(definition, read)| (definition, host.take_read_facts(read))))
        },
        |plan, candidate| commit_post(plan, candidate, *host_cell.borrow_mut()).map_err(Box::new),
        budget,
    )
}

/// Resolved direct generic superclass returned when its generic class declaration is proved.
pub(crate) struct ResolvedDirectGenericSuperclass {
    pub(crate) loader: LoaderId,
    pub(crate) definition: PhysicalDefinitionId,
    pub(crate) bytes: Vec<u8>,
    pub(crate) facts: ClassMemberFacts,
}

pub(crate) fn prove_direct_generic_superclass_parent<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    child: &PhysicalDefinitionId,
    parent_name: &[u8],
    argument_count: usize,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<Option<ResolvedDirectGenericSuperclass>> {
    let loader = host.environment().runtime.load_domain.loader.clone();
    let Some((binding, read)) = host
        .resolve_dependency_binding(
            super::DependencyBindingQuery {
                loader: &loader,
                enclosing: None,
                owner: parent_name,
            },
            execution,
            None,
            None,
            budget,
        )?
        .found()
    else {
        return Ok(None);
    };
    let bytes = host.read_bytes(&read).to_vec();
    let facts = host.take_read_facts(read);
    let proved = prove_selected_direct_generic_superclass(
        child,
        &binding.definition,
        parent_name,
        argument_count,
        &facts,
        &bytes,
        budget,
    )?;
    Ok(proved.then_some(ResolvedDirectGenericSuperclass {
        loader: binding.loader,
        definition: binding.definition,
        bytes,
        facts,
    }))
}

pub(crate) fn prove_header_interface_definition<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    is_single_class_policy: bool,
    child: &PhysicalDefinitionId,
    interface_name: &[u8],
    argument_count: usize,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<ClassHeaderParentProof> {
    let environment = host.environment().clone();
    let host_cell = std::cell::RefCell::new(host);
    prove_header_interface_definition_core(
        HeaderInterfaceQuery {
            environment: &environment,
            is_single_class_policy,
            child,
            interface_name,
            argument_count,
        },
        |owner, execution, budget| {
            let mut host = host_cell.borrow_mut();
            let resolved = resolve_dependency_read_raw(*host, None, owner, execution, budget)?;
            Ok(resolved.map(|(definition, read)| {
                let bytes = host.read_bytes(&read).to_vec();
                let facts = host.take_read_facts(read);
                (definition, bytes, facts)
            }))
        },
        |owner, budget| {
            host_cell.borrow_mut().resolve_symbol(
                &ResolutionRequest {
                    environment: environment.clone(),
                    target: jarde_reader::model::SymbolRef::Class {
                        owner: JvmBytes(owner.to_vec()),
                    },
                    use_kind: ReferenceUse::ClassReference,
                    caller: CallerContext {
                        loader: environment.runtime.load_domain.loader.clone(),
                        enclosing: None,
                    },
                    dispatch: None,
                },
                budget,
            )
        },
        execution,
        budget,
    )
}

pub(crate) struct EnumIntStaticFieldsTarget<'a> {
    pub(crate) enum_owner: &'a [u8],
    pub(crate) enum_bytes: &'a [u8],
    pub(crate) enum_attributes: &'a [AttributeShell],
    pub(crate) enum_pool: &'a [CpEntryFacts],
    pub(crate) constants: &'a [ProvedEnumConstant],
}

pub(crate) fn certify_enum_int_static_fields<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    target: EnumIntStaticFieldsTarget<'_>,
    enclosing: &PhysicalMethodId,
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<Option<String>> {
    let EnumIntStaticFieldsTarget {
        enum_owner,
        enum_bytes,
        enum_attributes,
        enum_pool,
        constants,
    } = target;
    certify_enum_int_static_fields_core(
        enum_owner,
        enum_bytes,
        enum_attributes,
        enum_pool,
        constants,
        |owner, budget| {
            let resolved =
                resolve_dependency_read_raw(host, Some(enclosing), owner, execution, budget)?;
            Ok(resolved.map(|(_, read)| {
                let bytes = host.read_bytes(&read).to_vec();
                let facts = host.take_read_facts(read);
                (bytes, facts)
            }))
        },
        budget,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_enum_constant_body_relations<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    enum_definition: &PhysicalDefinitionId,
    enum_bytes: &[u8],
    enum_attributes: &[AttributeShell],
    enum_nesting: &ClassSourceAssemblyContext,
    enum_pool: &[CpEntryFacts],
    enum_owner: &[u8],
    enum_access_flags: u16,
    enum_interfaces: &[Vec<u8>],
    fields: &[MemberHeader],
    source_fields: &[ClassSourceField],
    methods: &[MemberHeader],
    code_candidates: &[EnumMethodCodeCandidate],
    allocation_scans: &[(PhysicalMethodId, Option<AnonymousAllocationScan>)],
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<crate::class_unit::channels::enum_unit::body::EnumConstantBodyRelations> {
    resolve_enum_constant_body_relations_core(
        EnumConstantBodyRelationInput {
            enum_definition,
            enum_bytes,
            enum_attributes,
            enum_nesting,
            enum_pool,
            enum_owner,
            enum_access_flags,
            enum_interfaces,
            fields,
            source_fields,
            methods,
            code_candidates,
            allocation_scans,
        },
        |enclosing, owner, budget| {
            let resolved =
                resolve_dependency_read_raw(host, Some(enclosing), owner, execution, budget)?;
            Ok(resolved.map(|(definition, read)| {
                let bytes = host.read_bytes(&read).to_vec();
                let facts = host.take_read_facts(read);
                (definition, bytes, facts)
            }))
        },
        budget,
    )
}

pub(crate) fn prove_enum_constant_child_body<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    config: &ClassSourceDriverConfig,
    relation: &PendingEnumConstantBodyRelation,
    enum_methods: &[MemberHeader],
    evidence: &RecoveryEvidenceRequest,
    budget: &mut Budget,
) -> Result<(
    std::result::Result<Vec<ClassSourceMethod>, String>,
    ExecutionReport,
)> {
    if let Err(reason) = &relation.child_code_evidence {
        return Ok((
            Err(reason.clone()),
            ExecutionReport::Complete {
                usage: budget.usage(),
            },
        ));
    }
    let mut execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let mut diagnostics = Vec::new();
    let Some(bound) =
        host.bind_definition_class(&relation.subclass, &mut execution, &mut diagnostics, budget)?
    else {
        return Ok((
            Err("the selected child source is not a unique physical class".to_owned()),
            ExecutionReport::Complete {
                usage: budget.usage(),
            },
        ));
    };
    let child = run_class_source(
        host,
        config,
        evidence,
        bound,
        execution,
        diagnostics,
        budget,
    )?;
    validate_enum_constant_child_report(&child, relation, enum_methods, budget)
}

pub(crate) fn census_enum_constant_body_uses<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    enum_definition: &PhysicalDefinitionId,
    enum_methods: &[MemberHeader],
    relations: &mut [PendingEnumConstantBodyRelation],
    execution: &mut ExecutionReport,
    budget: &mut Budget,
) -> Result<()> {
    let root_count = host.environment().runtime.load_domain.roots.len();
    let mut census_port = host.open_census_port();
    census_enum_constant_body_uses_core(
        &mut census_port,
        root_count,
        enum_definition,
        enum_methods,
        relations,
        execution,
        budget,
    )
}

pub fn project_class_source_integer_constant_names<O: PlanCommitObserver + ?Sized>(
    observer: &mut O,
    plan: &mut ClassModificationPlan,
    report: &mut ClassSourceReport,
    workspace: &ClassRecoveryWorkspace,
    asts: &[(
        PhysicalMethodId,
        ClassSourceMethodAst,
        Option<GenericConstructorCandidate>,
        Option<AnonymousAllocationScan>,
    )],
    budget: &mut Budget,
) -> Result<()> {
    observer.on_integer_constant_group_boundary(report, budget);

    let Some(projected) = stage_integer_constant_method_group(
        &report.execution,
        &workspace.integer_constant_candidates,
        &report.methods,
        asts,
        &report.projection_inputs.member_texts,
        |candidate| (candidate.value, candidate.name.as_str()),
        |method| {
            (
                method.item.index,
                &method.item.identity,
                &method.item.descriptor.raw().0,
                match &method.outcome {
                    ClassSourceOutcome::Recovered { report, .. } => Some(report.as_ref()),
                    _ => None,
                },
            )
        },
        |method| {
            (
                method.declaration.as_deref(),
                method.text.as_str(),
                method.markers.as_slice(),
                &method.annotations,
            )
        },
        |entry| (&entry.0, &entry.1),
        |staged| staged.member,
        |method, field, start, end, bci| MemberFamilyDerivedProjection {
            kind: MemberFamilyDerivedKind::IntegerConstantName,
            start,
            end,
            anchors: vec![
                MemberFamilyPhysicalAnchor::Field {
                    field: field.field.clone(),
                    index: field.index,
                },
                MemberFamilyPhysicalAnchor::MethodPoint {
                    method: method.item.identity.clone(),
                    bci,
                },
            ],
        },
        |method, text, derived| MemberFamilyMethodText {
            index: method.item.index,
            text,
            derived,
        },
        budget,
    )?
    else {
        return Ok(());
    };
    let Some(method_edits) = method_projection_local_edits(report, projected) else {
        return Ok(());
    };
    let Some(published_len) = integer_constant_publication_len(
        report.text.len(),
        method_edits.iter().map(|(_, edit)| edit),
    ) else {
        return Ok(());
    };
    let Some(staged_method_texts) = stage_integer_constant_publication(
        published_len.saturating_sub(report.text.len()),
        &report.methods,
        &method_edits,
        |method| method.item.index,
        |(index, edit)| (*index, edit.text.as_str()),
        budget,
    )?
    else {
        return Ok(());
    };
    let mut edits = Vec::new();
    let mut dependencies = Vec::new();
    let mut seen_fields = Vec::new();
    for (index, staged) in &method_edits {
        for projection in &staged.derived {
            for anchor in &projection.anchors {
                if let MemberFamilyPhysicalAnchor::Field { field, index } = anchor
                    && !seen_fields.iter().any(|seen| seen == field)
                {
                    seen_fields.push(field.clone());
                    dependencies.push(Dependency::SourceDeclarationVisible(Declaration::Field {
                        id: field.clone(),
                        index: *index,
                    }));
                }
            }
        }
        let Some(method) = report
            .methods
            .iter()
            .find(|method| method.item.index == *index)
        else {
            continue;
        };
        if declaration_hidden(plan, &method.item.identity) {
            continue;
        }
        edits.push(Edit::Write {
            slot: Slot::MethodBody {
                id: method.item.identity.clone(),
                index: method.item.index,
            },
            payload: (),
            compose: method_body_written(plan, &method.item.identity)
                .then_some(CompositionContract::FoldRespellEmission),
            origins: derived_origin_seeds(&staged.derived),
        });
    }
    if edits.is_empty() {
        return Ok(());
    }
    let primary = match &edits[0] {
        Edit::Write { slot, .. } => slot.owner_declaration(),
        Edit::Hide { target, .. } => target.clone(),
        Edit::Marker { .. } => Declaration::Class(report.class.clone()),
    };
    let base = plan.ensure_text_bound(&report.text);
    if plan.text() != Some(report.text.as_str()) {
        return Ok(());
    }
    let committed = match commit_post(
        plan,
        CandidatePlan {
            channel: ProjectionKind::IntegerConstantNames,
            primary,
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies,
            edits,
            placement: Placement::LocalReplacements {
                base,
                edits: method_edits.into_iter().map(|(_, edit)| edit).collect(),
                carried_derived: Vec::new(),
            },
            require_closed_uses: false,
        },
        observer,
    ) {
        Ok(committed) => committed,
        Err(conflict) => {
            record_post_commit_conflict(plan, report, &conflict, budget);
            return Ok(());
        }
    };
    for (method, staged) in report.methods.iter_mut().zip(staged_method_texts) {
        if let Some(text) = staged {
            method.text = text;
        }
    }
    report.text = committed
        .new_text
        .expect("a local replacement group produces text");
    bind_report_class_map(report, plan);
    report.integer_constant_projections = committed.placed_derived;
    Ok(())
}

pub fn rerun_pool_spelled_structural_reads<
    'a,
    H: MethodRecoveryHostPort<'a> + PlanCommitObserver,
>(
    host: &mut H,
    evidence: &RecoveryEvidenceRequest,
    report: &mut ClassSourceReport,
    nested_members: &[String],
    plan: &mut ClassModificationPlan,
    budget: &mut Budget,
) -> Result<()> {
    let candidates: Vec<usize> = report
        .methods
        .iter()
        .enumerate()
        .filter(|(_, method)| {
            let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
                return false;
            };
            nested_members.iter().any(|name| {
                STRUCTURAL_REFLECTION_METHODS.iter().any(|read| {
                    body.text.contains(&format!("{name}.class.{read}("))
                        || body.text.contains(&format!("{name}[].class.{read}("))
                })
            })
        })
        .map(|(index, _)| index)
        .collect();
    let replayed = (!candidates.is_empty())
        .then(|| replayed_method_declaration_ranges(report))
        .flatten();
    let mut declaration_ranges: Vec<Option<Range<usize>>> = candidates
        .iter()
        .map(|&index| {
            replayed
                .as_ref()?
                .get(&report.methods[index].item.index)
                .cloned()
        })
        .collect();
    for (candidate_at, index) in candidates.into_iter().enumerate() {
        budget.poll()?;
        let identity = report.methods[index].item.identity.clone();
        let request = MethodAnalysisRequest {
            environment: host.environment().clone(),
            method: identity.clone(),
            stages: report.stages.clone(),
        };
        let analyzed = match host.analyze_method_ir(&identity, &report.stages, budget) {
            Ok(analyzed) => analyzed,
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut report.execution, stop_execution(&error, budget));
                report.diagnostics.push(stop_diagnostic(
                    &error,
                    Some(definition_provenance(&report.class)),
                ));
                return Err(error);
            }
        };
        merge_execution(&mut report.execution, analyzed.report().execution.clone());
        if ends_the_request(&report.execution) {
            return Ok(());
        }
        let rerun = match recover_method_unit(
            host,
            MethodRecoveryCall {
                request: &request,
                callee_class: CalleeClass::None,
                evidence,
            },
            analyzed,
            MethodRecoveryOptions {
                source_target: report.source_target,
                pool_spelled_members: true,
                ..Default::default()
            },
            None::<&mut H::FactPort<'_>>,
            budget,
        ) {
            Ok((rerun, ..)) => rerun,
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut report.execution, stop_execution(&error, budget));
                report.diagnostics.push(stop_diagnostic(
                    &error,
                    Some(definition_provenance(&report.class)),
                ));
                return Err(error);
            }
        };
        merge_execution(&mut report.execution, rerun.analysis.execution.clone());
        merge_execution(&mut report.execution, rerun.recovery.execution.clone());
        if ends_the_request(&report.execution) {
            return Ok(());
        }
        if !rerun.recovery.text.contains(POOL_SPELLED_GUARD_PHRASE) {
            continue;
        }
        let analysis = ClassSourceRunFacts {
            execution: rerun.analysis.execution.clone(),
            diagnostics: to_u64(rerun.analysis.diagnostics.len())?,
        };
        let rerun_record = report.methods[index]
            .clone()
            .with_rerun_body(Box::new(rerun.recovery), analysis);
        let Some(range) = declaration_ranges[candidate_at].clone() else {
            continue;
        };
        let previous_text = report.methods[index].text.as_str();
        if range.len() != previous_text.len()
            || report.text.get(range.clone()) != Some(previous_text)
        {
            continue;
        }
        let (offset, old_end) = (range.start, range.end);
        if declaration_hidden(plan, &identity) {
            continue;
        }
        let base = plan.ensure_text_bound(&report.text);
        if plan.text() != Some(report.text.as_str()) {
            continue;
        }
        let method_index = report.methods[index].item.index;
        let committed = match commit_post(
            plan,
            CandidatePlan {
                channel: ProjectionKind::PoolSpelledFallback,
                primary: Declaration::Method {
                    id: identity.clone(),
                    index: method_index,
                },
                uses: RelatedUses::NoAffectedUses,
                effects: Vec::new(),
                dependencies: Vec::new(),
                edits: vec![Edit::Write {
                    slot: Slot::MethodBody {
                        id: identity,
                        index: method_index,
                    },
                    payload: (),
                    compose: method_body_written(plan, &report.methods[index].item.identity)
                        .then_some(CompositionContract::BaselineFallbackSelection),
                    origins: vec![method_signature_origin(
                        &report.methods[index].item.identity,
                    )],
                }],
                placement: Placement::LocalReplacement {
                    base,
                    old: offset..old_end,
                    text: rerun_record.text.clone(),
                    derived: Vec::new(),
                },
                require_closed_uses: false,
            },
            host,
        ) {
            Ok(committed) => committed,
            Err(conflict) => {
                record_post_commit_conflict(plan, report, &conflict, budget);
                continue;
            }
        };
        report.text = committed
            .new_text
            .expect("a method replacement produces text");
        let delta = isize::try_from(rerun_record.text.len())
            .ok()
            .zip(isize::try_from(old_end - offset).ok())
            .and_then(|(after, before)| after.checked_sub(before));
        for later in declaration_ranges.iter_mut().skip(candidate_at + 1) {
            let Some(later_range) = later.clone() else {
                continue;
            };
            if old_end <= later_range.start {
                *later = delta.and_then(|delta| {
                    let shift = |point: usize| -> Option<usize> {
                        if delta >= 0 {
                            point.checked_add(usize::try_from(delta).ok()?)
                        } else {
                            let magnitude = usize::try_from(delta.checked_neg()?).ok()?;
                            point.checked_sub(magnitude)
                        }
                    };
                    Some(shift(later_range.start)?..shift(later_range.end)?)
                });
            } else if later_range.start <= offset && old_end <= later_range.end {
                *later = None;
            }
        }
        bind_report_class_map(report, plan);
        let replaced_identity = &rerun_record.item.identity;
        for proof in &mut report.enum_switch_proofs {
            if &proof.member == replaced_identity && proof.projected {
                proof.projected = false;
                proof.refusal = Some("superseded by pool-spelled structural fallback".to_owned());
            }
        }
        report.methods[index] = rerun_record;
    }
    Ok(())
}
