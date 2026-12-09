//! Class-source recovery driver: physical class preparation (`prepare_physical_class_source`),
//! root family assembly (`run_class_source`), named [`PreparedClassUnit`] handoff, internal
//! [`ClassUnitPreparationPort`] collapse, and minimal host/adapter port traits.

pub mod method_recovery;
pub mod projections;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::marker::PhantomData;
use std::sync::Arc;

use jarde_jvm::callee::{CalleeCandidate, CalleeReadReport};
use jarde_jvm::engine::HeaderDemandReport;
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest, NoBodyKind, Quality, Representation};
use jarde_jvm::method_ir::{MethodIr, MethodIrAnalysis};
use jarde_jvm::resolver::{ResolutionReport, ResolutionRequest, ResolvedMemberRef};
use jarde_reader::accounting::with_usage;
use jarde_reader::budget::{Budget, BudgetDimension, CountedBudgetDimension};
use jarde_reader::classfile::{
    AttributeShell, ClassMemberFacts, CpEntryFacts, CpEntryKind, MemberHeader, MemberTablePhase,
    MemberTableStop, attribute_facts, class_constant_pool, class_facts_shared,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ClassDeclarationItem, Coverage, CoverageDimension, CoverageRange, CoverageState, Diagnostic,
    DiagnosticSeverity, ExecutionReport, FieldItem, JvmBytes, MemberBodyEvidence, MemberKey,
    MethodItem, PhysicalDefinitionId, PhysicalMemberId, PhysicalMethodId, Provenance,
    TerminationReason,
};
use jarde_reader::prepared::{PreparedClass, PreparedClassRead};
use jarde_reader::view::{LoaderId, PhysicalView};

use crate::artifact::ArtifactDependency;
use crate::class_unit::channels::enum_unit::{
    EnumClassDeclarationView, EnumConstantBodyGroupInput, FoldedEnumSwitchHelpersInput,
    OrdinaryEnumProjectionInput, OrdinaryEnumProjectionOutcome, PendingEnumConstantBodyRelation,
    collect_projected_folded_children, enum_field_views, enum_method_views, may_capture_group_code,
    project_ordinary_enum_source,
    prove_class_source_enum_constant_body_group as prove_enum_constant_body_group, prove_group,
};
use crate::class_unit::channels::generic_decl::{
    DeclaredBodiesCandidates, DeclaredBodiesClassInput, DeclaredBodiesMutState,
    DeclaredClassTypesInput, GenericCallInventoryFaultAction, GenericCallProjectionInput,
    MemberUseScan, attach_same_class_field_receivers,
    generic_call_signature_needs_transaction_from_member as generic_call_signature_needs_transaction,
    same_class_published_method_parameters,
};
use crate::class_unit::channels::initializers::{
    InitializerProjectionFailure, InstanceArrayInitializerInput, StaticInitializerGroupInput,
    initializer_projection_stop, project_instance_array_initializer_group,
    project_static_initializer_group,
    prove_class_source_static_initializer_group as prove_static_initializer_group,
};
use crate::class_unit::channels::metadata_unit::{MemberDefault, resolve_default};
use crate::class_unit::channels::nested_family::{
    self, AccessBridgeUseScans, AnonymousOwnerCensusPath, ChildClassPreparationOptions,
    ClassUnitPreparationPort, FamilyRootScan, MemberFoldPlan, NestedAnnotationPreparation,
    NestedEnumPreparation, NestedFamilyQueryPort, PreparedChildClassUnit, RetainedMethodAst,
    StaticFamilyTargetInput, StaticMemberTarget, access_bridge_scan_stop,
    prove_static_family_target, scan_family_root,
};
use crate::class_unit::channels::record_unit::{
    RecordNesting, RecordProjectionDecision, prove_prepared_record,
};
use crate::class_unit::channels::sealed_unit::{is_non_sealed_candidate, parent_permits_child};
use crate::class_unit::channels::source_proof::{
    DependencyResult, PreparedEnumSwitchMap, ProvedEnumSwitchMap,
    integer_constant_source_candidate, unique_anonymous_allocation,
    unique_integer_constant_candidate_mask,
};
use crate::class_unit::channels::synthetic_hide::{
    BridgeEvaluationInput, CachedClosedJarReferences, ClosedJarPresentClasses,
    ClosedJarReferenceCheck, HelperDraftKind, HelperProjectionInput, HelperProjectionOutput,
    MemberUseClosure, SameClassMemberUses, collect_member_use_scans,
    evaluate_and_stage_class_source_bridges, stage_array_constructor_projections,
    stage_lambda_companion_projections,
};
use crate::class_unit::commit::{
    AssertStatementsCommit, EmbeddedProjectionTarget, FirstPassBoundary, FirstPassHelperDraft,
    FirstPassLedger, PlanCommitObserver, RootClassPlan, StaticInitializerCommit,
    bind_report_class_map, commit_anonymous_projection, commit_assert_statements,
    commit_embedded_insertion, commit_embedded_paired, commit_embedded_replacements,
    commit_enum_constants, commit_first_pass, commit_instance_array_initializer,
    commit_member_fold, commit_module_info, commit_package_info, commit_post,
    commit_sealed_declaration, commit_static_initializer, finish_class_source_report,
    member_slots_plan, method_bci_origin, method_signature_origin, projection_conflict_reason,
    record_post_commit_conflict, record_refused, record_regenerated_methods, record_source_stop,
};
use crate::class_unit::driver::method_recovery::{
    PreparedMemberCall, PreparedMemberOptions, PreparedMemberRecovery, note_recovery_dependency,
    recover_prepared_member,
};
use crate::class_unit::driver::projections::{
    DriverBridgeAdmissionEnv, EnumIntStaticFieldsTarget, RecordSourceProjection,
    RecordSourceProjectionInput, SameClassMemberUseQuery, SealedSource,
    census_enum_constant_body_uses, certify_enum_int_static_fields, closed_jar_reference_check,
    collect_same_class_member_uses, emit_folded_record_custom_constructor,
    project_class_source_assert_statements, project_class_source_integer_constant_names,
    project_declared_method_bodies, project_direct_override_annotations,
    project_generic_call_components, project_record_source, prove_direct_generic_superclass_parent,
    prove_enum_constant_child_body, prove_folded_enum_switch_helpers,
    prove_header_interface_definition, prove_sealed_base_and_children,
    rerun_pool_spelled_structural_reads, resolve_dependency_proof_read,
    resolve_dependency_read_raw, resolve_enum_constant_body_relations,
    selected_scope_is_closed_jar, stage_declared_class_types, stage_enum_switch_method_groups,
};
use crate::class_unit::model::{ClassSourceAssemblyContext, FoldedRecordUnit, WrittenRoot};
use crate::class_unit::plan::{
    CandidatePlan, ClassModificationPlan, CommittedCandidate, Conflict, Declaration, Edit,
    OriginSeed, Placement, ProjectionKind, RelatedUses, Slot, UseDisposition, UseScope, UseSite,
};
use crate::class_unit::source_model::{
    ClassAnnotationAttribute, ClassGenericSignatureInput, ClassHeaderParentPosition,
    ClassHeaderParentProof, ClassSignatureOwnerContext, ClassSourceAnonymousInterfaceProjection,
    ClassSourceBodySegment, ClassSourceDeclaration, ClassSourceEnumConstantProof, ClassSourceField,
    ClassSourceInitializerProof, ClassSourceMemberChild, ClassSourceMemberFamily,
    ClassSourceMemberProjection, ClassSourceMethod, ClassSourceNestedAnnotationFamily,
    ClassSourceNestedAnnotationProjection, ClassSourceNestedEnumFamily,
    ClassSourceNestedEnumProjection, ClassSourceOutcome, ClassSourceProjectedMemberEmission,
    ClassSourceProjectedMemberText, ClassSourceProjectionInputs, ClassSourceReport,
    ClassSourceRunFacts, ClassSourceTextContext, FieldSignatureClassContext,
    FieldSignatureSameClassContext, MemberAttributes, MemberFamilyDerivedKind,
    MemberFamilyPhysicalAnchor, MethodSignatureMemberInput, MethodSignatureProjectionContext,
    NarrowMemberSource, ProvedEnumConstantGroup, SameClassBinding, SameClassFieldUse,
    SameClassInvokeUse, SameClassMemberRef, SameClassUseFacts, SignatureProjection,
    declared_constant_value, declared_member_annotations, declared_member_attributes,
    declares_annotation_default, declares_constant_value, declares_exceptions,
    declares_member_annotations, declares_parameter_annotations, declares_signature,
    prepare_enum_constant_body_source_projection, project_field_signature,
    project_method_signature, prove_same_class_field_binding, prove_same_class_method_binding,
    proved_module_info_source, proved_package_info_source, read_class_source_assembly_context,
    same_class_field_use_note, source_text, spell_method, spellable_descriptor,
    typed_functional_signature_target, unproved_same_class_this_delegate_bci,
};
use crate::class_unit::{
    ClassGenericHeader, ClassRecoveryWorkspace, ClassSourceMap, EnumConstructorSignatures,
    EnumSwitchTableSite, GenericMethodBodyProofs, GenericReturnCandidates,
    GenericSignatureDisposition, GenericSignatureDispositions, IntegerConstantCandidate,
    PreparedBodyEnumGroup, PreparedNestedEnumGroup, PreparedOrdinaryEnumGroup, code_shell,
    definition_provenance, ends_the_request, merge_execution, stop_diagnostic, stop_execution,
};
use crate::declaration::{
    ClassDeclarationGenerics, SourceUnitTargetHeader, class_declaration_with_non_sealed,
    class_declaration_with_types, source_unit_target_refusal,
};
use crate::enumswitch::ClassSourceEnumSwitchCandidate;
use crate::evidence::RecoveryEvidenceRequest;
use crate::generic_source_proof::DirectSuperclassInitContext;
use crate::names::{SourceClassNames, is_java_identifier};
use crate::pass::SourceTarget;
use crate::port::{
    ClassScopeCensusPort, DependencyProofFailure, DependencyProofResult, OwnerCensusOutcome,
    RecoveryFactPort,
};
use crate::report::{
    ASSERT_SWITCH_FIELD_NAME, AnonymousAllocationScan, AnonymousSiteShape, ClassSourceCandidates,
    ClassSourceEnumSwitchFieldUse, ClassSourceMethodAst, GenericConstructorCandidate,
    GenericReturnCandidate, RecoveryContent, RecoveryReport, TypedFunctionalKind,
    class_source_anonymous_return_site,
};
use crate::source_map::{ClassSourceMapState, ClassSourceMetadataKind, ClassSourceMetadataOrigin};

const ACC_ANNOTATION: u16 = 0x2000;

/// Proof checkpoint stages observed by in-flight stop tests in the root adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClassProofStage {
    ReferenceOverloadPrebody,
    BodyRecovery,
    SnapshotPrebody,
    DoubleBracePostbody,
    DirectParentAccessorPrebody,
    DirectParentFieldsPrebody,
}

/// One anonymous return/local-decl site discovered during physical class preparation.
pub type AnonymousReturnSite = (
    PhysicalMethodId,
    u32,
    u32,
    JvmBytes,
    String,
    AnonymousSiteShape,
);

/// Configuration values for one class-source driver run, independent of root-crate request types.
#[derive(Clone, Debug)]
pub struct ClassSourceDriverConfig {
    pub source_target: SourceTarget,
    pub is_single_class_policy: bool,
    pub view: PhysicalView,
    pub stages: Vec<AnalysisStage>,
}

/// One bound physical class handed from root-crate class binding into the `jarde-java` driver.
pub struct BoundClassUnit<R> {
    pub read: R,
    pub declaration_item: ClassDeclarationItem,
    pub search_coverage: Option<Coverage>,
    pub declaration_published: bool,
}

/// Named preparation product returned by [`prepare_physical_class_source`] (replacing the
/// historical 8-tuple).
pub struct PreparedClassUnit {
    pub report: ClassSourceReport,
    pub family_scan: FamilyRootScan,
    pub method_asts: Vec<RetainedMethodAst>,
    pub anonymous_return_sites: Vec<AnonymousReturnSite>,
    pub nesting: ClassSourceAssemblyContext,
    pub static_target: Option<StaticMemberTarget>,
    pub class_plan: ClassModificationPlan,
    pub workspace: ClassRecoveryWorkspace,
}

/// Scoped header demand handle used by the Java 17+ `sealed` base/children proof so multiple
/// header lookups share one underlying `HeaderDemandScope`.
pub trait SealedHeaderScope {
    fn demand(&mut self, owner: &[u8], budget: &mut Budget) -> Result<HeaderDemandReport>;
}

/// Loader, optional enclosing method, and internal class name for one dependency binding demand.
#[derive(Clone, Copy)]
pub struct DependencyBindingQuery<'a> {
    pub loader: &'a LoaderId,
    pub enclosing: Option<&'a PhysicalMethodId>,
    pub owner: &'a [u8],
}

/// Minimal host/adapter port for method-level recovery presentation and pre-body proof collection.
///
/// The root crate implements this trait over `ArtifactSnapshot`, `HeaderDemandScope`,
/// `FactPortImpl`, `d0_counts`, and test-only hooks so `jarde-java` stays free of snapshot,
/// `jarde-query`, and global test state.
pub trait MethodRecoveryHostPort<'a> {
    type ClassRead;
    type FactPort<'p>: RecoveryFactPort<Error = DependencyProofFailure>
    where
        'a: 'p;

    fn environment(&self) -> &ResolutionEnvironment;

    fn snapshot_count(&self) -> usize;

    fn implementation_id(&self) -> &'static str;

    fn open_fact_port<'p>(
        &self,
        enclosing: Option<&'p PhysicalMethodId>,
        prepared: Option<(&'p PreparedClass<'p>, &'p PhysicalDefinitionId)>,
        driver: Option<(&'p MethodIr, Option<&'p PreparedClassRead>)>,
    ) -> Result<Self::FactPort<'p>>
    where
        'a: 'p;

    fn read_named_callees(
        &mut self,
        request: &MethodAnalysisRequest,
        candidates: &(PhysicalDefinitionId, Vec<CalleeCandidate>),
        budget: &mut Budget,
    ) -> Result<CalleeReadReport>;

    fn read_prepared_named_callees(
        &mut self,
        request: &MethodAnalysisRequest,
        candidates: &(PhysicalDefinitionId, Vec<CalleeCandidate>),
        prepared: &PreparedClass<'_>,
        analyzed: &MethodIr,
        budget: &mut Budget,
    ) -> Result<CalleeReadReport>;

    fn resolve_dependency_binding(
        &mut self,
        query: DependencyBindingQuery<'_>,
        execution: &mut ExecutionReport,
        stopped: Option<&mut Option<DependencyProofFailure>>,
        inputs: Option<&mut Vec<ArtifactDependency>>,
        budget: &mut Budget,
    ) -> Result<DependencyResult<(ResolvedMemberRef, Self::ClassRead)>>;

    fn read_bytes<'r>(&self, read: &'r Self::ClassRead) -> &'r [u8];

    fn read_facts<'r>(&self, read: &'r Self::ClassRead) -> &'r ClassMemberFacts;

    fn read_diagnostics<'r>(&self, read: &'r Self::ClassRead) -> &'r [Diagnostic];

    fn take_read_facts(&self, read: Self::ClassRead) -> ClassMemberFacts;

    fn analyze_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        stages: &[AnalysisStage],
        budget: &mut Budget,
    ) -> Result<MethodIrAnalysis>;

    fn analyze_prepared_method_ir(
        &mut self,
        prepared: &PreparedClass<'_>,
        request: &MethodAnalysisRequest,
        budget: &mut Budget,
    ) -> Result<MethodIrAnalysis>;

    fn prepare_class_read(
        &self,
        read: &Self::ClassRead,
        budget: &mut Budget,
    ) -> Result<PreparedClassRead>;

    fn on_class_prepared(&mut self) {}
    fn on_body_decoded(&mut self) {}
    fn on_recovery_presented_run(&mut self) {}
    fn on_owned_records(&mut self, _count: u64) {}
    fn on_read_detail_records(&mut self, _count: u64) {}

    fn on_proof_stage(
        &mut self,
        _stage: ClassProofStage,
        _method: &PhysicalMethodId,
        _budget: &mut Budget,
    ) {
    }
    fn on_proof_header_lookup(&mut self, _method: &PhysicalMethodId, _owner: &[u8], _hit: bool) {}
    fn on_proof_original_error(
        &mut self,
        _method: &PhysicalMethodId,
        _error: &Error,
        _budget: &Budget,
    ) {
    }
    fn on_proof_original_report(
        &mut self,
        _method: Option<&PhysicalMethodId>,
        _execution: &ExecutionReport,
        _diagnostics: &[Diagnostic],
        _budget: &Budget,
    ) {
    }
    fn on_interface_super_proof_start(
        &mut self,
        _request: &MethodAnalysisRequest,
        _budget: &mut Budget,
    ) {
    }
    fn on_interface_super_proof_local_depth_stop(&mut self, _error: &Error, _budget: &Budget) {}
    fn on_method_proof_stop(
        &mut self,
        _method: &PhysicalMethodId,
        _analysis_execution: &ExecutionReport,
        _budget: &Budget,
        _failure: &DependencyProofFailure,
    ) {
    }
    fn on_pending_recovery(&mut self, _method: &PhysicalMethodId, _recovery: &RecoveryReport) {}
    fn on_dependency_stop_consumed(&self, _budget: &Budget, _failure: &DependencyProofFailure) {}
    fn on_raw_stop_error(&self, _error: &Error) {}
}

/// Minimal host/adapter port for full class-source recovery.
pub trait ClassSourceHostPort<'a>: MethodRecoveryHostPort<'a> + PlanCommitObserver {
    type CensusPort: ClassScopeCensusPort;
    type SealedScope<'s>: SealedHeaderScope
    where
        'a: 's;

    fn open_census_port(&self) -> Self::CensusPort;

    fn open_sealed_header_scope<'s>(&self, loader: LoaderId) -> Option<Self::SealedScope<'s>>
    where
        'a: 's;

    fn read_declaration_item(&self, read: &Self::ClassRead) -> ClassDeclarationItem;

    fn bind_definition_class(
        &mut self,
        definition: &PhysicalDefinitionId,
        execution: &mut ExecutionReport,
        diagnostics: &mut Vec<Diagnostic>,
        budget: &mut Budget,
    ) -> Result<Option<BoundClassUnit<Self::ClassRead>>>;

    fn read_definition_bytes_and_facts(
        &mut self,
        target_definition: &PhysicalDefinitionId,
        budget: &mut Budget,
    ) -> Result<Option<(Vec<u8>, ClassMemberFacts)>>;

    fn resolve_symbol(
        &mut self,
        request: &ResolutionRequest,
        budget: &mut Budget,
    ) -> Result<ResolutionReport>;

    fn closed_jar_present_classes(
        &mut self,
        provenance: Option<Provenance>,
        budget: &mut Budget,
    ) -> ClosedJarPresentClasses;

    fn analyze_capture_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> DependencyProofResult<MethodIrAnalysis>;

    fn census_owner_references(
        &mut self,
        child: &PhysicalDefinitionId,
        child_name: &[u8],
        census_path: &mut AnonymousOwnerCensusPath,
        budget: &mut Budget,
    ) -> Result<OwnerCensusOutcome>;

    fn analyze_enum_switch_helper_initializer(
        &mut self,
        initializer: &PhysicalMethodId,
        budget: &mut Budget,
    ) -> DependencyProofResult<MethodIrAnalysis>;

    fn on_enter_class_source_scope(&mut self) {}
    fn on_exit_class_source_scope(&mut self) {}
    fn on_family_boundary(
        &mut self,
        _stage: &str,
        _report: &mut ClassSourceReport,
        _budget: &mut Budget,
    ) {
    }
    fn on_enum_body_relation_observation(
        &mut self,
        _definition: &PhysicalDefinitionId,
        _relations: Vec<PendingEnumConstantBodyRelation>,
        _proof: &ClassSourceEnumConstantProof,
        _constructor_signatures: &EnumConstructorSignatures,
    ) {
    }
    fn on_enum_switch_start(
        &mut self,
        _methods: &[ClassSourceMethod],
        _candidates: &[ClassSourceEnumSwitchCandidate],
        _uses: &mut Vec<ClassSourceEnumSwitchFieldUse>,
        _budget: &Budget,
    ) {
    }
    fn on_enum_switch_stop(&mut self, _failure: &DependencyProofFailure, _budget: &Budget) {}
    fn on_enum_switch_prepared(
        &mut self,
        _prepared: &mut [(usize, PreparedEnumSwitchMap)],
        _budget: &mut Budget,
    ) {
    }
    fn on_enum_switch_maps(
        &mut self,
        _results: &mut [std::result::Result<ProvedEnumSwitchMap, String>],
        _budget: &mut Budget,
    ) {
    }
    fn enum_switch_placement_declaration<'s>(
        &self,
        _method: &PhysicalMethodId,
        declaration: Option<&'s str>,
    ) -> Option<&'s str> {
        declaration
    }
    fn on_assert_boundary(&mut self, _methods: &[ClassSourceMethod], _budget: &mut Budget) {}
    fn next_generic_call_inventory_fault(
        &mut self,
        _owner: &[u8],
        _caller: &PhysicalMethodId,
    ) -> Option<GenericCallInventoryFaultAction> {
        None
    }
    fn on_capture_stop_prefix(
        &mut self,
        _stage: &str,
        _root: &ClassSourceReport,
        _target: Option<&JvmBytes>,
    ) {
    }
    fn on_owner_census_prefix(
        &mut self,
        _stage: &str,
        _root: &ClassSourceReport,
        _target: Option<&JvmBytes>,
    ) {
    }
    fn on_owner_census_accepted(&mut self, _child: &PhysicalDefinitionId) {}
    fn on_instance_capture_begin(
        &mut self,
        _definition: &PhysicalDefinitionId,
        _facts: &ClassMemberFacts,
        _root: &ClassSourceReport,
    ) {
    }
    fn on_instance_capture_point(&mut self, _stage: &str) {}
    fn on_anonymous_interface_start(&mut self, _root: &ClassSourceReport) {}
    fn override_anonymous_root_nesting(
        &mut self,
        _root_nesting: &ClassSourceAssemblyContext,
    ) -> Option<ClassSourceAssemblyContext> {
        None
    }
    fn override_anonymous_child_facts(&mut self, facts: ClassMemberFacts) -> ClassMemberFacts {
        facts
    }
    fn override_anonymous_child_nesting(
        &mut self,
        nesting: ClassSourceAssemblyContext,
    ) -> ClassSourceAssemblyContext {
        nesting
    }
    fn override_anonymous_prepared(
        &mut self,
        child: ClassSourceReport,
        child_asts: Vec<RetainedMethodAst>,
    ) -> (ClassSourceReport, Vec<RetainedMethodAst>) {
        (child, child_asts)
    }
    fn on_anonymous_interface_emit(&mut self, _budget: &mut Budget) {}
}

/// Thin query adapter allowing method-level recovery helpers (such as
/// `read_class_source_member_inner_targets` and `prove_static_family_target`) to run over any
/// [`MethodRecoveryHostPort`].
pub(crate) struct DriverMethodQueryPort<'h, 'a, H: MethodRecoveryHostPort<'a>> {
    pub(crate) host: &'h mut H,
    pub(crate) _marker: PhantomData<&'a ()>,
}

impl<'a, H: MethodRecoveryHostPort<'a>> NestedFamilyQueryPort for DriverMethodQueryPort<'_, 'a, H> {
    type ClassRead = H::ClassRead;
    type Failure = DependencyProofFailure;

    fn environment(&self) -> &ResolutionEnvironment {
        self.host.environment()
    }

    fn snapshot_count(&self) -> usize {
        self.host.snapshot_count()
    }

    fn resolve_dependency_read_raw(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Self::ClassRead)>> {
        resolve_dependency_read_raw(self.host, enclosing, owner, execution, budget)
    }

    fn resolve_dependency_proof_read(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> DependencyProofResult<Option<(PhysicalDefinitionId, Self::ClassRead)>> {
        resolve_dependency_proof_read(self.host, enclosing, owner, execution, budget)
    }

    fn resolve_dependency_binding(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        dependencies: &mut Vec<ArtifactDependency>,
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Self::ClassRead)>> {
        let loader = self.host.environment().runtime.load_domain.loader.clone();
        let selected = self.host.resolve_dependency_binding(
            DependencyBindingQuery {
                loader: &loader,
                enclosing,
                owner,
            },
            execution,
            None,
            Some(dependencies),
            budget,
        )?;
        match selected {
            DependencyResult::Found((binding, read)) => {
                note_recovery_dependency(
                    dependencies,
                    &binding.loader,
                    &binding.definition,
                    budget,
                )?;
                Ok(Some((binding.definition, read)))
            }
            _ => Ok(None),
        }
    }

    fn read_bytes<'r>(&self, read: &'r Self::ClassRead) -> &'r [u8] {
        self.host.read_bytes(read)
    }

    fn read_facts<'r>(&self, read: &'r Self::ClassRead) -> &'r ClassMemberFacts {
        self.host.read_facts(read)
    }

    fn read_diagnostics<'r>(&self, read: &'r Self::ClassRead) -> &'r [Diagnostic] {
        self.host.read_diagnostics(read)
    }

    fn take_read_facts(&self, read: Self::ClassRead) -> ClassMemberFacts {
        self.host.take_read_facts(read)
    }

    fn analyze_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        budget: &mut Budget,
    ) -> Result<MethodIrAnalysis> {
        self.host
            .analyze_method_ir(method, &AnalysisStage::ALL, budget)
    }

    fn analyze_capture_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> DependencyProofResult<MethodIrAnalysis> {
        let analyzed = self
            .host
            .analyze_method_ir(method, &AnalysisStage::ALL, budget)?;
        merge_execution(execution, analyzed.report().execution.clone());
        if ends_the_request(&analyzed.report().execution) {
            return Err(DependencyProofFailure::Report {
                execution: Box::new(analyzed.report().execution.clone()),
                diagnostics: analyzed.report().diagnostics.clone(),
            });
        }
        Ok(analyzed)
    }

    fn collect_access_bridge_use_scans(
        &mut self,
        _identities: &[PhysicalMethodId],
        _budget: &mut Budget,
    ) -> Result<AccessBridgeUseScans> {
        Ok(AccessBridgeUseScans::Incomplete)
    }

    fn census_owner_references(
        &mut self,
        _child: &PhysicalDefinitionId,
        _child_name: &[u8],
        _census_path: &mut AnonymousOwnerCensusPath,
        _budget: &mut Budget,
    ) -> Result<OwnerCensusOutcome> {
        Ok(OwnerCensusOutcome::ScopeUnscannable)
    }

    fn failure_from_report(
        &self,
        execution: ExecutionReport,
        diagnostics: Vec<Diagnostic>,
    ) -> Self::Failure {
        DependencyProofFailure::Report {
            execution: Box::new(execution),
            diagnostics,
        }
    }

    fn failure_ends_request(&self, failure: &Self::Failure, budget: &Budget) -> bool {
        if let DependencyProofFailure::Error(error) = failure {
            self.host.on_raw_stop_error(error);
        }
        failure.ends_request(budget)
    }

    fn failure_into_execution(
        &self,
        failure: Self::Failure,
        budget: &Budget,
        provenance: Option<Provenance>,
    ) -> (ExecutionReport, Vec<Diagnostic>) {
        self.host.on_dependency_stop_consumed(budget, &failure);
        if let DependencyProofFailure::Error(error) = &failure {
            self.host.on_raw_stop_error(error);
        }
        failure.into_execution(budget, provenance)
    }
}

/// Internal driver adapter collapsing [`ClassUnitPreparationPort`] inside `jarde-java` so
/// nested/anonymous/member folding calls [`prepare_physical_class_source`] and `commit_*`
/// directly without crossing back to `src/facade.rs`.
struct DriverNestedPort<'d, 'a, H: ClassSourceHostPort<'a>> {
    host: &'d mut H,
    config: &'d ClassSourceDriverConfig,
    evidence: &'d RecoveryEvidenceRequest,
    _marker: PhantomData<&'a ()>,
}

impl<'a, H: ClassSourceHostPort<'a>> NestedFamilyQueryPort for DriverNestedPort<'_, 'a, H> {
    type ClassRead = H::ClassRead;
    type Failure = DependencyProofFailure;

    fn environment(&self) -> &ResolutionEnvironment {
        self.host.environment()
    }

    fn snapshot_count(&self) -> usize {
        self.host.snapshot_count()
    }

    fn resolve_dependency_read_raw(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Self::ClassRead)>> {
        resolve_dependency_read_raw(self.host, enclosing, owner, execution, budget)
    }

    fn resolve_dependency_proof_read(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> DependencyProofResult<Option<(PhysicalDefinitionId, Self::ClassRead)>> {
        resolve_dependency_proof_read(self.host, enclosing, owner, execution, budget)
    }

    fn resolve_dependency_binding(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        dependencies: &mut Vec<ArtifactDependency>,
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Self::ClassRead)>> {
        let loader = self.host.environment().runtime.load_domain.loader.clone();
        let selected = self.host.resolve_dependency_binding(
            DependencyBindingQuery {
                loader: &loader,
                enclosing,
                owner,
            },
            execution,
            None,
            Some(dependencies),
            budget,
        )?;
        match selected {
            DependencyResult::Found((binding, read)) => {
                note_recovery_dependency(
                    dependencies,
                    &binding.loader,
                    &binding.definition,
                    budget,
                )?;
                Ok(Some((binding.definition, read)))
            }
            _ => Ok(None),
        }
    }

    fn read_bytes<'r>(&self, read: &'r Self::ClassRead) -> &'r [u8] {
        self.host.read_bytes(read)
    }

    fn read_facts<'r>(&self, read: &'r Self::ClassRead) -> &'r ClassMemberFacts {
        self.host.read_facts(read)
    }

    fn read_diagnostics<'r>(&self, read: &'r Self::ClassRead) -> &'r [Diagnostic] {
        self.host.read_diagnostics(read)
    }

    fn take_read_facts(&self, read: Self::ClassRead) -> ClassMemberFacts {
        self.host.take_read_facts(read)
    }

    fn analyze_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        budget: &mut Budget,
    ) -> Result<MethodIrAnalysis> {
        self.host
            .analyze_method_ir(method, &AnalysisStage::ALL, budget)
    }

    fn analyze_capture_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> DependencyProofResult<MethodIrAnalysis> {
        self.host
            .analyze_capture_method_ir(method, execution, budget)
    }

    fn collect_access_bridge_use_scans(
        &mut self,
        identities: &[PhysicalMethodId],
        budget: &mut Budget,
    ) -> Result<AccessBridgeUseScans> {
        let mut port = match self.host.open_fact_port(None, None, None) {
            Ok(port) => port,
            Err(error) if ends_the_request(&stop_execution(&error, budget)) => {
                self.host.on_raw_stop_error(&error);
                return Err(error);
            }
            Err(_) => return Ok(AccessBridgeUseScans::Incomplete),
        };
        let loader = self.host.environment().runtime.load_domain.loader.clone();
        let result = match collect_member_use_scans(
            &mut port,
            &loader,
            &AnalysisStage::ALL,
            identities,
            &[],
            true,
            budget,
        ) {
            Ok(MemberUseClosure::Ready(scans)) => Ok(AccessBridgeUseScans::Ready(scans)),
            Ok(MemberUseClosure::Incomplete) => Ok(AccessBridgeUseScans::Incomplete),
            Err(DependencyProofFailure::Error(error))
                if ends_the_request(&stop_execution(&error, budget)) =>
            {
                self.host.on_raw_stop_error(&error);
                Err(error)
            }
            Err(DependencyProofFailure::Error(_)) => Ok(AccessBridgeUseScans::Incomplete),
            Err(DependencyProofFailure::Report { execution, .. }) => {
                Err(access_bridge_scan_stop(&execution, budget))
            }
        };
        let _effects = port.take_effects();
        result
    }

    fn census_owner_references(
        &mut self,
        child: &PhysicalDefinitionId,
        child_name: &[u8],
        census_path: &mut AnonymousOwnerCensusPath,
        budget: &mut Budget,
    ) -> Result<OwnerCensusOutcome> {
        self.host
            .census_owner_references(child, child_name, census_path, budget)
    }

    fn failure_from_report(
        &self,
        execution: ExecutionReport,
        diagnostics: Vec<Diagnostic>,
    ) -> Self::Failure {
        DependencyProofFailure::Report {
            execution: Box::new(execution),
            diagnostics,
        }
    }

    fn failure_ends_request(&self, failure: &Self::Failure, budget: &Budget) -> bool {
        if let DependencyProofFailure::Error(error) = failure {
            self.host.on_raw_stop_error(error);
        }
        failure.ends_request(budget)
    }

    fn failure_into_execution(
        &self,
        failure: Self::Failure,
        budget: &Budget,
        provenance: Option<Provenance>,
    ) -> (ExecutionReport, Vec<Diagnostic>) {
        self.host.on_dependency_stop_consumed(budget, &failure);
        if let DependencyProofFailure::Error(error) = &failure {
            self.host.on_raw_stop_error(error);
        }
        failure.into_execution(budget, provenance)
    }

    fn on_capture_stop_prefix(
        &mut self,
        stage: &str,
        root: &ClassSourceReport,
        target: Option<&JvmBytes>,
    ) {
        self.host.on_capture_stop_prefix(stage, root, target);
    }

    fn on_owner_census_prefix(
        &mut self,
        stage: &str,
        root: &ClassSourceReport,
        target: Option<&JvmBytes>,
    ) {
        self.host.on_owner_census_prefix(stage, root, target);
    }

    fn on_owner_census_accepted(&mut self, child: &PhysicalDefinitionId) {
        self.host.on_owner_census_accepted(child);
    }

    fn on_instance_capture_begin(
        &mut self,
        definition: &PhysicalDefinitionId,
        facts: &ClassMemberFacts,
        root: &ClassSourceReport,
    ) {
        self.host.on_instance_capture_begin(definition, facts, root);
    }

    fn on_instance_capture_point(&mut self, stage: &str) {
        self.host.on_instance_capture_point(stage);
    }
}

impl<'a, H: ClassSourceHostPort<'a>> ClassUnitPreparationPort for DriverNestedPort<'_, 'a, H> {
    fn prepare_child_class(
        &mut self,
        _definition: &PhysicalDefinitionId,
        read: Self::ClassRead,
        options: ChildClassPreparationOptions,
        budget: &mut Budget,
    ) -> Result<PreparedChildClassUnit> {
        let ChildClassPreparationOptions {
            include_class_item,
            execution,
            diagnostics,
            retain_asts,
        } = options;
        let declaration_item = self.host.read_declaration_item(&read);
        let prepared = prepare_physical_class_source(
            self.host,
            self.config,
            self.evidence,
            BoundClassUnit {
                read,
                declaration_item,
                search_coverage: None,
                declaration_published: include_class_item,
            },
            execution,
            diagnostics,
            retain_asts,
            false,
            budget,
        )?;
        Ok(PreparedChildClassUnit {
            report: prepared.report,
            method_asts: prepared.method_asts,
            nesting: prepared.nesting,
            workspace: prepared.workspace,
        })
    }

    fn commit_post(
        &mut self,
        plan: &mut ClassModificationPlan,
        candidate: CandidatePlan<()>,
    ) -> std::result::Result<CommittedCandidate<()>, Conflict> {
        commit_post(plan, candidate, self.host)
    }

    fn commit_anonymous_projection(
        &mut self,
        plan: &mut ClassModificationPlan,
        channel: ProjectionKind,
        root: &mut ClassSourceReport,
        method_index: usize,
        root_method: &PhysicalMethodId,
        allocation_bci: u32,
        constructor_bci: u32,
        children: &[PhysicalDefinitionId],
        projected_method_text: String,
        placement: Placement,
        origins: Vec<OriginSeed>,
        publish_derived: bool,
    ) -> std::result::Result<(), Conflict> {
        commit_anonymous_projection(
            plan,
            channel,
            root,
            method_index,
            root_method,
            allocation_bci,
            constructor_bci,
            children,
            projected_method_text,
            placement,
            origins,
            publish_derived,
            self.host,
        )
    }

    fn on_anonymous_interface_start(&mut self, root: &ClassSourceReport) {
        self.host.on_anonymous_interface_start(root);
    }

    fn override_anonymous_root_nesting(
        &mut self,
        root_nesting: &ClassSourceAssemblyContext,
    ) -> Option<ClassSourceAssemblyContext> {
        self.host.override_anonymous_root_nesting(root_nesting)
    }

    fn override_anonymous_child_facts(&mut self, facts: ClassMemberFacts) -> ClassMemberFacts {
        self.host.override_anonymous_child_facts(facts)
    }

    fn override_anonymous_child_nesting(
        &mut self,
        nesting: ClassSourceAssemblyContext,
    ) -> ClassSourceAssemblyContext {
        self.host.override_anonymous_child_nesting(nesting)
    }

    fn override_anonymous_prepared(
        &mut self,
        child: ClassSourceReport,
        child_asts: Vec<RetainedMethodAst>,
    ) -> (ClassSourceReport, Vec<RetainedMethodAst>) {
        self.host.override_anonymous_prepared(child, child_asts)
    }

    fn on_anonymous_interface_emit(&mut self, budget: &mut Budget) {
        self.host.on_anonymous_interface_emit(budget);
    }

    fn on_double_brace_postbody(&mut self, root_method: &PhysicalMethodId, budget: &mut Budget) {
        self.host
            .on_proof_stage(ClassProofStage::DoubleBracePostbody, root_method, budget);
    }
}

/// Expose member-inner target resolution for root-crate tests without exposing
/// `NestedFamilyQueryPort`.
pub fn read_member_inner_targets<'a, H: MethodRecoveryHostPort<'a>>(
    host: &mut H,
    method: &PhysicalMethodId,
    ir: &MethodIr,
    caller: &ClassSourceAssemblyContext,
    dependencies: &mut Vec<ArtifactDependency>,
    budget: &mut Budget,
) -> Result<Vec<crate::report::MemberInnerTargetInput>> {
    let mut port = DriverMethodQueryPort {
        host,
        _marker: PhantomData,
    };
    nested_family::read_class_source_member_inner_targets(
        &mut port,
        method,
        ir,
        caller,
        dependencies,
        budget,
    )
}

pub(crate) fn to_u64(value: usize) -> Result<u64> {
    u64::try_from(value).map_err(|_| {
        Error::invalid_input("navigation_size_overflow", "an item count does not fit u64")
    })
}

fn charge_item(budget: &mut Budget) -> Result<()> {
    budget.charge(CountedBudgetDimension::ResultItems, 1)
}

fn class_source_runs_body(member: &MemberHeader) -> bool {
    code_shell(member).is_some() && spellable_descriptor(&member.descriptor.raw().0)
}

fn no_body_kind(access_flags: u16) -> Option<NoBodyKind> {
    const ACC_ABSTRACT: u16 = 0x0400;
    const ACC_NATIVE: u16 = 0x0100;
    if access_flags & ACC_ABSTRACT != 0 {
        Some(NoBodyKind::Abstract)
    } else if access_flags & ACC_NATIVE != 0 {
        Some(NoBodyKind::Native)
    } else {
        None
    }
}

fn field_item(
    definition: &PhysicalDefinitionId,
    index: usize,
    field: &MemberHeader,
) -> Result<FieldItem> {
    Ok(FieldItem {
        index: to_u64(index)?,
        identity: PhysicalMemberId {
            owner: definition.clone(),
            member: MemberKey::Field {
                name: JvmBytes(field.name.raw().0.clone()),
                descriptor: JvmBytes(field.descriptor.raw().0.clone()),
            },
        },
        name: field.name.clone(),
        descriptor: field.descriptor.clone(),
        access_flags: field.access_flags,
    })
}

fn method_item(
    definition: &PhysicalDefinitionId,
    index: usize,
    method: &MemberHeader,
) -> Result<MethodItem> {
    let body = match method
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0 == b"Code")
    {
        Some(shell) => MemberBodyEvidence::CodeAttribute {
            content_span: shell.content_span.clone(),
        },
        None => MemberBodyEvidence::NoCodeAttribute,
    };
    Ok(MethodItem {
        index: to_u64(index)?,
        identity: PhysicalMethodId {
            owner: definition.clone(),
            name: JvmBytes(method.name.raw().0.clone()),
            descriptor: JvmBytes(method.descriptor.raw().0.clone()),
        },
        name: method.name.clone(),
        descriptor: method.descriptor.clone(),
        access_flags: method.access_flags,
        body,
    })
}

fn push_table_ranges(
    label: &str,
    read: u64,
    declared: u64,
    scanned: &mut Vec<CoverageRange>,
    skipped: &mut Vec<CoverageRange>,
) {
    if read > 0 {
        scanned.push(CoverageRange {
            label: label.to_owned(),
            start: 0,
            end: read,
        });
    }
    if read < declared {
        skipped.push(CoverageRange {
            label: label.to_owned(),
            start: read,
            end: declared,
        });
    }
}

fn member_coverage(facts: &ClassMemberFacts, complete: bool) -> Coverage {
    let stopped_in_fields = facts
        .stopped_at
        .as_ref()
        .is_some_and(|stop| stop.phase == MemberTablePhase::Fields);
    let fields_read = to_u64(facts.fields.len()).unwrap_or(u64::MAX);
    let methods_read = if stopped_in_fields {
        0
    } else {
        to_u64(facts.methods.len()).unwrap_or(u64::MAX)
    };
    let mut scanned = Vec::new();
    let mut skipped = Vec::new();
    push_table_ranges(
        "class_fields",
        fields_read,
        facts.field_count,
        &mut scanned,
        &mut skipped,
    );
    push_table_ranges(
        "class_methods",
        methods_read,
        facts.method_count,
        &mut scanned,
        &mut skipped,
    );
    Coverage {
        artifact_structural: CoverageDimension {
            state: if complete {
                CoverageState::CompleteWithinSchema
            } else {
                CoverageState::Partial
            },
            scanned,
            skipped,
            uninterpreted_extensions: Vec::new(),
        },
        runtime_resolution: CoverageDimension::not_requested(),
        dynamic_analysis: CoverageDimension::not_requested(),
    }
}

fn class_view_coverage(
    search: Option<&Coverage>,
    facts: &ClassMemberFacts,
    complete: bool,
) -> Coverage {
    let mut coverage = member_coverage(facts, complete);
    if let Some(search) = search {
        let mut scanned = search.artifact_structural.scanned.clone();
        scanned.append(&mut coverage.artifact_structural.scanned);
        coverage.artifact_structural.scanned = scanned;
        let mut skipped = search.artifact_structural.skipped.clone();
        skipped.append(&mut coverage.artifact_structural.skipped);
        coverage.artifact_structural.skipped = skipped;
        coverage.artifact_structural.uninterpreted_extensions =
            search.artifact_structural.uninterpreted_extensions.clone();
        if search.artifact_structural.state != CoverageState::CompleteWithinSchema {
            coverage.artifact_structural.state = CoverageState::Partial;
        }
    }
    coverage
}

fn class_source_coverage(
    base: Coverage,
    attempted: u64,
    declared: u64,
    complete: bool,
) -> Coverage {
    let mut coverage = base;
    if attempted > 0 {
        coverage.artifact_structural.scanned.push(CoverageRange {
            label: "class_source_bodies".to_owned(),
            start: 0,
            end: attempted,
        });
    }
    if attempted < declared {
        coverage.artifact_structural.skipped.push(CoverageRange {
            label: "class_source_bodies".to_owned(),
            start: attempted,
            end: declared,
        });
    }
    if !complete || coverage.artifact_structural.state != CoverageState::CompleteWithinSchema {
        coverage.artifact_structural.state = CoverageState::Partial;
    }
    coverage
}

fn member_stop_execution(stop: &MemberTableStop, budget: &Budget) -> ExecutionReport {
    ExecutionReport::Partial {
        reason: TerminationReason::Error {
            code: stop.code.clone(),
        },
        usage: budget.usage(),
    }
}

fn extend_request_ending_member_diagnostics(
    outcome: ClassSourceOutcome,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match outcome {
        ClassSourceOutcome::Recovered { report, .. } if ends_the_request(&report.execution) => {
            diagnostics.extend(report.diagnostics);
        }
        ClassSourceOutcome::Refused {
            execution,
            diagnostics: own,
        } if ends_the_request(&execution) => diagnostics.extend(own),
        _ => {}
    }
}

fn nested_enum_refusal_diagnostic(reason: &str, provenance: Provenance) -> Diagnostic {
    Diagnostic {
        code: "nested_enum_source_refused".to_owned(),
        severity: DiagnosticSeverity::Warning,
        message: reason.to_owned(),
        provenance: Some(provenance),
    }
}

fn nested_annotation_refusal_diagnostic(reason: &str, provenance: Provenance) -> Diagnostic {
    Diagnostic {
        code: "nested_annotation_source_refused".to_owned(),
        severity: DiagnosticSeverity::Warning,
        message: reason.to_owned(),
        provenance: Some(provenance),
    }
}

enum ClassBodies<'a> {
    Prepared(&'a PreparedClass<'a>),
    Refused(Box<ClassBodyRefusal>),
    NotNeeded,
}

struct ClassBodyRefusal {
    stop: ExecutionReport,
    diagnostic: Diagnostic,
    ends: bool,
}

/// Execute full class-source recovery for one bound root class, driving physical preparation,
/// nested/member/anonymous/double-brace folding, pool-spelled reruns, direct `@Override`,
/// integer-constant naming, root-plan recording, and report finalization.
pub fn run_class_source<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    config: &ClassSourceDriverConfig,
    evidence: &RecoveryEvidenceRequest,
    bound: BoundClassUnit<H::ClassRead>,
    execution: ExecutionReport,
    diagnostics: Vec<Diagnostic>,
    budget: &mut Budget,
) -> Result<ClassSourceReport> {
    host.on_enter_class_source_scope();
    let result = run_class_source_scoped(
        host,
        config,
        evidence,
        bound,
        execution,
        diagnostics,
        budget,
    );
    host.on_exit_class_source_scope();
    result
}

fn run_class_source_scoped<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    config: &ClassSourceDriverConfig,
    evidence: &RecoveryEvidenceRequest,
    bound: BoundClassUnit<H::ClassRead>,
    execution: ExecutionReport,
    diagnostics: Vec<Diagnostic>,
    budget: &mut Budget,
) -> Result<ClassSourceReport> {
    let root_class_bytes = host.read_bytes(&bound.read).to_vec();
    let PreparedClassUnit {
        report,
        family_scan,
        method_asts: root_method_asts,
        anonymous_return_sites,
        nesting: root_nesting,
        static_target,
        class_plan,
        mut workspace,
    } = prepare_physical_class_source(
        host,
        config,
        evidence,
        bound,
        execution,
        diagnostics,
        false,
        true,
        budget,
    )?;
    workspace.nested_enum_group = None;
    let mut class_plan = RootClassPlan::new(class_plan);
    let result = run_class_source_post_prepare(
        host,
        config,
        evidence,
        PostPrepareUnit {
            root_class_bytes,
            report,
            family_scan,
            root_method_asts,
            anonymous_return_sites,
            root_nesting,
            static_target,
            workspace,
        },
        &mut class_plan,
        budget,
    );
    host.on_record_root_plan(class_plan.into_plan());
    result
}

struct PostPrepareUnit {
    root_class_bytes: Vec<u8>,
    report: ClassSourceReport,
    family_scan: FamilyRootScan,
    root_method_asts: Vec<RetainedMethodAst>,
    anonymous_return_sites: Vec<AnonymousReturnSite>,
    root_nesting: ClassSourceAssemblyContext,
    static_target: Option<StaticMemberTarget>,
    workspace: ClassRecoveryWorkspace,
}

fn run_class_source_post_prepare<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    config: &ClassSourceDriverConfig,
    evidence: &RecoveryEvidenceRequest,
    unit: PostPrepareUnit,
    class_plan: &mut RootClassPlan,
    budget: &mut Budget,
) -> Result<ClassSourceReport> {
    let PostPrepareUnit {
        root_class_bytes,
        mut report,
        family_scan,
        root_method_asts,
        anonymous_return_sites,
        root_nesting,
        static_target,
        mut workspace,
    } = unit;
    let mut child_type_parameters: Vec<(PhysicalDefinitionId, String)> = Vec::new();
    let mut child_non_sealed: Vec<PhysicalDefinitionId> = Vec::new();
    let mut child_folded_records: Vec<(PhysicalDefinitionId, FoldedRecordUnit)> = Vec::new();
    let mut child_generic_returns = GenericReturnCandidates::default();
    let mut child_body_proofs = GenericMethodBodyProofs::default();
    let mut child_signature_dispositions = GenericSignatureDispositions::default();

    let record_regenerated = record_regenerated_methods(class_plan);
    if !report.text.is_empty() {
        class_plan.bind_text(&report.text);
        class_plan.append_bound_derived(report.class_map.records().iter().cloned());
        class_plan.seed_bound_metadata(report.class_map.metadata().iter().cloned());
    }
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }

    let mixed_static_fold = matches!(
        family_scan,
        FamilyRootScan::StaticMembersWithInstance { .. }
    );
    let mut static_fold_rows = None;
    if let FamilyRootScan::StaticMembersWithInstance { statics, .. } = &family_scan {
        static_fold_rows = Some(statics.clone());
    }

    report.member_family = match family_scan {
        FamilyRootScan::Absent => ClassSourceMemberFamily::Absent,
        FamilyRootScan::StaticMembers(rows) => {
            static_fold_rows = Some(rows);
            ClassSourceMemberFamily::Absent
        }
        FamilyRootScan::Refused(reason) => ClassSourceMemberFamily::Refused {
            reason,
            child: None,
        },
        FamilyRootScan::DeclarationPair(candidates) => {
            let root_name = report
                .declaration
                .as_ref()
                .expect("pair requires a published root declaration")
                .item
                .declaration
                .this_class
                .raw()
                .0
                .clone();
            let mut nested_port = DriverNestedPort {
                host,
                config,
                evidence,
                _marker: PhantomData,
            };
            match nested_family::prepare_class_source_declaration_pair(
                &mut nested_port,
                &report,
                &root_name,
                &candidates,
                budget,
            ) {
                Ok((family, family_execution)) => {
                    merge_execution(&mut report.execution, family_execution);
                    family
                }
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut report.execution, stop_execution(&error, budget));
                    report.diagnostics.push(stop_diagnostic(
                        &error,
                        Some(definition_provenance(&report.class)),
                    ));
                    ClassSourceMemberFamily::Refused {
                        reason: "declaration-pair preparation stopped".to_owned(),
                        child: None,
                    }
                }
            }
        }
        FamilyRootScan::Candidate(candidate)
        | FamilyRootScan::StaticMembersWithInstance { candidate, .. } => {
            let root_name = report
                .declaration
                .as_ref()
                .expect("candidate requires a published root declaration")
                .item
                .declaration
                .this_class
                .raw()
                .0
                .clone();
            let mut nested_port = DriverNestedPort {
                host,
                config,
                evidence,
                _marker: PhantomData,
            };
            match nested_family::prepare_class_source_member_family(
                &mut nested_port,
                &mut report,
                &root_name,
                &root_nesting,
                &candidate,
                static_target.as_ref(),
                workspace.generic_header.as_ref(),
                &workspace.generic_return_candidates,
                &mut child_type_parameters,
                &mut child_non_sealed,
                &mut child_folded_records,
                &mut child_generic_returns,
                &mut child_body_proofs,
                &mut child_signature_dispositions,
                budget,
            ) {
                Ok((family, family_execution)) => {
                    merge_execution(&mut report.execution, family_execution);
                    family
                }
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut report.execution, stop_execution(&error, budget));
                    report.diagnostics.push(stop_diagnostic(
                        &error,
                        Some(definition_provenance(&report.class)),
                    ));
                    ClassSourceMemberFamily::Refused {
                        reason: "member family preparation stopped".to_owned(),
                        child: None,
                    }
                }
            }
        }
    };
    host.on_family_boundary("member-prepared", &mut report, budget);
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }
    if matches!(
        report.member_family,
        ClassSourceMemberFamily::Prepared { .. } | ClassSourceMemberFamily::PreparedPair { .. }
    ) {
        let mut projection_execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };
        #[allow(clippy::result_large_err)]
        let committed = if let ClassSourceMemberFamily::PreparedPair { members, .. } =
            &report.member_family
        {
            let children = members
                .iter()
                .map(|member| member.relation.child.clone())
                .collect::<Vec<_>>();
            let projected = nested_family::project_class_source_declaration_pair(&report, budget);
            merge_execution(&mut report.execution, projection_execution);
            projected.map(|result| {
                result.map(|(text, derived, at)| {
                    commit_embedded_insertion(
                        class_plan,
                        EmbeddedProjectionTarget {
                            channel: ProjectionKind::DeclarationPair,
                            report: &report,
                            children: &children,
                        },
                        text,
                        derived,
                        at,
                        host,
                    )
                })
            })
        } else {
            let mut census_port = host.open_census_port();
            let projected = {
                let mut nested_port = DriverNestedPort {
                    host,
                    config,
                    evidence,
                    _marker: PhantomData,
                };
                nested_family::project_class_source_member_family(
                    &mut nested_port,
                    &mut census_port,
                    &report,
                    static_target.as_ref(),
                    workspace.generic_header.as_ref(),
                    &workspace.generic_return_candidates,
                    &workspace.generic_method_body_proofs,
                    &workspace.generic_signature_dispositions,
                    &child_generic_returns,
                    &child_body_proofs,
                    &child_signature_dispositions,
                    &mut projection_execution,
                    budget,
                )
            };
            merge_execution(&mut report.execution, projection_execution);
            let children = match &report.member_family {
                ClassSourceMemberFamily::Prepared { relation, .. } => {
                    vec![relation.child.clone()]
                }
                _ => Vec::new(),
            };
            projected.map(|result| {
                result.map(|source| match source {
                    NarrowMemberSource::Local { edits } => commit_embedded_replacements(
                        class_plan,
                        ProjectionKind::MemberFamily,
                        &report,
                        &children,
                        edits,
                        Vec::new(),
                        host,
                    ),
                    NarrowMemberSource::Paired {
                        text,
                        derived,
                        paired_spans,
                    } => commit_embedded_paired(
                        class_plan,
                        EmbeddedProjectionTarget {
                            channel: ProjectionKind::MemberFamily,
                            report: &report,
                            children: &children,
                        },
                        text,
                        derived,
                        paired_spans,
                        host,
                    ),
                })
            })
        };
        match committed {
            Ok(Ok(Ok((text, derived)))) => {
                report.text = text;
                bind_report_class_map(&mut report, class_plan);
                let derived = derived
                    .into_iter()
                    .filter(|entry| entry.kind != MemberFamilyDerivedKind::MethodBodyOrigin)
                    .collect();
                match &mut report.member_family {
                    ClassSourceMemberFamily::Prepared { projection, .. }
                    | ClassSourceMemberFamily::PreparedPair { projection, .. } => {
                        *projection = ClassSourceMemberProjection::Projected { derived };
                    }
                    _ => {}
                }
            }
            Ok(Ok(Err(conflict))) => {
                let reason = projection_conflict_reason(&conflict);
                record_post_commit_conflict(class_plan, &mut report, &conflict, budget);
                match &mut report.member_family {
                    ClassSourceMemberFamily::Prepared { projection, .. }
                    | ClassSourceMemberFamily::PreparedPair { projection, .. } => {
                        *projection = ClassSourceMemberProjection::Refused { reason };
                    }
                    _ => {}
                }
            }
            Ok(Err(reason)) => match &mut report.member_family {
                ClassSourceMemberFamily::Prepared { projection, .. }
                | ClassSourceMemberFamily::PreparedPair { projection, .. } => {
                    *projection = ClassSourceMemberProjection::Refused { reason };
                }
                _ => {}
            },
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut report.execution, stop_execution(&error, budget));
                report.diagnostics.push(stop_diagnostic(
                    &error,
                    Some(definition_provenance(&report.class)),
                ));
                match &mut report.member_family {
                    ClassSourceMemberFamily::Prepared { projection, .. }
                    | ClassSourceMemberFamily::PreparedPair { projection, .. } => {
                        *projection = ClassSourceMemberProjection::Refused {
                            reason: format!("family source projection stopped: {error}"),
                        };
                    }
                    _ => {}
                }
            }
        }
    }
    workspace.generic_return_candidates = Default::default();
    workspace.generic_method_body_proofs = Default::default();
    workspace.generic_signature_dispositions = Default::default();
    drop((
        child_generic_returns,
        child_body_proofs,
        child_signature_dispositions,
    ));
    host.on_family_boundary("member-projected", &mut report, budget);
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }

    use ClassSourceNestedEnumProjection as EnumProjection;
    let preparation = {
        let mut nested_port = DriverNestedPort {
            host,
            config,
            evidence,
            _marker: PhantomData,
        };
        nested_family::prepare_nested_enum_family(
            &mut nested_port,
            &report,
            &root_nesting,
            2,
            budget,
        )
    };
    let preparation = match preparation {
        Ok((preparation, nested_execution)) => {
            merge_execution(&mut report.execution, nested_execution);
            preparation
        }
        Err(error) => {
            host.on_raw_stop_error(&error);
            merge_execution(&mut report.execution, stop_execution(&error, budget));
            report.diagnostics.push(stop_diagnostic(
                &error,
                Some(definition_provenance(&report.class)),
            ));
            NestedEnumPreparation::Refused {
                reason: "nested enum proof stopped".to_owned(),
                child: None,
            }
        }
    };
    let admitted = match preparation {
        NestedEnumPreparation::Absent => None,
        NestedEnumPreparation::Refused { reason, child } => {
            report.diagnostics.push(nested_enum_refusal_diagnostic(
                &reason,
                definition_provenance(&report.class),
            ));
            report.nested_enum_family = ClassSourceNestedEnumFamily::Refused { reason, child };
            None
        }
        NestedEnumPreparation::Prepared(prepared) => Some(prepared),
    };
    host.on_family_boundary("enum-prepared", &mut report, budget);
    let stopped_before_projection = ends_the_request(&report.execution);
    if let Some(prepared) = admitted {
        let projection = if stopped_before_projection {
            EnumProjection::Refused {
                reason: "nested enum projection has not completed".to_owned(),
            }
        } else {
            let mut projection_execution = ExecutionReport::Complete {
                usage: budget.usage(),
            };
            let projected = {
                let mut nested_port = DriverNestedPort {
                    host,
                    config,
                    evidence,
                    _marker: PhantomData,
                };
                nested_family::project_class_source_nested_enum(
                    &mut nested_port,
                    &report,
                    &prepared,
                    &mut projection_execution,
                    budget,
                )
            };
            merge_execution(&mut report.execution, projection_execution);
            match projected {
                Ok(Ok(edits)) => {
                    let children = vec![prepared.relation.child.clone()];
                    match commit_embedded_replacements(
                        class_plan,
                        ProjectionKind::NestedEnum,
                        &report,
                        &children,
                        edits,
                        Vec::new(),
                        host,
                    ) {
                        Ok((text, derived)) => {
                            report.text = text;
                            bind_report_class_map(&mut report, class_plan);
                            EnumProjection::Projected { derived }
                        }
                        Err(conflict) => {
                            let reason = projection_conflict_reason(&conflict);
                            record_post_commit_conflict(class_plan, &mut report, &conflict, budget);
                            report.diagnostics.push(nested_enum_refusal_diagnostic(
                                &reason,
                                definition_provenance(&report.class),
                            ));
                            EnumProjection::Refused { reason }
                        }
                    }
                }
                Ok(Err(reason)) => {
                    report.diagnostics.push(nested_enum_refusal_diagnostic(
                        &reason,
                        definition_provenance(&report.class),
                    ));
                    EnumProjection::Refused { reason }
                }
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut report.execution, stop_execution(&error, budget));
                    report.diagnostics.push(stop_diagnostic(
                        &error,
                        Some(definition_provenance(&report.class)),
                    ));
                    EnumProjection::Refused {
                        reason: format!("nested enum source projection stopped: {error}"),
                    }
                }
            }
        };
        report.nested_enum_family =
            nested_family::publish_prepared_nested_enum(prepared, projection);
    }
    if stopped_before_projection {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }
    host.on_family_boundary("enum-projected", &mut report, budget);
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }

    use ClassSourceNestedAnnotationProjection as Projection;
    let preparation = {
        let mut nested_port = DriverNestedPort {
            host,
            config,
            evidence,
            _marker: PhantomData,
        };
        nested_family::prepare_nested_annotation_family(
            &mut nested_port,
            &report,
            &root_nesting,
            budget,
        )
    };
    let preparation = match preparation {
        Ok((preparation, nested_execution)) => {
            merge_execution(&mut report.execution, nested_execution);
            preparation
        }
        Err(error) => {
            host.on_raw_stop_error(&error);
            merge_execution(&mut report.execution, stop_execution(&error, budget));
            report.diagnostics.push(stop_diagnostic(
                &error,
                Some(definition_provenance(&report.class)),
            ));
            NestedAnnotationPreparation::Refused {
                reason: "nested annotation proof stopped".to_owned(),
                child: None,
            }
        }
    };
    let admitted = match preparation {
        NestedAnnotationPreparation::Absent => None,
        NestedAnnotationPreparation::Refused { reason, child } => {
            report
                .diagnostics
                .push(nested_annotation_refusal_diagnostic(
                    &reason,
                    definition_provenance(&report.class),
                ));
            report.nested_annotation_family =
                ClassSourceNestedAnnotationFamily::Refused { reason, child };
            None
        }
        NestedAnnotationPreparation::Prepared { relation, child } => Some((relation, child)),
    };
    host.on_family_boundary("annotation-prepared", &mut report, budget);
    let stopped_before_projection = ends_the_request(&report.execution);
    if let Some((relation, child)) = admitted {
        let projection = if stopped_before_projection {
            Projection::Refused {
                reason: "nested annotation projection has not completed".to_owned(),
            }
        } else {
            match nested_family::project_class_source_nested_annotation(
                &report, &relation, &child, budget,
            ) {
                Ok(Ok(WrittenRoot {
                    text,
                    nested_group,
                    map,
                    ..
                })) => {
                    let at = nested_group.start;
                    let derived = map.records().to_vec();
                    match commit_embedded_insertion(
                        class_plan,
                        EmbeddedProjectionTarget {
                            channel: ProjectionKind::NestedAnnotation,
                            report: &report,
                            children: std::slice::from_ref(&relation.child),
                        },
                        text,
                        derived,
                        at,
                        host,
                    ) {
                        Ok((text, derived)) => {
                            report.text = text;
                            bind_report_class_map(&mut report, class_plan);
                            Projection::Projected { derived }
                        }
                        Err(conflict) => {
                            let reason = projection_conflict_reason(&conflict);
                            record_post_commit_conflict(class_plan, &mut report, &conflict, budget);
                            report
                                .diagnostics
                                .push(nested_annotation_refusal_diagnostic(
                                    &reason,
                                    definition_provenance(&report.class),
                                ));
                            Projection::Refused { reason }
                        }
                    }
                }
                Ok(Err(reason)) => {
                    report
                        .diagnostics
                        .push(nested_annotation_refusal_diagnostic(
                            &reason,
                            definition_provenance(&report.class),
                        ));
                    Projection::Refused { reason }
                }
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut report.execution, stop_execution(&error, budget));
                    report.diagnostics.push(stop_diagnostic(
                        &error,
                        Some(definition_provenance(&report.class)),
                    ));
                    Projection::Refused {
                        reason: format!("nested annotation source projection stopped: {error}"),
                    }
                }
            }
        };
        report.nested_annotation_family = ClassSourceNestedAnnotationFamily::Prepared {
            relation,
            child,
            projection,
        };
    }
    if stopped_before_projection {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }
    host.on_family_boundary("annotation-projected", &mut report, budget);
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }

    let root_binary_name = report
        .declaration
        .as_ref()
        .map(|declaration| declaration.item.declaration.this_class.raw().0.clone());
    let root_has_synthetic_member_rows = root_binary_name.clone().is_some_and(|root_binary| {
        root_nesting.resolved_inner_classes.iter().any(|row| {
            row.class
                .strip_prefix(root_binary.as_slice())
                .is_some_and(|tail| {
                    tail.starts_with(b"$")
                        && (!JvmBytes(tail[1..].to_vec())
                            .to_unicode()
                            .is_some_and(|name| is_java_identifier(&name))
                            || row.inner_name.is_none())
                })
        })
    });
    let scanned_static_rows = static_fold_rows.is_some();
    let instance_fold_candidate = if root_has_synthetic_member_rows {
        None
    } else {
        match &report.member_family {
            ClassSourceMemberFamily::Prepared {
                relation,
                child,
                projection,
                ..
            } if relation.access_flags & 0x0008 == 0
                && !matches!(projection, ClassSourceMemberProjection::Projected { .. }) =>
            {
                Some((relation.as_ref().clone(), child.clone()))
            }
            _ => None,
        }
    };
    let static_fold = if root_has_synthetic_member_rows {
        None
    } else if let Some(rows) = static_fold_rows.take() {
        let prepared_static = {
            let mut nested_port = DriverNestedPort {
                host,
                config,
                evidence,
                _marker: PhantomData,
            };
            nested_family::prepare_class_source_static_member_fold(
                &mut nested_port,
                &report,
                &root_nesting,
                &rows,
                &mut child_type_parameters,
                &mut child_non_sealed,
                &mut child_folded_records,
                budget,
            )
        };
        match prepared_static {
            Ok((family, fold_execution)) => {
                merge_execution(&mut report.execution, fold_execution);
                Some(family)
            }
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut report.execution, stop_execution(&error, budget));
                report.diagnostics.push(stop_diagnostic(
                    &error,
                    Some(definition_provenance(&report.class)),
                ));
                Some(ClassSourceMemberFamily::RefusedPair {
                    reason: format!("static member family preparation stopped: {error}"),
                    children: Vec::new(),
                })
            }
        }
    } else if let ClassSourceMemberFamily::Prepared {
        relation,
        child,
        projection,
        ..
    } = &report.member_family
        && relation.access_flags & 0x0008 != 0
        && matches!(projection, ClassSourceMemberProjection::Refused { .. })
    {
        Some(ClassSourceMemberFamily::PreparedStatic {
            members: vec![ClassSourceMemberChild {
                relation: relation.as_ref().clone(),
                child: child.clone(),
            }],
            projection: ClassSourceMemberProjection::Refused {
                reason: "static member family projection has not completed".to_owned(),
            },
        })
    } else {
        None
    };
    host.on_family_boundary("static-prepared", &mut report, budget);
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }
    let pure_instance_road = instance_fold_candidate.is_some() && !scanned_static_rows;
    let static_fold = static_fold.or_else(|| {
        instance_fold_candidate
            .as_ref()
            .map(|_| ClassSourceMemberFamily::PreparedStatic {
                members: Vec::new(),
                projection: ClassSourceMemberProjection::Refused {
                    reason: "static member family projection has not completed".to_owned(),
                },
            })
    });
    let mut fold_claimed_text = false;
    if let Some(mut family) = static_fold {
        let members = match &family {
            ClassSourceMemberFamily::PreparedStatic { members, .. } => Some(members.clone()),
            _ => None,
        };
        let mut projected_text = None;
        if let Some(members) = members {
            let mut projection_execution = ExecutionReport::Complete {
                usage: budget.usage(),
            };
            if let Some((relation, child)) = &instance_fold_candidate {
                let mut census_port = host.open_census_port();
                let prepared_instance = {
                    let mut nested_port = DriverNestedPort {
                        host,
                        config,
                        evidence,
                        _marker: PhantomData,
                    };
                    nested_family::prepare_class_source_instance_member_fold(
                        &mut nested_port,
                        &mut census_port,
                        &report,
                        relation,
                        child,
                        members.clone(),
                        workspace.generic_header.as_ref(),
                        &mut projection_execution,
                        budget,
                    )
                };
                match prepared_instance {
                    Ok(Ok(mut plan)) => {
                        if root_binary_name.is_some() {
                            plan.members.sort_by_key(|member| {
                                let binary = member.child.declaration.as_ref().map(|declaration| {
                                    &declaration.item.declaration.this_class.raw().0
                                });
                                root_nesting
                                    .resolved_inner_classes
                                    .iter()
                                    .position(|row| Some(&row.class) == binary)
                                    .unwrap_or(usize::MAX)
                            });
                        }
                        if !plan.bridges.is_empty()
                            && selected_scope_is_closed_jar(
                                host.snapshot_count(),
                                host.environment(),
                            )
                        {
                            let field_descriptors: Vec<&[u8]> = report
                                .fields
                                .iter()
                                .map(|field| field.item.descriptor.raw().0.as_slice())
                                .collect();
                            let method_descriptors: Vec<&[u8]> = report
                                .methods
                                .iter()
                                .map(|method| method.item.descriptor.raw().0.as_slice())
                                .collect();
                            match closed_jar_reference_check(
                                host,
                                &root_class_bytes,
                                &field_descriptors,
                                &method_descriptors,
                                Some(definition_provenance(&report.class)),
                                budget,
                            ) {
                                ClosedJarReferenceCheck::Present => {}
                                ClosedJarReferenceCheck::Withhold(_) => plan.bridges.clear(),
                                ClosedJarReferenceCheck::Stopped {
                                    execution,
                                    diagnostics,
                                } => {
                                    merge_execution(&mut projection_execution, *execution);
                                    report.diagnostics.extend(diagnostics);
                                    plan.bridges.clear();
                                }
                            }
                        }
                        let joint_projection = {
                            let mut nested_port = DriverNestedPort {
                                host,
                                config,
                                evidence,
                                _marker: PhantomData,
                            };
                            nested_family::project_class_source_member_fold(
                                &mut nested_port,
                                &report,
                                &plan,
                                &child_type_parameters,
                                &child_non_sealed,
                                &child_folded_records,
                                workspace.sealed_base.as_ref(),
                                &mut projection_execution,
                                budget,
                            )
                        };
                        match joint_projection {
                            Ok(Ok((text, derived, spans))) => {
                                let children = plan
                                    .members
                                    .iter()
                                    .map(|member| member.relation.child.clone())
                                    .collect::<Vec<_>>();
                                match commit_member_fold(
                                    class_plan, &report, &children, text, derived, spans, host,
                                ) {
                                    Ok((text, derived)) => {
                                        family = ClassSourceMemberFamily::PreparedFold {
                                            members: plan.members.clone(),
                                            projection: ClassSourceMemberProjection::Projected {
                                                derived,
                                            },
                                        };
                                        projected_text = Some(text);
                                    }
                                    Err(conflict) if pure_instance_road => {
                                        record_post_commit_conflict(
                                            class_plan,
                                            &mut report,
                                            &conflict,
                                            budget,
                                        );
                                    }
                                    Err(_) => {}
                                }
                            }
                            Ok(Err(_reason)) => {}
                            Err(error) => {
                                host.on_raw_stop_error(&error);
                                merge_execution(
                                    &mut report.execution,
                                    stop_execution(&error, budget),
                                );
                                report.diagnostics.push(stop_diagnostic(
                                    &error,
                                    Some(definition_provenance(&report.class)),
                                ));
                            }
                        }
                    }
                    Ok(Err(_reason)) => {}
                    Err(error) => {
                        if error.ends_request(budget) {
                            host.on_dependency_stop_consumed(budget, &error);
                            let (stop, diagnostics) = error
                                .into_execution(budget, Some(definition_provenance(&report.class)));
                            merge_execution(&mut report.execution, stop);
                            report.diagnostics.extend(diagnostics);
                        }
                    }
                }
            }
            merge_execution(&mut report.execution, projection_execution.clone());
            host.on_family_boundary("instance-attempt", &mut report, budget);
            if ends_the_request(&report.execution) {
                return Ok(finish_class_source_report(
                    report,
                    evidence,
                    &record_regenerated,
                    budget,
                ));
            }
            if projected_text.is_none() && !pure_instance_road {
                let child_defs = members
                    .iter()
                    .map(|member| member.relation.child.clone())
                    .collect::<Vec<_>>();
                let projected = {
                    let mut nested_port = DriverNestedPort {
                        host,
                        config,
                        evidence,
                        _marker: PhantomData,
                    };
                    nested_family::project_class_source_member_fold(
                        &mut nested_port,
                        &report,
                        &MemberFoldPlan {
                            members,
                            instances: Vec::new(),
                            bridges: Vec::new(),
                            constructor_sites: Vec::new(),
                        },
                        &child_type_parameters,
                        &child_non_sealed,
                        &child_folded_records,
                        workspace.sealed_base.as_ref(),
                        &mut projection_execution,
                        budget,
                    )
                };
                merge_execution(&mut report.execution, projection_execution);
                match projected {
                    Ok(Ok((text, derived, spans))) => {
                        match commit_member_fold(
                            class_plan,
                            &report,
                            &child_defs,
                            text,
                            derived,
                            spans,
                            host,
                        ) {
                            Ok((text, derived)) => {
                                let derived = derived
                                    .into_iter()
                                    .filter(|entry| {
                                        entry.kind != MemberFamilyDerivedKind::MethodBodyOrigin
                                    })
                                    .collect();
                                if let ClassSourceMemberFamily::PreparedStatic {
                                    projection, ..
                                } = &mut family
                                {
                                    *projection =
                                        ClassSourceMemberProjection::Projected { derived };
                                }
                                projected_text = Some(text);
                            }
                            Err(conflict) => {
                                record_post_commit_conflict(
                                    class_plan,
                                    &mut report,
                                    &conflict,
                                    budget,
                                );
                                if let ClassSourceMemberFamily::PreparedStatic {
                                    projection, ..
                                } = &mut family
                                {
                                    *projection = ClassSourceMemberProjection::Refused {
                                        reason: projection_conflict_reason(&conflict),
                                    };
                                }
                            }
                        }
                    }
                    Ok(Err(reason)) => {
                        if let ClassSourceMemberFamily::PreparedStatic { projection, .. } =
                            &mut family
                        {
                            *projection = ClassSourceMemberProjection::Refused { reason };
                        }
                    }
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        merge_execution(&mut report.execution, stop_execution(&error, budget));
                        report.diagnostics.push(stop_diagnostic(
                            &error,
                            Some(definition_provenance(&report.class)),
                        ));
                        if let ClassSourceMemberFamily::PreparedStatic { projection, .. } =
                            &mut family
                        {
                            *projection = ClassSourceMemberProjection::Refused {
                                reason: format!("static member family projection stopped: {error}"),
                            };
                        }
                    }
                }
            } else {
                merge_execution(&mut report.execution, projection_execution);
            }
        }
        if projected_text.is_some() || (scanned_static_rows && !mixed_static_fold) {
            if let Some(text) = projected_text {
                report.text = text;
                bind_report_class_map(&mut report, class_plan);
                fold_claimed_text = true;
            }
            report.member_family = family;
        }
    }
    workspace.generic_header = None;
    workspace.sealed_base = None;
    drop(child_type_parameters);
    drop(child_non_sealed);
    host.on_family_boundary("fold-projected", &mut report, budget);
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }
    if !fold_claimed_text {
        let nested_members: Vec<String> = root_nesting
            .resolved_inner_classes
            .iter()
            .filter_map(|row| {
                JvmBytes(row.class.clone())
                    .to_unicode()
                    .map(|name| name.replace('/', "."))
            })
            .filter(|name| name.contains('$'))
            .collect();
        if !nested_members.is_empty() {
            rerun_pool_spelled_structural_reads(
                host,
                evidence,
                &mut report,
                &nested_members,
                class_plan,
                budget,
            )?;
        }
    }
    host.on_family_boundary("pool-rerun", &mut report, budget);
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }
    if matches!(report.member_family, ClassSourceMemberFamily::Absent)
        && matches!(
            report.nested_enum_family,
            ClassSourceNestedEnumFamily::Absent
        )
        && matches!(
            report.nested_annotation_family,
            ClassSourceNestedAnnotationFamily::Absent
        )
        && matches!(
            report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Absent
        )
    {
        let double_brace_result = {
            let mut nested_port = DriverNestedPort {
                host,
                config,
                evidence,
                _marker: PhantomData,
            };
            nested_family::project_class_source_double_brace(
                &mut nested_port,
                &mut report,
                &root_method_asts,
                &root_nesting,
                class_plan,
                budget,
            )
        };
        match double_brace_result {
            Ok(()) => {}
            Err(error) => {
                host.on_dependency_stop_consumed(budget, &error);
                let (stop, diagnostics) =
                    error.into_execution(budget, Some(definition_provenance(&report.class)));
                merge_execution(&mut report.execution, stop);
                report.diagnostics.extend(diagnostics);
            }
        }
    }
    if ends_the_request(&report.execution) {
        return Ok(finish_class_source_report(
            report,
            evidence,
            &record_regenerated,
            budget,
        ));
    }
    if matches!(report.member_family, ClassSourceMemberFamily::Absent)
        && matches!(
            report.nested_enum_family,
            ClassSourceNestedEnumFamily::Absent
        )
        && matches!(
            report.nested_annotation_family,
            ClassSourceNestedAnnotationFamily::Absent
        )
        && matches!(
            report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Absent
        )
        && anonymous_return_sites.len() == 1
    {
        let anon_result = {
            let mut nested_port = DriverNestedPort {
                host,
                config,
                evidence,
                _marker: PhantomData,
            };
            nested_family::project_class_source_anonymous_interface(
                &mut nested_port,
                &mut report,
                &root_method_asts,
                &anonymous_return_sites,
                &root_nesting,
                class_plan,
                budget,
            )
        };
        match anon_result {
            Ok(()) => {}
            Err(error) => {
                report.anonymous_interface_projection =
                    ClassSourceAnonymousInterfaceProjection::Refused {
                        reason: error.to_string(),
                    };
                host.on_dependency_stop_consumed(budget, &error);
                let (stop, diagnostics) =
                    error.into_execution(budget, Some(definition_provenance(&report.class)));
                merge_execution(&mut report.execution, stop);
                report.diagnostics.extend(diagnostics);
            }
        }
    }
    if matches!(report.execution, ExecutionReport::Complete { .. }) {
        match project_direct_override_annotations(host, &mut report, class_plan, budget) {
            Ok(()) => {}
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut report.execution, stop_execution(&error, budget));
                report.diagnostics.push(stop_diagnostic(
                    &error,
                    Some(definition_provenance(&report.class)),
                ));
            }
        }
    }
    if matches!(report.execution, ExecutionReport::Complete { .. })
        && matches!(
            report.member_family,
            ClassSourceMemberFamily::Absent | ClassSourceMemberFamily::Refused { child: None, .. }
        )
        && matches!(
            report.nested_enum_family,
            ClassSourceNestedEnumFamily::Absent
        )
        && matches!(
            report.nested_annotation_family,
            ClassSourceNestedAnnotationFamily::Absent
        )
        && matches!(
            report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Absent
        )
        && let Err(error) = project_class_source_integer_constant_names(
            host,
            class_plan,
            &mut report,
            &workspace,
            &root_method_asts,
            budget,
        )
    {
        host.on_raw_stop_error(&error);
        merge_execution(&mut report.execution, stop_execution(&error, budget));
        report.diagnostics.push(stop_diagnostic(
            &error,
            Some(definition_provenance(&report.class)),
        ));
    }
    if !config.is_single_class_policy
        && !ends_the_request(&report.execution)
        && report
            .enum_switch_proofs
            .iter()
            .any(|proof| proof.projected && proof.helper.is_some())
        && let Some(owner_this_class) = report
            .declaration
            .as_ref()
            .map(|decl| decl.item.declaration.this_class.raw().0.as_slice())
    {
        let folded_children = collect_projected_folded_children(
            &report.member_family,
            &report.nested_enum_family,
            &report.nested_annotation_family,
        );
        match prove_folded_enum_switch_helpers(
            host,
            FoldedEnumSwitchHelpersInput {
                owner_definition: &report.class,
                owner_this_class,
                proofs: &report.enum_switch_proofs,
                table_sites: &workspace.enum_switch_table_sites,
                folded_children: &folded_children,
            },
            &mut report.execution,
            &mut report.diagnostics,
            budget,
        ) {
            Ok(helpers) => {
                report.projection_inputs.folded_enum_switch_helpers = helpers;
            }
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut report.execution, stop_execution(&error, budget));
                report.diagnostics.push(stop_diagnostic(
                    &error,
                    Some(definition_provenance(&report.class)),
                ));
            }
        }
    }
    Ok(finish_class_source_report(
        report,
        evidence,
        &record_regenerated,
        budget,
    ))
}

/// Prepare one already bound physical definition. Family assembly calls this sequentially for
/// each selected definition with the same request budget; no public operation is re-entered.
#[allow(clippy::too_many_arguments)]
pub fn prepare_physical_class_source<'a, H: ClassSourceHostPort<'a>>(
    host: &mut H,
    config: &ClassSourceDriverConfig,
    evidence: &RecoveryEvidenceRequest,
    bound: BoundClassUnit<H::ClassRead>,
    mut execution: ExecutionReport,
    mut diagnostics: Vec<Diagnostic>,
    capture_anonymous_child_asts: bool,
    is_root: bool,
    budget: &mut Budget,
) -> Result<PreparedClassUnit> {
    let mut class_plan = FirstPassLedger::new();
    let mut workspace = ClassRecoveryWorkspace::default();
    let mut enum_constructor_signatures = EnumConstructorSignatures::default();
    let source_target = config.source_target;
    let BoundClassUnit {
        read,
        declaration_item: item,
        search_coverage,
        declaration_published,
    } = bound;
    let definition = item.definition.clone();
    let mut declaration = ClassSourceDeclaration::of(item)?;
    let read_facts = host.read_facts(&read).clone();
    let read_bytes = host.read_bytes(&read).to_vec();
    let environment = host.environment().clone();
    let annotation_shells: Vec<AttributeShell> = read_facts
        .attributes
        .iter()
        .filter(|attribute| {
            matches!(
                attribute.name.raw().0.as_slice(),
                b"RuntimeVisibleAnnotations" | b"RuntimeInvisibleAnnotations"
            )
        })
        .cloned()
        .collect();
    let structure_complete =
        matches!(execution, ExecutionReport::Complete { .. }) && read_facts.stopped_at.is_none();
    if !declaration_published {
        if is_root {
            host.on_enum_body_relation_observation(
                &definition,
                Vec::new(),
                &ClassSourceEnumConstantProof::NotApplicable,
                &enum_constructor_signatures,
            );
        }
        return Ok(PreparedClassUnit {
            report: ClassSourceReport {
                source_target,
                runtime_profile: environment.runtime.profile.clone(),
                view: config.view.clone(),
                class: definition,
                declaration: None,
                stages: config.stages.clone(),
                fields: Vec::new(),
                methods: Vec::new(),
                integer_constant_projections: Vec::new(),
                direct_override_proofs: Vec::new(),
                member_family: ClassSourceMemberFamily::Absent,
                nested_enum_family: ClassSourceNestedEnumFamily::Absent,
                nested_annotation_family: ClassSourceNestedAnnotationFamily::Absent,
                anonymous_interface_projection: ClassSourceAnonymousInterfaceProjection::Absent,
                bridge_proofs: Vec::new(),
                enum_switch_proofs: Vec::new(),
                initializer_proof: if read_facts.access_flags & (ACC_ANNOTATION | 0x4000 | 0x8000)
                    == 0
                {
                    ClassSourceInitializerProof::Refused {
                        reason: "the class declaration was not published, so its static initializer group cannot be proved".to_owned(),
                    }
                } else {
                    ClassSourceInitializerProof::NotApplicable
                },
                projection_inputs: ClassSourceProjectionInputs::default(),
                text: String::new(),
                class_map: ClassSourceMap::default(),
                limits: budget.limits().clone(),
                usage: budget.usage(),
                coverage: class_view_coverage(search_coverage.as_ref(), &read_facts, false),
                execution: with_usage(execution, budget.usage()),
                diagnostics,
            },
            family_scan: FamilyRootScan::Absent,
            method_asts: Vec::new(),
            anonymous_return_sites: Vec::new(),
            nesting: ClassSourceAssemblyContext::default(),
            static_target: None,
            class_plan: class_plan.plan,
            workspace,
        });
    }
    let class_provenance = Some(definition_provenance(&definition));
    let declared_bodies = to_u64(
        read_facts
            .methods
            .iter()
            .filter(|member| class_source_runs_body(member))
            .count(),
    )?;
    let mut preparation: Option<Error> = None;
    let permitted_subclasses_declared = read_facts
        .attributes
        .iter()
        .any(|attribute| attribute.name.raw().0 == b"PermittedSubclasses");
    let prepared_read = if declared_bodies > 0 || permitted_subclasses_declared {
        match host.prepare_class_read(&read, budget) {
            Ok(prepared_read) => Some(prepared_read),
            Err(error) => {
                preparation = Some(error);
                None
            }
        }
    } else {
        None
    };
    let prepared = match &prepared_read {
        Some(prepared_read) => {
            host.on_class_prepared();
            match PreparedClass::prepare(prepared_read, budget) {
                Ok(prepared) => Some(prepared),
                Err(error) => {
                    preparation = Some(error);
                    None
                }
            }
        }
        None => None,
    };
    let mut bodies = match (&prepared, preparation) {
        (Some(prepared), _) => ClassBodies::Prepared(prepared),
        (None, Some(error)) => {
            host.on_raw_stop_error(&error);
            let stop = stop_execution(&error, budget);
            ClassBodies::Refused(Box::new(ClassBodyRefusal {
                ends: ends_the_request(&stop),
                diagnostic: stop_diagnostic(&error, class_provenance.clone()),
                stop,
            }))
        }
        (None, None) => ClassBodies::NotNeeded,
    };
    let capture_enum_group_code = match &bodies {
        ClassBodies::Prepared(prepared) => may_capture_group_code(
            prepared.class_facts(),
            prepared.member_table_stop().is_none(),
        ),
        ClassBodies::Refused(_) | ClassBodies::NotNeeded => false,
    };
    let mut constructor_count = 0_usize;
    let mut has_no_arg_enum_constructor = false;
    let mut has_int_enum_constructor = false;
    if capture_enum_group_code {
        for method in &read_facts.methods {
            budget.poll()?;
            if method.name.raw().0 == b"<init>" {
                constructor_count += 1;
                has_no_arg_enum_constructor |=
                    method.descriptor.raw().0 == b"(Ljava/lang/String;I)V";
                has_int_enum_constructor |= method.descriptor.raw().0 == b"(Ljava/lang/String;II)V";
            }
        }
    }
    let capture_enum_constructor_ast = capture_enum_group_code
        && ((constructor_count == 2 && has_no_arg_enum_constructor && has_int_enum_constructor)
            || (constructor_count == 1 && has_no_arg_enum_constructor));
    if capture_enum_constructor_ast {
        budget.charge(
            CountedBudgetDimension::IrItems,
            u64::try_from(constructor_count).unwrap_or(u64::MAX),
        )?;
    }
    let mut attempted = 0_u64;
    let mut class_port = match prepared.as_ref() {
        Some(class) => Some(host.open_fact_port(None, Some((class, &definition)), None)?),
        None => None,
    };
    let mut methods = Vec::new();
    let mut initializer_candidate_runs = Vec::new();
    let mut enum_constructor_candidate_runs = Vec::new();
    let mut enum_code_candidates = Vec::new();
    let mut enum_switch_candidate_runs = Vec::new();
    let mut accumulated_candidates = ClassSourceCandidates::default();
    let mut array_helper_use_runs = Vec::new();
    let mut member_use_scans: Vec<MemberUseScan> = Vec::new();
    let mut deferred_fields: Vec<(usize, Option<MemberDefault>)> = Vec::new();
    let mut deferred_methods: Vec<(usize, MemberAttributes, Option<GenericConstructorCandidate>)> =
        Vec::new();
    let mut generic_call_projection_inputs = Vec::<GenericCallProjectionInput>::new();
    let array_helper_census_needed = read_facts.methods.iter().any(|member| {
        member.name.raw().0.starts_with(b"lambda$")
            && member.access_flags & (0x0002 | 0x1000) == (0x0002 | 0x1000)
            && code_shell(member).is_some()
    });
    let mut enum_switch_field_use_runs = Vec::new();
    let mut enum_switch_scanned_members = Vec::new();
    let mut anonymous_allocation_scans: Vec<(PhysicalMethodId, Option<AnonymousAllocationScan>)> =
        Vec::new();
    let mut method_asts = Vec::new();
    let mut declared_method_asts = Vec::new();
    let mut proved_direct_super_inits_by_method: HashMap<PhysicalMethodId, Vec<u32>> =
        HashMap::new();
    let mut bridge_candidate_runs = Vec::new();
    let pool: Cow<'_, [CpEntryFacts]> = match (
        &prepared,
        read_facts.fields.iter().any(declares_constant_value)
            || read_facts.fields.iter().any(declares_signature)
            || read_facts.fields.iter().any(declares_member_annotations)
            || read_facts.methods.iter().any(|member| {
                declares_member_annotations(member) || declares_parameter_annotations(member)
            })
            || !annotation_shells.is_empty()
            || read_facts.attributes.iter().any(|attribute| {
                matches!(
                    attribute.name.raw().0.as_slice(),
                    b"Signature" | b"InnerClasses" | b"EnclosingMethod"
                )
            })
            || read_facts.methods.iter().any(|member| {
                declares_annotation_default(member)
                    || declares_exceptions(member)
                    || declares_signature(member)
            }),
    ) {
        (Some(prepared), _) => Cow::Borrowed(prepared.class_facts().constant_pool.as_slice()),
        (None, true) => Cow::Owned(class_constant_pool(&read_bytes, budget)?),
        (None, false) => Cow::Borrowed(&[]),
    };
    let same_class_census_needed = (read_facts.fields.iter().any(declares_signature)
        || read_facts.methods.iter().any(declares_signature))
        && {
            let this_class = read_facts.this_class.raw().0.as_slice();
            pool.iter().any(|entry| {
                matches!(
                    &entry.kind,
                    CpEntryKind::MethodRef { owner, .. }
                        | CpEntryKind::InterfaceMethodRef { owner, .. }
                        | CpEntryKind::FieldRef { owner, .. }
                        if owner.0.as_slice() == this_class
                )
            })
        };
    let generic_call_asts_needed = read_facts.methods.iter().any(|member| {
        member.name.raw().0 != b"<init>"
            && !member.name.raw().0.starts_with(b"<")
            && declares_signature(member)
            && code_shell(member).is_some()
    }) || (read_facts.methods.iter().any(|member| {
        member.name.raw().0 != b"<init>"
            && !member.name.raw().0.starts_with(b"<")
            && declares_signature(member)
    }) && pool.iter().any(|entry| {
        matches!(
            &entry.kind,
            CpEntryKind::MethodRef { owner, name, .. }
                | CpEntryKind::InterfaceMethodRef { owner, name, .. }
                if owner.0.as_slice() == read_facts.this_class.raw().0.as_slice()
                    && !name.0.starts_with(b"<")
                    && read_facts.methods.iter().any(|member| {
                        member.name.raw().0 == name.0
                            && !member.name.raw().0.starts_with(b"<")
                            && declares_signature(member)
                    })
        )
    }));
    let nesting_shells: Vec<AttributeShell> = read_facts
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
    let mut assembly_context = ClassSourceAssemblyContext::default();
    let mut family_scan = FamilyRootScan::Absent;
    let mut static_target = None;
    let mut static_target_dependencies = Vec::new();
    if !nesting_shells.is_empty() {
        match read_class_source_assembly_context(&read_bytes, &nesting_shells, &pool, budget) {
            Ok(context) => {
                assembly_context = context;
                match scan_family_root(
                    &read_facts.this_class.raw().0,
                    &assembly_context,
                    &pool,
                    budget,
                ) {
                    Ok(scan) => family_scan = scan,
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        merge_execution(&mut execution, stop_execution(&error, budget));
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                        family_scan =
                            FamilyRootScan::Refused("member relation scan stopped".to_owned());
                    }
                }
            }
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                family_scan = FamilyRootScan::Refused(
                    "typed nesting attributes could not be read".to_owned(),
                );
            }
        }
    }
    let source_names = SourceClassNames {
        current_class: Some(&read_facts.this_class.raw().0),
        inner_classes: &assembly_context.resolved_inner_classes,
    };
    if let FamilyRootScan::Candidate(candidate) = &family_scan
        && candidate.access_flags & 0x0008 != 0
    {
        let mut target_port = DriverMethodQueryPort {
            host,
            _marker: PhantomData,
        };
        match prove_static_family_target(
            &mut target_port,
            StaticFamilyTargetInput {
                source_target,
                root_definition: &definition,
                root_name: &read_facts.this_class.raw().0,
                root: &read_facts,
                candidate,
            },
            budget,
            &mut static_target_dependencies,
        ) {
            Ok(target) => static_target = target,
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                family_scan =
                    FamilyRootScan::Refused("static member target proof stopped".to_owned());
            }
        }
    }
    let mut generic_header: Option<ClassGenericHeader> = None;
    let mut direct_generic_superclass: Option<DirectSuperclassInitContext> = None;
    let mut direct_generic_superclass_candidate = None;
    let mut header_interface_arguments: Vec<Vec<u8>> = Vec::new();
    let class_signature_present = read_facts
        .attributes
        .iter()
        .any(|attribute| attribute.name.raw().0 == b"Signature");
    let mut class_signature_stop = false;
    match declaration.project_generic_signature(
        ClassGenericSignatureInput {
            source_target,
            bytes: &read_bytes,
            shells: &read_facts.attributes,
            pool: &pool,
            nesting: &assembly_context,
        },
        budget,
        |position, name, argument_count, budget| match position {
            ClassHeaderParentPosition::DirectSuperclass => {
                direct_generic_superclass_candidate = prove_direct_generic_superclass_parent(
                    host,
                    &definition,
                    name,
                    argument_count,
                    &mut execution,
                    budget,
                )?;
                Ok(if direct_generic_superclass_candidate.is_some() {
                    ClassHeaderParentProof::Proved
                } else {
                    ClassHeaderParentProof::Contradicted
                })
            }
            ClassHeaderParentPosition::Interface => prove_header_interface_definition(
                host,
                config.is_single_class_policy,
                &definition,
                name,
                argument_count,
                &mut execution,
                budget,
            ),
        },
    ) {
        Ok(admitted) => {
            if let Some((header, arguments)) = admitted {
                generic_header = Some(header);
                header_interface_arguments = arguments;
                if let (Some(parent), Some(child_signature)) = (
                    direct_generic_superclass_candidate.take(),
                    declaration.generic_signature.as_ref(),
                ) {
                    direct_generic_superclass = Some(DirectSuperclassInitContext {
                        child_name: read_facts.this_class.raw().clone(),
                        child_signature: child_signature.clone(),
                        parent_loader: parent.loader,
                        parent_definition: parent.definition,
                        parent_bytes: parent.bytes,
                        parent_facts: parent.facts,
                    });
                }
            }
        }
        Err(error) => {
            host.on_raw_stop_error(&error);
            merge_execution(&mut execution, stop_execution(&error, budget));
            diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
            class_signature_stop = true;
        }
    }
    let physical_interfaces_raw: Vec<Vec<u8>> = read_facts
        .interfaces
        .iter()
        .map(|name| name.raw().0.clone())
        .collect();
    if !class_signature_stop && !annotation_shells.is_empty() {
        match attribute_facts(&read_bytes, &annotation_shells, &pool, budget) {
            Ok(facts) => {
                let attributes = annotation_shells
                    .iter()
                    .map(|attribute| {
                        let annotations = match attribute.name.raw().0.as_slice() {
                            b"RuntimeVisibleAnnotations" => {
                                facts.runtime_visible_annotations.clone()
                            }
                            b"RuntimeInvisibleAnnotations" => {
                                facts.runtime_invisible_annotations.clone()
                            }
                            _ => unreachable!("only annotation shells were selected"),
                        };
                        ClassAnnotationAttribute {
                            attribute: attribute.clone(),
                            annotations,
                        }
                    })
                    .collect();
                declaration = declaration.with_annotations(attributes, &pool, source_names);
            }
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                declaration
                    .annotation_refusals
                    .push(format!("annotation attribute read stopped: {}", error));
                declaration.annotation_attributes = annotation_shells
                    .into_iter()
                    .map(|attribute| ClassAnnotationAttribute {
                        attribute,
                        annotations: Vec::new(),
                    })
                    .collect();
            }
        }
    }
    let mut fields = Vec::new();
    let mut constant_value_spellable = Vec::new();
    let integer_constant_candidates = &mut workspace.integer_constant_candidates;
    let mut ended = class_signature_stop;
    let capture_assert_asts = read_facts.access_flags & (0x0200 | 0x2000 | 0x4000 | 0x8000) == 0
        && read_facts.fields.iter().any(|field| {
            field.name.raw().0 == ASSERT_SWITCH_FIELD_NAME.as_bytes()
                && field.access_flags & (0x0008 | 0x0010 | 0x1000) == (0x0008 | 0x0010 | 0x1000)
        });
    let mut constructor_count = 0usize;
    let mut has_primitive_array_field = false;
    if !ended
        && structure_complete
        && read_facts.access_flags & (0x0200 | 0x2000 | 0x4000 | 0x8000) == 0
    {
        for method in &read_facts.methods {
            if let Err(error) = budget
                .poll()
                .and_then(|()| budget.charge(CountedBudgetDimension::AnalysisSteps, 1))
            {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                ended = true;
                break;
            }
            if method.name.raw().0 == b"<init>" {
                constructor_count += 1;
            }
        }
        if !ended {
            for field in &read_facts.fields {
                if let Err(error) = budget
                    .poll()
                    .and_then(|()| budget.charge(CountedBudgetDimension::AnalysisSteps, 1))
                {
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut execution, stop_execution(&error, budget));
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    ended = true;
                    break;
                }
                let descriptor = field.descriptor.raw().0.as_slice();
                if field.access_flags & 0x0008 == 0
                    && matches!(
                        descriptor,
                        b"[Z" | b"[B" | b"[C" | b"[S" | b"[I" | b"[J" | b"[F" | b"[D"
                    )
                {
                    has_primitive_array_field = true;
                }
            }
        }
    }
    let capture_instance_array_ctor_asts = !ended
        && structure_complete
        && read_facts.access_flags & (0x0200 | 0x2000 | 0x4000 | 0x8000) == 0
        && constructor_count >= 1
        && has_primitive_array_field;
    for (index, field) in read_facts.fields.iter().enumerate() {
        if ended {
            break;
        }
        if let Err(error) = charge_item(budget) {
            host.on_raw_stop_error(&error);
            merge_execution(&mut execution, stop_execution(&error, budget));
            diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
            ended = true;
            break;
        }
        let item = field_item(&definition, index, field)?;
        let (constant, constant_refusal) =
            match declared_constant_value(&read_bytes, field, &pool, budget) {
                Ok(constant) => (constant, None),
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    let stop = stop_execution(&error, budget);
                    let ends = ends_the_request(&stop);
                    merge_execution(&mut execution, stop);
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    if ends {
                        ended = true;
                        break;
                    }
                    (None, Some(error))
                }
            };
        constant_value_spellable.push(constant.is_some());
        let annotation_read = declared_member_annotations(&read_bytes, field, &pool, budget);
        let mut annotation_stop = None;
        for error in &annotation_read.errors {
            host.on_raw_stop_error(error);
            let stop = stop_execution(error, budget);
            merge_execution(&mut execution, stop.clone());
            diagnostics.push(stop_diagnostic(error, class_provenance.clone()));
            if ends_the_request(&stop) && annotation_stop.is_none() {
                annotation_stop = Some(error.clone());
            }
        }
        let mut source_field = ClassSourceField::of(
            item,
            source_names,
            constant.as_ref(),
            annotation_read.facts,
            &pool,
        );
        if let Some(error) = constant_refusal {
            source_field.refuse_constant_value(&error);
        }
        if annotation_stop.is_some() {
            fields.push(source_field);
            ended = true;
            break;
        }
        match project_field_signature(
            &mut source_field,
            field,
            constant.as_ref(),
            FieldSignatureClassContext {
                bytes: &read_bytes,
                pool: &pool,
                class_internal: &declaration.item.declaration.this_class.raw().0,
                class_flags: declaration.item.declaration.access_flags,
                class_scope: generic_header
                    .as_ref()
                    .map(|header| header.scope.type_parameters.as_slice())
                    .unwrap_or(&[]),
                class_header_projected: generic_header.is_some(),
                java_release: environment.runtime.profile.java_release,
            },
            FieldSignatureSameClassContext {
                same_class: SameClassBinding::Pending,
                same_class_note: "",
                same_class_field_uses: &[],
                published_method_parameters: &[],
            },
            budget,
        ) {
            Ok(SignatureProjection::Settled) => {}
            Ok(SignatureProjection::DeferredSameClass) => {
                deferred_fields.push((index, constant.clone()));
            }
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                fields.push(source_field);
                ended = true;
                break;
            }
        }
        if let Some(candidate) = integer_constant_source_candidate(
            constant.as_ref(),
            source_field.declaration.is_some(),
            source_field.item.access_flags,
            &field.descriptor.raw().0,
            &field.attributes,
            &source_field.item.name.raw().0,
        ) {
            integer_constant_candidates.push(IntegerConstantCandidate {
                field: source_field.item.identity.clone(),
                index: source_field.item.index,
                name: candidate.name,
                value: candidate.value,
            });
        }
        fields.push(source_field);
    }
    if !structure_complete
        || ended
        || u64::try_from(fields.len()).ok() != Some(read_facts.field_count)
    {
        integer_constant_candidates.clear();
    } else {
        let keep = unique_integer_constant_candidate_mask(
            fields
                .iter()
                .map(|field| field.item.name.raw().0.as_slice()),
            integer_constant_candidates
                .iter()
                .map(|candidate| (candidate.raw_name(), candidate.value)),
        );
        let mut index = 0;
        integer_constant_candidates.retain(|_| {
            let decision = keep[index];
            index += 1;
            decision
        });
    }
    if declared_bodies > 0
        && matches!(bodies, ClassBodies::Prepared(_))
        && let Err(error) = budget.check(CountedBudgetDimension::IrItems, 1)
    {
        host.on_raw_stop_error(&error);
        let stop = stop_execution(&error, budget);
        let diagnostic = stop_diagnostic(&error, class_provenance.clone());
        merge_execution(&mut execution, stop.clone());
        diagnostics.push(diagnostic.clone());
        bodies = ClassBodies::Refused(Box::new(ClassBodyRefusal {
            ends: ends_the_request(&stop),
            diagnostic,
            stop,
        }));
    }
    for (index, member) in read_facts.methods.iter().enumerate() {
        if ended {
            break;
        }
        let item = method_item(&definition, index, member)?;
        let annotation_read = declared_member_annotations(&read_bytes, member, &pool, budget);
        let mut annotation_stop = None;
        for error in &annotation_read.errors {
            host.on_raw_stop_error(error);
            let stop = stop_execution(error, budget);
            merge_execution(&mut execution, stop.clone());
            diagnostics.push(stop_diagnostic(error, class_provenance.clone()));
            if ends_the_request(&stop) && annotation_stop.is_none() {
                annotation_stop = Some(error.clone());
            }
        }
        if let Some(error) = annotation_stop {
            let stop = stop_execution(&error, budget);
            let spelled = spell_method(
                &item,
                None,
                None,
                &declaration.name,
                source_names,
                read_facts.access_flags,
                None,
                None,
                &annotation_read.facts,
                &pool,
            );
            let record = ClassSourceMethod::refused(
                item,
                spelled,
                stop.clone(),
                vec![stop_diagnostic(&error, class_provenance.clone())],
            );
            if let Err(charge) = charge_item(budget) {
                host.on_raw_stop_error(&charge);
                merge_execution(&mut execution, stop_execution(&charge, budget));
                diagnostics.push(stop_diagnostic(&charge, class_provenance.clone()));
                break;
            }
            methods.push(record);
            break;
        }
        let (attributes, default) =
            match declared_member_attributes(&read_bytes, member, &pool, budget).and_then(
                |mut attributes| {
                    if let Some(parameters) = &attributes.parameters {
                        budget.charge(
                            CountedBudgetDimension::AnalysisSteps,
                            u64::try_from(parameters.len())
                                .unwrap_or(u64::MAX)
                                .saturating_mul(
                                    u64::try_from(read_facts.fields.len()).unwrap_or(u64::MAX),
                                ),
                        )?;
                        if parameters.iter().any(|parameter| {
                            read_facts
                                .fields
                                .iter()
                                .any(|field| field.name.raw() == &parameter.name)
                        }) {
                            attributes.parameters = None;
                        }
                    }
                    let default = attributes
                        .default
                        .as_ref()
                        .map(|value| resolve_default(value, &pool, source_names))
                        .transpose()?;
                    Ok((attributes, default))
                },
            ) {
                Ok(attributes) => attributes,
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    let stop = stop_execution(&error, budget);
                    let ends = ends_the_request(&stop);
                    let spelled = spell_method(
                        &item,
                        None,
                        None,
                        &declaration.name,
                        source_names,
                        read_facts.access_flags,
                        None,
                        None,
                        &annotation_read.facts,
                        &pool,
                    );
                    let record = ClassSourceMethod::refused(
                        item,
                        spelled,
                        stop.clone(),
                        vec![stop_diagnostic(&error, class_provenance.clone())],
                    );
                    merge_execution(&mut execution, stop);
                    if let Err(charge) = charge_item(budget) {
                        host.on_raw_stop_error(&charge);
                        merge_execution(&mut execution, stop_execution(&charge, budget));
                        diagnostics.push(stop_diagnostic(&charge, class_provenance.clone()));
                        break;
                    }
                    methods.push(record);
                    if ends {
                        break;
                    }
                    continue;
                }
            };
        let signature_owner = ClassSignatureOwnerContext {
            bytes: &read_bytes,
            pool: &pool,
            class_internal: &read_facts.this_class.raw().0,
            class_flags: read_facts.access_flags,
            class_superclass: read_facts
                .super_class
                .as_ref()
                .map(|name| name.raw().0.as_slice()),
            class_interfaces: &physical_interfaces_raw,
            class_scope: generic_header
                .as_ref()
                .map(|header| header.scope.type_parameters.as_slice())
                .unwrap_or(&[]),
        };
        let typed_functional_kind = match typed_functional_signature_target(
            member,
            &attributes,
            signature_owner,
            class_signature_present,
            budget,
        ) {
            Ok(kind) => kind,
            Err(error @ (Error::BudgetExceeded { .. } | Error::Cancelled { .. })) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                break;
            }
            Err(_) => None,
        };
        let spelled = spell_method(
            &item,
            None,
            None,
            &declaration.name,
            source_names,
            read_facts.access_flags,
            Some(&attributes),
            default.as_ref(),
            &annotation_read.facts,
            &pool,
        );
        let mut published_generic_return: Option<GenericReturnCandidate> = None;
        let mut disposition = GenericSignatureDisposition::Physical;
        let (record, stops, ends) = if spelled.declaration.is_none() {
            (
                ClassSourceMethod::unspelled(item, spelled),
                Vec::new(),
                false,
            )
        } else if !class_source_runs_body(member) {
            let mut record =
                ClassSourceMethod::no_body(item, no_body_kind(member.access_flags), spelled);
            let mut stops = Vec::new();
            if generic_call_asts_needed && declares_signature(member) {
                match generic_call_signature_needs_transaction(member, &read_bytes, &pool, budget) {
                    Ok(true) => match record.generic_call_projection_state(disposition, budget) {
                        Ok(projection_state) => {
                            generic_call_projection_inputs.push(GenericCallProjectionInput {
                                index,
                                attributes: attributes.clone(),
                                projection_state: Some(projection_state),
                            });
                        }
                        Err(error) => {
                            host.on_raw_stop_error(&error);
                            stops.push(stop_execution(&error, budget));
                            diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                        }
                    },
                    Ok(false) => {}
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        stops.push(stop_execution(&error, budget));
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    }
                }
            }
            if !stops.iter().any(ends_the_request) {
                match project_method_signature(
                    &mut record,
                    &mut disposition,
                    &mut enum_constructor_signatures,
                    MethodSignatureMemberInput {
                        member,
                        attributes: &attributes,
                        candidate: None,
                        constructor_candidate: None,
                        same_class: SameClassBinding::Pending,
                        unproved_this_delegate_bci: None,
                    },
                    MethodSignatureProjectionContext {
                        owner: signature_owner,
                        physical_fields: &read_facts.fields,
                        class_signature_present,
                        resolved_inner_classes: &assembly_context.resolved_inner_classes,
                        source_target,
                    },
                    budget,
                ) {
                    Ok(SignatureProjection::Settled) => {}
                    Ok(SignatureProjection::DeferredSameClass) => {
                        deferred_methods.push((index, attributes, None));
                    }
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        stops.push(stop_execution(&error, budget));
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    }
                }
            }
            let ends = stops.iter().any(ends_the_request);
            (record, stops, ends)
        } else {
            let member_request = MethodAnalysisRequest {
                environment: environment.clone(),
                method: item.identity.clone(),
                stages: config.stages.clone(),
            };
            match &bodies {
                ClassBodies::Prepared(prepared) => {
                    attempted = attempted.saturating_add(1);
                    match recover_prepared_member(
                        host,
                        PreparedMemberCall {
                            source_target,
                            request: &member_request,
                            prepared,
                            assembly_context: &assembly_context,
                            method_index: item.index,
                            method_parameters: attributes.parameters.as_deref(),
                            evidence,
                        },
                        PreparedMemberOptions {
                            fact_port: class_port
                                .as_mut()
                                .expect("a prepared class opens one fact port"),
                            prove_generic_return: member
                                .attributes
                                .iter()
                                .any(|attribute| attribute.name.raw().0 == b"Signature"),
                            typed_functional_kind,
                            capture_enum_group_code,
                            capture_enum_constructor_ast,
                            array_helper_census_needed,
                            capture_array_helper_use_table: array_helper_use_runs.is_empty(),
                            capture_anonymous_child_asts,
                            capture_assert_asts,
                            capture_instance_array_ctor_asts,
                            capture_record_ctor_ast: source_target >= SourceTarget::JAVA_17
                                && read_facts
                                    .attributes
                                    .iter()
                                    .any(|attribute| attribute.name.raw().0 == b"Record"),
                            capture_integer_constant_asts: !integer_constant_candidates.is_empty(),
                            capture_member_uses: same_class_census_needed
                                || generic_call_asts_needed
                                || class_signature_present,
                            capture_member_use_bootstrap: member_use_scans.is_empty(),
                            retain_generic_call_asts: generic_call_asts_needed,
                            static_member_target: static_target.as_ref(),
                            dependency_inputs: &static_target_dependencies,
                            direct_generic_superclass: direct_generic_superclass.as_ref(),
                        },
                        budget,
                    ) {
                        Ok(PreparedMemberRecovery {
                            recovered,
                            initializer: candidates_for_member,
                            enum_constructor: enum_constructor_candidates,
                            bridge: bridge_candidate,
                            enum_switches: enum_switch_candidates,
                            internal_candidates: mut member_internal_candidates,
                            array_helper_uses,
                            enum_switch_field_uses,
                            member_uses: member_use_scan,
                            generic_return,
                            typed_functional_target,
                            generic_constructor,
                            anonymous_allocations,
                            ast,
                            declared_ast,
                            enum_code: enum_code_candidate,
                            proved_direct_super_inits,
                        }) => {
                            if !proved_direct_super_inits.is_empty() {
                                proved_direct_super_inits_by_method
                                    .insert(item.identity.clone(), proved_direct_super_inits);
                            }
                            if let Some(candidates) = candidates_for_member {
                                initializer_candidate_runs.push(candidates);
                            }
                            if let Some(candidate) = enum_constructor_candidates {
                                enum_constructor_candidate_runs.push(candidate);
                            }
                            if let Some(candidate) = enum_code_candidate {
                                enum_code_candidates.push(candidate);
                            }
                            if let Some(candidate) = bridge_candidate {
                                bridge_candidate_runs.push(candidate);
                            }
                            if let Some(candidates) = enum_switch_candidates {
                                enum_switch_candidate_runs.extend(candidates);
                            }
                            accumulated_candidates
                                .extend_internal_candidates(&mut member_internal_candidates);
                            if let Some(scan) = array_helper_uses {
                                array_helper_use_runs.push(scan);
                            }
                            if let Some(scan) = member_use_scan {
                                member_use_scans.push(scan);
                            }
                            if let Some(uses) = enum_switch_field_uses {
                                enum_switch_scanned_members.push(item.identity.clone());
                                enum_switch_field_use_runs.extend(uses);
                            }
                            anonymous_allocation_scans
                                .push((item.identity.clone(), anonymous_allocations.clone()));
                            if (ast.is_some() || generic_constructor.is_some())
                                && let Some(ast) = ast
                            {
                                method_asts.push((
                                    item.identity.clone(),
                                    ast,
                                    generic_constructor.clone(),
                                    anonymous_allocations,
                                ));
                            }
                            let analysis = ClassSourceRunFacts {
                                execution: recovered.analysis.execution.clone(),
                                diagnostics: to_u64(recovered.analysis.diagnostics.len())?,
                            };
                            let spelled = spell_method(
                                &item,
                                Some(&recovered.facts),
                                Some(&recovered.recovery.parameter_names),
                                &declaration.name,
                                source_names,
                                read_facts.access_flags,
                                Some(&attributes),
                                default.as_ref(),
                                &annotation_read.facts,
                                &pool,
                            );
                            let report = recovered.recovery;
                            let mut stops =
                                vec![analysis.execution.clone(), report.execution.clone()];
                            if let Some(unread_count) = generic_return
                                .as_ref()
                                .and_then(|candidate| candidate.unread_parameter_slot_count())
                            {
                                let result = budget.poll().and_then(|()| {
                                    budget.charge(
                                        CountedBudgetDimension::IrItems,
                                        u64::try_from(unread_count).unwrap_or(u64::MAX),
                                    )
                                });
                                if let Err(error) = result {
                                    host.on_raw_stop_error(&error);
                                    stops.push(stop_execution(&error, budget));
                                    diagnostics
                                        .push(stop_diagnostic(&error, class_provenance.clone()));
                                }
                            }
                            let mut record = ClassSourceMethod::recovered(
                                item,
                                spelled,
                                Box::new(report),
                                analysis,
                            );
                            if let Some(ast) = declared_ast {
                                match record.generic_call_projection_state(disposition, budget) {
                                    Ok(state) => declared_method_asts.push((
                                        record.item.identity.clone(),
                                        ast,
                                        state,
                                    )),
                                    Err(error) => {
                                        host.on_raw_stop_error(&error);
                                        stops.push(stop_execution(&error, budget));
                                        diagnostics.push(stop_diagnostic(
                                            &error,
                                            class_provenance.clone(),
                                        ));
                                    }
                                }
                            }
                            if !stops.iter().any(ends_the_request)
                                && generic_call_asts_needed
                                && declares_signature(member)
                            {
                                match generic_call_signature_needs_transaction(
                                    member,
                                    &read_bytes,
                                    &pool,
                                    budget,
                                ) {
                                    Ok(true) => match record
                                        .generic_call_projection_state(disposition, budget)
                                    {
                                        Ok(projection_state) => {
                                            generic_call_projection_inputs.push(
                                                GenericCallProjectionInput {
                                                    index,
                                                    attributes: attributes.clone(),
                                                    projection_state: Some(projection_state),
                                                },
                                            );
                                        }
                                        Err(error) => {
                                            host.on_raw_stop_error(&error);
                                            stops.push(stop_execution(&error, budget));
                                            diagnostics.push(stop_diagnostic(
                                                &error,
                                                class_provenance.clone(),
                                            ));
                                        }
                                    },
                                    Ok(false) => {}
                                    Err(error) => {
                                        host.on_raw_stop_error(&error);
                                        stops.push(stop_execution(&error, budget));
                                        diagnostics.push(stop_diagnostic(
                                            &error,
                                            class_provenance.clone(),
                                        ));
                                    }
                                }
                            }
                            let signature_candidate = generic_return
                                .as_ref()
                                .filter(|candidate| !candidate.is_static_member_creation());
                            if !stops.iter().any(ends_the_request) {
                                match project_method_signature(
                                    &mut record,
                                    &mut disposition,
                                    &mut enum_constructor_signatures,
                                    MethodSignatureMemberInput {
                                        member,
                                        attributes: &attributes,
                                        candidate: signature_candidate,
                                        constructor_candidate: generic_constructor.as_ref(),
                                        same_class: SameClassBinding::Pending,
                                        unproved_this_delegate_bci: None,
                                    },
                                    MethodSignatureProjectionContext {
                                        owner: signature_owner,
                                        physical_fields: &read_facts.fields,
                                        class_signature_present,
                                        resolved_inner_classes: &assembly_context
                                            .resolved_inner_classes,
                                        source_target,
                                    },
                                    budget,
                                ) {
                                    Ok(SignatureProjection::Settled) => {}
                                    Ok(SignatureProjection::DeferredSameClass) => {
                                        if let Some(unread_count) =
                                            signature_candidate.and_then(|candidate| {
                                                candidate.unread_parameter_slot_count()
                                            })
                                        {
                                            let result = budget.poll().and_then(|()| {
                                                budget.charge(
                                                    CountedBudgetDimension::IrItems,
                                                    u64::try_from(unread_count).unwrap_or(u64::MAX),
                                                )
                                            });
                                            if let Err(error) = result {
                                                host.on_raw_stop_error(&error);
                                                stops.push(stop_execution(&error, budget));
                                                diagnostics.push(stop_diagnostic(
                                                    &error,
                                                    class_provenance.clone(),
                                                ));
                                            }
                                        }
                                        if !stops.iter().any(ends_the_request) {
                                            deferred_methods.push((
                                                index,
                                                attributes.clone(),
                                                generic_constructor.clone(),
                                            ));
                                        }
                                    }
                                    Err(error) => {
                                        host.on_raw_stop_error(&error);
                                        stops.push(stop_execution(&error, budget));
                                        diagnostics.push(stop_diagnostic(
                                            &error,
                                            class_provenance.clone(),
                                        ));
                                    }
                                }
                            }
                            if typed_functional_target.is_some_and(|target| {
                                target.kind == TypedFunctionalKind::FunctionStringInteger
                            }) {
                                record.withhold_unprojected_functional_body(disposition);
                            }
                            let ends = stops.iter().any(ends_the_request);
                            published_generic_return = generic_return;
                            (record, stops, ends)
                        }
                        Err(error) => {
                            host.on_raw_stop_error(&error);
                            anonymous_allocation_scans.push((item.identity.clone(), None));
                            let stop = stop_execution(&error, budget);
                            let ends = ends_the_request(&stop);
                            let record = ClassSourceMethod::refused(
                                item,
                                spelled,
                                stop.clone(),
                                vec![stop_diagnostic(&error, class_provenance.clone())],
                            );
                            (record, vec![stop], ends)
                        }
                    }
                }
                ClassBodies::Refused(refusal) => (
                    ClassSourceMethod::refused(
                        item,
                        spelled,
                        refusal.stop.clone(),
                        vec![refusal.diagnostic.clone()],
                    ),
                    vec![refusal.stop.clone()],
                    refusal.ends,
                ),
                ClassBodies::NotNeeded => unreachable!(
                    "a member that runs a body belongs to a class the preparation counted"
                ),
            }
        };
        let publication_stopped = stops.iter().any(|stop| {
            matches!(
                stop,
                ExecutionReport::Cancelled { .. }
                    | ExecutionReport::Partial {
                        reason: TerminationReason::BudgetExceeded {
                            dimension: BudgetDimension::ElapsedMillis
                        },
                        ..
                    }
                    | ExecutionReport::Failed {
                        reason: TerminationReason::BudgetExceeded {
                            dimension: BudgetDimension::ElapsedMillis
                        },
                        ..
                    }
            )
        });
        for stop in stops {
            merge_execution(&mut execution, stop);
        }
        if ends
            && (publication_stopped
                || budget.cancellation_token().is_cancelled()
                || budget
                    .ledger()
                    .is_some_and(|ledger| ledger.stop_reason().is_some()))
        {
            extend_request_ending_member_diagnostics(record.outcome, &mut diagnostics);
            break;
        }
        if let Err(error) = charge_item(budget) {
            host.on_raw_stop_error(&error);
            merge_execution(&mut execution, stop_execution(&error, budget));
            diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
            break;
        }
        if let Some(candidate) = published_generic_return {
            workspace.generic_return_candidates.record(
                &record.item.identity,
                record.item.index,
                candidate,
            );
        }
        workspace.generic_signature_dispositions.record(
            &record.item.identity,
            record.item.index,
            disposition,
        );
        methods.push(record);
        if ends {
            ended = true;
        }
    }

    let (
        bridge_proofs,
        enum_switch_proofs,
        initializer_proof,
        enum_projection,
        enum_permitted_subclasses_covered,
        initializer_field_order,
        hidden_assert_fields,
        array_helper_method_indices,
        array_projection_markers,
        array_projection_method_texts,
        staged_member_emissions,
    ) = if ends_the_request(&execution) {
        if is_root {
            host.on_enum_body_relation_observation(
                &definition,
                Vec::new(),
                &ClassSourceEnumConstantProof::Stopped {
                    reason: "the class-source member run stopped before the complete enum proof"
                        .to_owned(),
                },
                &enum_constructor_signatures,
            );
        }
        for input in &mut generic_call_projection_inputs {
            if input.index < methods.len() {
                let method = &mut methods[input.index];
                if workspace
                    .generic_signature_dispositions
                    .of(&method.item.identity, method.item.index)
                    .is_refused()
                {
                    continue;
                }
                if let Some(state) = input.projection_state.take() {
                    method.install_generic_call_projection_state(
                        state,
                        &mut workspace.generic_signature_dispositions,
                    );
                }
            }
        }
        generic_call_projection_inputs.clear();
        (
            Vec::new(),
            Vec::new(),
            if read_facts.access_flags & (ACC_ANNOTATION | 0x4000 | 0x8000) == 0 {
                ClassSourceInitializerProof::Refused {
                    reason: "the class-source request stopped before initializer projection"
                        .to_owned(),
                }
            } else {
                ClassSourceInitializerProof::NotApplicable
            },
            None,
            false,
            None,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
    } else {
        if !(deferred_fields.is_empty()
            && deferred_methods.is_empty()
            && generic_call_projection_inputs.is_empty())
        {
            let inventory_complete = structure_complete
                && !ended
                && methods.len() == read_facts.methods.len()
                && read_facts
                    .methods
                    .iter()
                    .zip(&methods)
                    .all(|(header, method)| {
                        if !class_source_runs_body(header) {
                            return true;
                        }
                        member_use_scans.iter().any(|scan| {
                            scan.complete && scan.member.as_ref() == Some(&method.item.identity)
                        })
                    })
                && (member_use_scans.iter().any(|scan| scan.bootstrap_captured)
                    || read_facts
                        .methods
                        .iter()
                        .filter(|header| class_source_runs_body(header))
                        .count()
                        == 0);
            let generic_projection_inventory_ready = generic_call_projection_inputs.is_empty()
                || (inventory_complete && (!class_signature_present || generic_header.is_some()));
            if !generic_projection_inventory_ready {
                for input in &mut generic_call_projection_inputs {
                    if input.index < methods.len() {
                        let method = &mut methods[input.index];
                        if workspace
                            .generic_signature_dispositions
                            .of(&method.item.identity, method.item.index)
                            .is_refused()
                        {
                            continue;
                        }
                        if let Some(state) = input.projection_state.take() {
                            method.install_generic_call_projection_state(
                                state,
                                &mut workspace.generic_signature_dispositions,
                            );
                        }
                    }
                }
                generic_call_projection_inputs.clear();
            }
            let invokes: Vec<SameClassInvokeUse> = member_use_scans
                .iter()
                .flat_map(|scan| scan.invokes.iter().cloned())
                .collect();
            let mut field_uses: Vec<SameClassFieldUse> = member_use_scans
                .iter()
                .flat_map(|scan| scan.field_uses.iter().cloned())
                .collect();
            attach_same_class_field_receivers(&accumulated_candidates, &mut field_uses, budget)?;
            budget.charge(
                CountedBudgetDimension::AnalysisSteps,
                u64::try_from(methods.len()).unwrap_or(u64::MAX),
            )?;
            let mut source_complete_methods = HashSet::<PhysicalMethodId>::new();
            for method in &methods {
                budget.poll()?;
                if matches!(
                    &method.outcome,
                    ClassSourceOutcome::Recovered { report, analysis }
                        if matches!(report.execution, ExecutionReport::Complete { .. })
                            && matches!(analysis.execution, ExecutionReport::Complete { .. })
                            && report.quality == Quality::Structured
                            && report.representation == Representation::Java
                            && report.content == RecoveryContent::ContainsStatements
                            && report.fallbacks.is_empty()
                ) {
                    source_complete_methods.insert(method.item.identity.clone());
                }
            }
            for use_site in &mut field_uses {
                budget.poll()?;
                use_site.source_complete =
                    source_complete_methods.contains(&use_site.physical_method);
            }
            let member_refs: Vec<SameClassMemberRef> = member_use_scans
                .iter()
                .flat_map(|scan| scan.member_refs.iter().cloned())
                .collect();
            let facts = SameClassUseFacts {
                complete: inventory_complete,
                invokes: &invokes,
                field_uses: &field_uses,
                member_refs: &member_refs,
            };
            if generic_projection_inventory_ready {
                for (index, attributes, constructor_candidate) in deferred_methods {
                    let binding = match prove_same_class_method_binding(
                        &read_facts.this_class.raw().0,
                        read_facts
                            .super_class
                            .as_ref()
                            .map(|name| name.raw().0.as_slice()),
                        &physical_interfaces_raw,
                        &read_facts.methods,
                        index,
                        &facts,
                        budget,
                    ) {
                        Ok(binding) => binding,
                        Err(error) => {
                            host.on_raw_stop_error(&error);
                            merge_execution(&mut execution, stop_execution(&error, budget));
                            diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                            ended = true;
                            break;
                        }
                    };
                    let this_delegate_bci = match unproved_same_class_this_delegate_bci(
                        &read_facts.this_class.raw().0,
                        &read_facts.methods[index],
                        &facts,
                        budget,
                    ) {
                        Ok(bci) => bci,
                        Err(error) => {
                            host.on_raw_stop_error(&error);
                            merge_execution(&mut execution, stop_execution(&error, budget));
                            diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                            ended = true;
                            break;
                        }
                    };
                    let candidate = {
                        let method = &methods[index];
                        workspace
                            .generic_return_candidates
                            .of(&method.item.identity, method.item.index)
                            .filter(|candidate| !candidate.is_static_member_creation())
                    };
                    let mut disposition = {
                        let method = &methods[index];
                        workspace
                            .generic_signature_dispositions
                            .of(&method.item.identity, method.item.index)
                    };
                    let projected = project_method_signature(
                        &mut methods[index],
                        &mut disposition,
                        &mut enum_constructor_signatures,
                        MethodSignatureMemberInput {
                            member: &read_facts.methods[index],
                            attributes: &attributes,
                            candidate,
                            constructor_candidate: constructor_candidate.as_ref(),
                            same_class: binding,
                            unproved_this_delegate_bci: this_delegate_bci,
                        },
                        MethodSignatureProjectionContext {
                            owner: ClassSignatureOwnerContext {
                                bytes: &read_bytes,
                                pool: &pool,
                                class_internal: &read_facts.this_class.raw().0,
                                class_flags: read_facts.access_flags,
                                class_superclass: read_facts
                                    .super_class
                                    .as_ref()
                                    .map(|name| name.raw().0.as_slice()),
                                class_interfaces: &physical_interfaces_raw,
                                class_scope: generic_header
                                    .as_ref()
                                    .map(|header| header.scope.type_parameters.as_slice())
                                    .unwrap_or(&[]),
                            },
                            physical_fields: &read_facts.fields,
                            class_signature_present,
                            resolved_inner_classes: &assembly_context.resolved_inner_classes,
                            source_target,
                        },
                        budget,
                    );
                    {
                        let method = &methods[index];
                        workspace.generic_signature_dispositions.record(
                            &method.item.identity,
                            method.item.index,
                            disposition,
                        );
                    }
                    match projected {
                        Ok(_) => {}
                        Err(error) => {
                            host.on_raw_stop_error(&error);
                            merge_execution(&mut execution, stop_execution(&error, budget));
                            diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                            ended = true;
                            break;
                        }
                    }
                }
            }
            if generic_projection_inventory_ready && ended {
                for input in &mut generic_call_projection_inputs {
                    if input.index < methods.len() {
                        let method = &mut methods[input.index];
                        if workspace
                            .generic_signature_dispositions
                            .of(&method.item.identity, method.item.index)
                            .is_refused()
                        {
                            continue;
                        }
                        if let Some(state) = input.projection_state.take() {
                            method.install_generic_call_projection_state(
                                state,
                                &mut workspace.generic_signature_dispositions,
                            );
                        }
                    }
                }
                generic_call_projection_inputs.clear();
            }
            if !ended
                && inventory_complete
                && !generic_call_projection_inputs.is_empty()
                && (!class_signature_present || generic_header.is_some())
            {
                let mut pending_inputs = std::mem::take(&mut generic_call_projection_inputs);
                let transaction = (|| -> Result<()> {
                    let class_parameters = if class_signature_present {
                        let shells = read_facts
                            .attributes
                            .iter()
                            .filter(|attribute| attribute.name.raw().0 == b"Signature")
                            .cloned()
                            .collect::<Vec<_>>();
                        if shells.len() == 1 {
                            attribute_facts(&read_bytes, &shells, &pool, budget)?
                                .signature
                                .map(|signature| {
                                    jarde_reader::signature::parse_class_signature(
                                        &signature.0,
                                        budget,
                                    )
                                    .map(|parsed| parsed.type_parameters)
                                })
                                .transpose()?
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        }
                    } else {
                        Vec::new()
                    };
                    project_generic_call_components(
                        host,
                        std::mem::take(&mut pending_inputs),
                        &mut methods,
                        &mut workspace.generic_method_body_proofs,
                        &mut workspace.generic_signature_dispositions,
                        &workspace.generic_return_candidates,
                        &read_facts.methods,
                        &invokes,
                        &field_uses,
                        &member_use_scans,
                        &method_asts,
                        &read_facts.this_class.raw().0,
                        generic_header
                            .as_ref()
                            .map(|header| header.scope.type_parameters.as_slice())
                            .unwrap_or(&[]),
                        &class_parameters,
                        class_signature_present,
                        read_facts.access_flags,
                        read_facts
                            .super_class
                            .as_ref()
                            .map(|name| name.raw().0.as_slice()),
                        &physical_interfaces_raw,
                        &assembly_context.resolved_inner_classes,
                        &read_facts.fields,
                        &read_bytes,
                        &pool,
                        facts,
                        &definition,
                        &mut class_plan,
                        source_target,
                        budget,
                    )
                })();
                if let Err(error) = transaction {
                    for input in &mut pending_inputs {
                        let Some(method) = methods.get_mut(input.index) else {
                            continue;
                        };
                        if workspace
                            .generic_signature_dispositions
                            .of(&method.item.identity, method.item.index)
                            .is_projected()
                            && matches!(method.outcome, ClassSourceOutcome::NoBody)
                            && method.no_body_kind == Some(NoBodyKind::Abstract)
                            && method.declaration.is_some()
                        {
                            continue;
                        }
                        if workspace
                            .generic_signature_dispositions
                            .of(&method.item.identity, method.item.index)
                            .is_refused()
                        {
                            continue;
                        }
                        if let Some(state) = input.projection_state.take() {
                            method.install_generic_call_projection_state(
                                state,
                                &mut workspace.generic_signature_dispositions,
                            );
                        }
                    }
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut execution, stop_execution(&error, budget));
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    ended = true;
                }
            }
            if !ended {
                let published_method_parameters = match same_class_published_method_parameters(
                    &methods,
                    &workspace.generic_signature_dispositions,
                    &read_facts.methods,
                    &field_uses,
                    &read_bytes,
                    &pool,
                    budget,
                ) {
                    Ok(parameters) => parameters,
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        merge_execution(&mut execution, stop_execution(&error, budget));
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                        ended = true;
                        Vec::new()
                    }
                };
                if !ended {
                    for (index, constant) in deferred_fields {
                        let member_name = read_facts.fields[index].name.raw().0.clone();
                        let binding = match prove_same_class_field_binding(
                            &read_facts.this_class.raw().0,
                            &read_facts.fields,
                            index,
                            &facts,
                            budget,
                        ) {
                            Ok(binding) => binding,
                            Err(error) => {
                                host.on_raw_stop_error(&error);
                                merge_execution(&mut execution, stop_execution(&error, budget));
                                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                                ended = true;
                                break;
                            }
                        };
                        let note = match same_class_field_use_note(&facts, &member_name, budget) {
                            Ok(note) => note,
                            Err(error) => {
                                host.on_raw_stop_error(&error);
                                merge_execution(&mut execution, stop_execution(&error, budget));
                                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                                ended = true;
                                break;
                            }
                        };
                        match project_field_signature(
                            &mut fields[index],
                            &read_facts.fields[index],
                            constant.as_ref(),
                            FieldSignatureClassContext {
                                bytes: &read_bytes,
                                pool: &pool,
                                class_internal: &declaration.item.declaration.this_class.raw().0,
                                class_flags: declaration.item.declaration.access_flags,
                                class_scope: generic_header
                                    .as_ref()
                                    .map(|header| header.scope.type_parameters.as_slice())
                                    .unwrap_or(&[]),
                                class_header_projected: generic_header.is_some(),
                                java_release: environment.runtime.profile.java_release,
                            },
                            FieldSignatureSameClassContext {
                                same_class: binding,
                                same_class_note: &note,
                                same_class_field_uses: &field_uses,
                                published_method_parameters: &published_method_parameters,
                            },
                            budget,
                        ) {
                            Ok(_) => {}
                            Err(error) => {
                                host.on_raw_stop_error(&error);
                                merge_execution(&mut execution, stop_execution(&error, budget));
                                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                                ended = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
        let mut enum_switch_proofs = Vec::new();
        let mut array_projection_method_texts: Vec<(u64, String)> = Vec::new();
        let mut array_helper_method_indices: Vec<u64> = Vec::new();
        let mut array_projection_markers = Vec::new();
        let mut array_projection_members: Vec<(u64, Vec<u64>)> = Vec::new();
        let mut array_original_member_texts: Vec<(u64, String)> = Vec::new();
        let mut helper_drafts: Vec<FirstPassHelperDraft> = Vec::new();
        let mut staged_member_emissions: Vec<(
            u64,
            String,
            Vec<String>,
            Vec<ClassSourceBodySegment>,
        )> = Vec::new();
        let enum_projection_complete = structure_complete
            && !ended
            && methods.len() == read_facts.methods.len()
            && read_facts
                .methods
                .iter()
                .zip(&methods)
                .all(|(header, method)| {
                    if !class_source_runs_body(header) {
                        return true;
                    }
                    enum_switch_scanned_members.contains(&method.item.identity)
                        && matches!(
                            &method.outcome,
                            ClassSourceOutcome::Recovered { analysis, .. }
                                if matches!(&analysis.execution, ExecutionReport::Complete { .. })
                        )
                });
        let array_projection_complete = structure_complete
            && !ended
            && methods.len() == read_facts.methods.len()
            && read_facts
                .methods
                .iter()
                .zip(&methods)
                .all(|(header, method)| {
                    if code_shell(header).is_none() {
                        return true;
                    }
                    class_source_runs_body(header)
                        && array_helper_use_runs.iter().any(|scan| {
                            scan.complete && scan.member.as_ref() == Some(&method.item.identity)
                        })
                        && matches!(
                            &method.outcome,
                            ClassSourceOutcome::Recovered { analysis, .. }
                                if matches!(&analysis.execution, ExecutionReport::Complete { .. })
                        )
                });
        host.on_enum_switch_start(
            &methods,
            &enum_switch_candidate_runs,
            &mut enum_switch_field_use_runs,
            budget,
        );
        if let Some((projected_methods, projected_proof_indices)) = stage_enum_switch_method_groups(
            host,
            !config.is_single_class_policy,
            &definition,
            enum_projection_complete,
            &methods,
            &enum_switch_candidate_runs,
            &enum_switch_field_use_runs,
            &mut enum_switch_proofs,
            &mut execution,
            &mut diagnostics,
            class_provenance.as_ref(),
            budget,
        ) {
            for (index, projected) in projected_methods.iter().enumerate() {
                let current = &methods[index];
                if current.text == projected.text && current.markers == projected.markers {
                    continue;
                }
                let proof_indices = projected_proof_indices
                    .iter()
                    .copied()
                    .filter(|proof_index| {
                        enum_switch_proofs[*proof_index].member == projected.item.identity
                    })
                    .collect::<Vec<_>>();
                let mut sites = Vec::new();
                let mut origins = vec![method_signature_origin(&projected.item.identity)];
                for proof_index in &proof_indices {
                    let proof = &enum_switch_proofs[*proof_index];
                    for bci in [proof.switch_bci, proof.read_bci] {
                        sites.push(UseSite::MethodPoint {
                            caller: projected.item.identity.clone(),
                            bci,
                            disposition: UseDisposition::Rewritten,
                        });
                        origins.push(method_bci_origin(&projected.item.identity, bci));
                    }
                    for entry in &proof.entries {
                        for bci in [
                            entry.store_bci,
                            entry.table_read_bci,
                            entry.handler_bci,
                            entry.ordinal_bci,
                        ] {
                            sites.push(UseSite::MethodPoint {
                                caller: projected.item.identity.clone(),
                                bci,
                                disposition: UseDisposition::Rewritten,
                            });
                            origins.push(method_bci_origin(&projected.item.identity, bci));
                        }
                    }
                }
                let candidate = member_slots_plan(
                    ProjectionKind::EnumSwitch,
                    Declaration::Method {
                        id: projected.item.identity.clone(),
                        index: projected.item.index,
                    },
                    RelatedUses::Closed {
                        scope: UseScope::CurrentClass(definition.clone()),
                        sites,
                    },
                    Vec::new(),
                    vec![Edit::Write {
                        slot: Slot::MethodBody {
                            id: projected.item.identity.clone(),
                            index: projected.item.index,
                        },
                        payload: (),
                        compose: None,
                        origins,
                    }],
                    true,
                );
                if commit_first_pass(
                    &mut class_plan,
                    FirstPassBoundary::EnumSwitch,
                    &definition,
                    candidate,
                    host,
                ) {
                    methods[index] = projected.clone();
                    for proof_index in proof_indices {
                        enum_switch_proofs[proof_index].projected = true;
                    }
                }
            }
        }
        if enum_switch_proofs
            .iter()
            .any(|proof| proof.projected && proof.helper.is_some())
        {
            workspace.enum_switch_table_sites = enum_switch_candidate_runs
                .iter()
                .filter_map(|candidate| {
                    candidate.member.as_ref().map(|member| EnumSwitchTableSite {
                        member: member.clone(),
                        switch_bci: candidate.switch_bci,
                        read_bci: candidate.read_bci,
                        table_owner: candidate.table.owner.clone(),
                        table_name: candidate.table.name.clone(),
                        table_bci: candidate.table.bci,
                    })
                })
                .collect();
        }
        let mut same_class_member_uses = SameClassMemberUses::Unknown;
        let mut closed_jar_references: Option<CachedClosedJarReferences> = None;
        let selected_closed_jar = selected_scope_is_closed_jar(host.snapshot_count(), &environment);
        ended |= ends_the_request(&execution);
        let mut staged_helper_drafts = Vec::new();
        if array_projection_complete && !ended {
            let mut helper_out = HelperProjectionOutput {
                array_projection_method_texts: &mut array_projection_method_texts,
                array_original_member_texts: &mut array_original_member_texts,
                array_helper_method_indices: &mut array_helper_method_indices,
                array_projection_markers: &mut array_projection_markers,
                array_projection_members: &mut array_projection_members,
                staged_member_emissions: &mut staged_member_emissions,
                helper_drafts: &mut staged_helper_drafts,
                same_class_member_uses: &mut same_class_member_uses,
                closed_jar_references: &mut closed_jar_references,
                execution: &mut execution,
                diagnostics: &mut diagnostics,
            };
            stage_array_constructor_projections(
                HelperProjectionInput {
                    definition: &definition,
                    class_facts: &read_facts,
                    methods: &methods,
                    accumulated_candidates: &accumulated_candidates,
                    array_helper_use_runs: &array_helper_use_runs,
                    member_use_scans: &member_use_scans,
                    selected_scope_is_closed_jar: selected_closed_jar,
                    class_provenance: class_provenance.clone(),
                },
                &enum_switch_proofs,
                &bridge_candidate_runs,
                &mut helper_out,
                |existing, capture_bootstrap, budget| {
                    collect_same_class_member_uses(
                        class_port.as_mut(),
                        SameClassMemberUseQuery {
                            loader: &environment.runtime.load_domain.loader,
                            stages: &config.stages,
                            definition: &definition,
                            methods: &read_facts.methods,
                            existing,
                            capture_bootstrap,
                        },
                        class_provenance.clone(),
                        budget,
                    )
                },
                |budget| {
                    let field_descriptors: Vec<&[u8]> = read_facts
                        .fields
                        .iter()
                        .map(|field| field.descriptor.raw().0.as_slice())
                        .collect();
                    let method_descriptors: Vec<&[u8]> = read_facts
                        .methods
                        .iter()
                        .map(|method| method.descriptor.raw().0.as_slice())
                        .collect();
                    closed_jar_reference_check(
                        host,
                        &read_bytes,
                        &field_descriptors,
                        &method_descriptors,
                        class_provenance.clone(),
                        budget,
                    )
                },
                budget,
            );
        }
        ended |= ends_the_request(&execution);
        if array_projection_complete && !ended {
            let mut helper_out = HelperProjectionOutput {
                array_projection_method_texts: &mut array_projection_method_texts,
                array_original_member_texts: &mut array_original_member_texts,
                array_helper_method_indices: &mut array_helper_method_indices,
                array_projection_markers: &mut array_projection_markers,
                array_projection_members: &mut array_projection_members,
                staged_member_emissions: &mut staged_member_emissions,
                helper_drafts: &mut staged_helper_drafts,
                same_class_member_uses: &mut same_class_member_uses,
                closed_jar_references: &mut closed_jar_references,
                execution: &mut execution,
                diagnostics: &mut diagnostics,
            };
            stage_lambda_companion_projections(
                HelperProjectionInput {
                    definition: &definition,
                    class_facts: &read_facts,
                    methods: &methods,
                    accumulated_candidates: &accumulated_candidates,
                    array_helper_use_runs: &array_helper_use_runs,
                    member_use_scans: &member_use_scans,
                    selected_scope_is_closed_jar: selected_closed_jar,
                    class_provenance: class_provenance.clone(),
                },
                &method_asts,
                source_target,
                &mut helper_out,
                |existing, capture_bootstrap, budget| {
                    collect_same_class_member_uses(
                        class_port.as_mut(),
                        SameClassMemberUseQuery {
                            loader: &environment.runtime.load_domain.loader,
                            stages: &config.stages,
                            definition: &definition,
                            methods: &read_facts.methods,
                            existing,
                            capture_bootstrap,
                        },
                        class_provenance.clone(),
                        budget,
                    )
                },
                |budget| {
                    let field_descriptors: Vec<&[u8]> = read_facts
                        .fields
                        .iter()
                        .map(|field| field.descriptor.raw().0.as_slice())
                        .collect();
                    let method_descriptors: Vec<&[u8]> = read_facts
                        .methods
                        .iter()
                        .map(|method| method.descriptor.raw().0.as_slice())
                        .collect();
                    closed_jar_reference_check(
                        host,
                        &read_bytes,
                        &field_descriptors,
                        &method_descriptors,
                        class_provenance.clone(),
                        budget,
                    )
                },
                budget,
            );
        }
        for draft in staged_helper_drafts {
            helper_drafts.push(FirstPassHelperDraft {
                boundary: match draft.kind {
                    HelperDraftKind::ArrayConstructorHelper => {
                        FirstPassBoundary::ArrayConstructorHelper
                    }
                    HelperDraftKind::LambdaCompanion => FirstPassBoundary::LambdaCompanion,
                },
                helper_indices: draft.helper_indices,
                _member_indices: draft.member_indices,
                candidate: draft.candidate,
            });
        }
        let (mut bridge_proofs, staged_bridge_commits) = {
            let mut census_port = host.open_census_port();
            let mut bridge_env = DriverBridgeAdmissionEnv {
                host,
                facts: &read_facts,
                definition: &definition,
                stages: &config.stages,
                class_port: class_port.as_mut(),
                class_provenance: class_provenance.clone(),
                walk_cache: std::collections::BTreeMap::new(),
                _marker: PhantomData,
            };
            evaluate_and_stage_class_source_bridges(
                BridgeEvaluationInput {
                    class_bytes: &read_bytes,
                    class_facts: &read_facts,
                    definition: &definition,
                    bridge_candidate_runs: &bridge_candidate_runs,
                    methods: &methods,
                    environment: &environment,
                    is_single_class_policy: config.is_single_class_policy,
                    has_generic_header: generic_header.is_some(),
                    header_interface_arguments: &header_interface_arguments,
                    selected_scope_is_closed_jar: selected_closed_jar,
                    member_use_scans: &member_use_scans,
                    class_provenance: class_provenance.clone(),
                },
                &mut same_class_member_uses,
                &mut bridge_env,
                &mut census_port,
                &mut execution,
                &mut diagnostics,
                budget,
            )
        };
        drop(header_interface_arguments);
        for staged in staged_bridge_commits {
            if !commit_first_pass(
                &mut class_plan,
                FirstPassBoundary::Bridge,
                &definition,
                staged.candidate,
                host,
            ) {
                continue;
            }
            methods[staged.method_index].project_bridge(staged.marker);
            if let Some(proof) = bridge_proofs.iter_mut().find(|proof| {
                proof.admitted && proof.member == methods[staged.method_index].item.identity
            }) {
                proof.projected = true;
            }
        }
        if let Some(stop) = &read_facts.stopped_at {
            merge_execution(&mut execution, member_stop_execution(stop, budget));
        }
        ended |= ends_the_request(&execution);
        let initializer_scope = read_facts.access_flags & (ACC_ANNOTATION | 0x4000 | 0x8000) == 0;
        let mut initializer_proof = if initializer_scope && !ended {
            match prove_static_initializer_group(
                StaticInitializerGroupInput {
                    declaration: &declaration,
                    field_headers: &read_facts.fields,
                    field_count: read_facts.field_count,
                    fields_complete: read_facts.stopped_at.is_none(),
                    source_fields: &fields,
                    constant_value_spellable: &constant_value_spellable,
                    method_headers: &read_facts.methods,
                    method_count: read_facts.method_count,
                    methods_complete: read_facts.stopped_at.is_none(),
                    source_methods: &methods,
                    initializer_candidates: &initializer_candidate_runs,
                },
                budget,
            ) {
                Ok(proof) => proof,
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    let stop = stop_execution(&error, budget);
                    merge_execution(&mut execution, stop);
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    ClassSourceInitializerProof::Refused {
                        reason: format!("initializer proof stopped: {error}"),
                    }
                }
            }
        } else if initializer_scope {
            ClassSourceInitializerProof::Refused {
                reason: "initializer proof was not attempted after a global request stop"
                    .to_owned(),
            }
        } else {
            ClassSourceInitializerProof::NotApplicable
        };
        let field_declarations_before = fields
            .iter()
            .map(|field| field.declaration.clone())
            .collect::<Vec<_>>();
        let initializer_field_order = match project_static_initializer_group(
            &initializer_proof,
            source_names,
            &mut fields,
            &methods,
            &initializer_candidate_runs,
            budget,
        ) {
            Ok(order) => order.and_then(|order| {
                if !commit_static_initializer(
                    &mut class_plan,
                    StaticInitializerCommit {
                        definition: &definition,
                        proof: &initializer_proof,
                        fields: &fields,
                        methods: &methods,
                        declarations_before: &field_declarations_before,
                        order: &order,
                    },
                    host,
                ) {
                    for (field, declaration) in fields.iter_mut().zip(field_declarations_before) {
                        field.declaration = declaration;
                    }
                    initializer_proof = ClassSourceInitializerProof::Refused {
                        reason: "static initializer projection conflicted with an earlier claim"
                            .to_owned(),
                    };
                    None
                } else {
                    Some(order)
                }
            }),
            Err(InitializerProjectionFailure::Refused(reason)) => {
                initializer_proof = ClassSourceInitializerProof::Refused { reason };
                None
            }
            Err(InitializerProjectionFailure::Stopped(stop)) => {
                let (stop, diagnostic) =
                    initializer_projection_stop(&stop, budget, class_provenance.clone());
                merge_execution(&mut execution, stop);
                diagnostics.push(diagnostic);
                None
            }
            Err(InitializerProjectionFailure::Error(error)) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                None
            }
        };
        if capture_instance_array_ctor_asts
            && !ended
            && matches!(&execution, ExecutionReport::Complete { .. })
        {
            if let Err(error) = budget.charge(
                CountedBudgetDimension::IrItems,
                u64::try_from(staged_member_emissions.len()).unwrap_or(u64::MAX),
            ) {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                ended = true;
            }
            let mut already_staged_members = Vec::with_capacity(staged_member_emissions.len());
            for (member, _, _, _) in &staged_member_emissions {
                if let Err(error) = budget.charge(CountedBudgetDimension::AnalysisSteps, 1) {
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut execution, stop_execution(&error, budget));
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    ended = true;
                    break;
                }
                already_staged_members.push(*member);
            }
            if !ended {
                let field_declarations_before = fields
                    .iter()
                    .map(|field| field.declaration.clone())
                    .collect::<Vec<_>>();
                let staged_text_len = array_projection_method_texts.len();
                match project_instance_array_initializer_group(
                    InstanceArrayInitializerInput {
                        declaration: &declaration,
                        headers: &read_facts.methods,
                        methods: &methods,
                        asts: &method_asts,
                        field_headers: &read_facts.fields,
                        field_order: initializer_field_order.as_deref(),
                        already_staged_members: &already_staged_members,
                    },
                    &mut fields,
                    &mut array_projection_method_texts,
                    budget,
                ) {
                    Ok(()) => {
                        if !commit_instance_array_initializer(
                            &mut class_plan,
                            &definition,
                            &fields,
                            &methods,
                            &field_declarations_before,
                            &array_projection_method_texts[staged_text_len..],
                            host,
                        ) {
                            for (field, declaration) in
                                fields.iter_mut().zip(field_declarations_before)
                            {
                                field.declaration = declaration;
                            }
                            array_projection_method_texts.truncate(staged_text_len);
                        }
                    }
                    Err(InitializerProjectionFailure::Refused(_)) => {}
                    Err(InitializerProjectionFailure::Stopped(stop)) => {
                        let (stop, diagnostic) =
                            initializer_projection_stop(&stop, budget, class_provenance.clone());
                        merge_execution(&mut execution, stop);
                        diagnostics.push(diagnostic);
                    }
                    Err(InitializerProjectionFailure::Error(error)) => {
                        host.on_raw_stop_error(&error);
                        merge_execution(&mut execution, stop_execution(&error, budget));
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    }
                }
            }
        }
        let mut enum_constant_proof: ClassSourceEnumConstantProof =
            if read_facts.stopped_at.is_some()
                || !matches!(&execution, ExecutionReport::Complete { .. })
            {
                ClassSourceEnumConstantProof::Stopped {
                    reason: "the class-source member run stopped before the complete enum proof"
                        .to_owned(),
                }
            } else {
                let enum_fields = enum_field_views(&fields);
                let enum_methods = enum_method_views(&methods);
                match prove_group(
                    EnumClassDeclarationView {
                        definition: &declaration.item.definition,
                        access_flags: declaration.item.declaration.access_flags,
                        this_class: declaration.item.declaration.this_class.raw().0.as_slice(),
                        super_class: declaration
                            .item
                            .declaration
                            .super_class
                            .as_ref()
                            .map(|name| name.raw().0.as_slice()),
                    },
                    prepared.as_ref().map_or((0, 0), |prepared| {
                        (
                            prepared.class_facts().major_version,
                            prepared.class_facts().minor_version,
                        )
                    }),
                    &read_facts.fields,
                    read_facts.field_count,
                    read_facts.stopped_at.is_none(),
                    &enum_fields,
                    &read_facts.methods,
                    read_facts.method_count,
                    read_facts.stopped_at.is_none(),
                    &enum_methods,
                    &enum_constructor_signatures,
                    &enum_code_candidates,
                    &initializer_candidate_runs,
                    &enum_constructor_candidate_runs,
                    budget,
                ) {
                    Ok(proof) => proof,
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        let stop = stop_execution(&error, budget);
                        merge_execution(&mut execution, stop);
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                        ClassSourceEnumConstantProof::Stopped {
                            reason: format!("enum constant proof stopped: {error}"),
                        }
                    }
                }
            };
        if let ClassSourceEnumConstantProof::Proved(ProvedEnumConstantGroup::Ordinary(group)) =
            &enum_constant_proof
        {
            let clinit_index = usize::try_from(group.initializer_method_index).ok();
            let clinit = clinit_index.and_then(|index| methods.get(index));
            let certification = match clinit {
                Some(clinit) => certify_enum_int_static_fields(
                    host,
                    EnumIntStaticFieldsTarget {
                        enum_owner: &read_facts.this_class.raw().0,
                        enum_bytes: &read_bytes,
                        enum_attributes: &read_facts.attributes,
                        enum_pool: &pool,
                        constants: &group.constants,
                    },
                    &clinit.item.identity,
                    &mut execution,
                    budget,
                ),
                None => Ok(Some(
                    "the proved enum initializer has no same-run physical method identity"
                        .to_owned(),
                )),
            };
            match certification {
                Ok(None) => {}
                Ok(Some(reason)) => {
                    enum_constant_proof = if matches!(&execution, ExecutionReport::Complete { .. })
                    {
                        ClassSourceEnumConstantProof::Refused { reason }
                    } else {
                        ClassSourceEnumConstantProof::Stopped { reason }
                    };
                }
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    let stop = stop_execution(&error, budget);
                    merge_execution(&mut execution, stop);
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    enum_constant_proof = ClassSourceEnumConstantProof::Stopped {
                        reason: format!("enum int field certification stopped: {error}"),
                    };
                }
            }
        }
        let (mut enum_constant_body_relations, verified_enum_permitted_subclasses) =
            if capture_enum_group_code
                && matches!(
                    &enum_constant_proof,
                    ClassSourceEnumConstantProof::Refused { .. }
                )
                && structure_complete
                && matches!(&execution, ExecutionReport::Complete { .. })
            {
                let enum_interfaces = read_facts
                    .interfaces
                    .iter()
                    .map(|name| name.raw().0.clone())
                    .collect::<Vec<_>>();
                match resolve_enum_constant_body_relations(
                    host,
                    &definition,
                    &read_bytes,
                    &read_facts.attributes,
                    &assembly_context,
                    &pool,
                    &read_facts.this_class.raw().0,
                    read_facts.access_flags,
                    &enum_interfaces,
                    &read_facts.fields,
                    &fields,
                    &read_facts.methods,
                    &enum_code_candidates,
                    &anonymous_allocation_scans,
                    &mut execution,
                    budget,
                ) {
                    Ok((mut relations, verified_permitted)) => {
                        match census_enum_constant_body_uses(
                            host,
                            &definition,
                            &read_facts.methods,
                            &mut relations,
                            &mut execution,
                            budget,
                        ) {
                            Ok(()) => {
                                if relations.iter().any(|relation| {
                                    relation.use_census.scans.iter().any(|scan| {
                                        !matches!(&scan.execution, ExecutionReport::Complete { .. })
                                    })
                                }) {
                                    for relation in &mut relations {
                                        relation.use_census.exclusive = false;
                                        relation.use_census.refusal =
                                            Some("the group owner census stopped".to_owned());
                                    }
                                    enum_constant_proof = ClassSourceEnumConstantProof::Stopped {
                                        reason: "enum constant subclass use census stopped"
                                            .to_owned(),
                                    };
                                }
                                (relations, verified_permitted)
                            }
                            Err(error) => {
                                for relation in &mut relations {
                                    relation.use_census.exclusive = false;
                                    relation.use_census.refusal =
                                        Some("the group owner census stopped".to_owned());
                                }
                                host.on_raw_stop_error(&error);
                                let stop = stop_execution(&error, budget);
                                merge_execution(&mut execution, stop);
                                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                                enum_constant_proof = ClassSourceEnumConstantProof::Stopped {
                                    reason: format!(
                                        "enum constant subclass use census stopped: {error}"
                                    ),
                                };
                                (relations, None)
                            }
                        }
                    }
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        let stop = stop_execution(&error, budget);
                        merge_execution(&mut execution, stop);
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                        enum_constant_proof = ClassSourceEnumConstantProof::Stopped {
                            reason: format!("enum constant subclass relation stopped: {error}"),
                        };
                        (Vec::new(), None)
                    }
                }
            } else {
                (Vec::new(), None)
            };
        if matches!(
            &enum_constant_proof,
            ClassSourceEnumConstantProof::Refused { .. }
        ) {
            for relation in &mut enum_constant_body_relations {
                if !relation.use_census.exclusive || relation.constructor_bridge.is_err() {
                    continue;
                }
                match prove_enum_constant_child_body(
                    host,
                    config,
                    relation,
                    &read_facts.methods,
                    evidence,
                    budget,
                ) {
                    Ok((proof, child_execution)) => {
                        merge_execution(&mut execution, child_execution);
                        relation.body_proof = Some(proof.map(Arc::from));
                    }
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        let stop = stop_execution(&error, budget);
                        merge_execution(&mut execution, stop);
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                        enum_constant_proof = ClassSourceEnumConstantProof::Stopped {
                            reason: format!("enum constant subclass body proof stopped: {error}"),
                        };
                        break;
                    }
                }
                if !matches!(&execution, ExecutionReport::Complete { .. }) {
                    enum_constant_proof = ClassSourceEnumConstantProof::Stopped {
                        reason: "enum constant subclass body recovery stopped".to_owned(),
                    };
                    break;
                }
            }
        }
        if matches!(
            &enum_constant_proof,
            ClassSourceEnumConstantProof::Refused { .. }
        ) && !enum_constant_body_relations.is_empty()
            && matches!(&execution, ExecutionReport::Complete { .. })
        {
            enum_constant_proof = match prove_enum_constant_body_group(
                EnumConstantBodyGroupInput {
                    declaration: &declaration,
                    source_fields: &fields,
                    source_methods: &methods,
                    constructor_signatures: &enum_constructor_signatures,
                    codes: &enum_code_candidates,
                    initializers: &initializer_candidate_runs,
                    relations: &enum_constant_body_relations,
                },
                budget,
            ) {
                Ok(Ok(group)) => {
                    ClassSourceEnumConstantProof::Proved(ProvedEnumConstantGroup::Body(group))
                }
                Ok(Err(reason)) => ClassSourceEnumConstantProof::Refused { reason },
                Err(error) => {
                    host.on_raw_stop_error(&error);
                    let stop = stop_execution(&error, budget);
                    merge_execution(&mut execution, stop);
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    ClassSourceEnumConstantProof::Stopped {
                        reason: format!("enum constant body group proof stopped: {error}"),
                    }
                }
            };
        }
        let mut enum_projection =
            if let ClassSourceEnumConstantProof::Proved(ProvedEnumConstantGroup::Ordinary(group)) =
                &enum_constant_proof
            {
                match project_ordinary_enum_source(
                    OrdinaryEnumProjectionInput {
                        group,
                        declaration: &declaration,
                        field_headers: &read_facts.fields,
                        fields: &fields,
                        method_headers: &read_facts.methods,
                        methods: &methods,
                        constructor_signatures: &enum_constructor_signatures,
                        code_candidates: &enum_code_candidates,
                        initializer_candidates: &initializer_candidate_runs,
                        source_names,
                        class_provenance: class_provenance.clone(),
                    },
                    &mut execution,
                    &mut diagnostics,
                    budget,
                ) {
                    OrdinaryEnumProjectionOutcome::Projected(projection) => projection,
                    OrdinaryEnumProjectionOutcome::Stopped { reason } => {
                        enum_constant_proof = ClassSourceEnumConstantProof::Stopped { reason };
                        None
                    }
                }
            } else {
                None
            };
        let mut enum_body_initializer_index = None;
        if let ClassSourceEnumConstantProof::Proved(ProvedEnumConstantGroup::Body(group)) =
            &enum_constant_proof
        {
            match enum_constant_body_relations
                .first()
                .map(|relation| &relation.group_shape)
            {
                Some(shape) => match prepare_enum_constant_body_source_projection(
                    &declaration,
                    &fields,
                    &methods,
                    &enum_constructor_signatures,
                    group,
                    shape,
                    budget,
                ) {
                    Ok(Some(projection)) => {
                        enum_body_initializer_index = shape
                            .implicit_members
                            .get(1)
                            .map(|member| member.table_index);
                        enum_projection = Some(projection);
                    }
                    Ok(None) => {
                        enum_constant_proof = ClassSourceEnumConstantProof::Refused {
                            reason: "a proved enum child body could not be emitted as source"
                                .to_owned(),
                        };
                    }
                    Err(error) => {
                        host.on_raw_stop_error(&error);
                        let stop = stop_execution(&error, budget);
                        merge_execution(&mut execution, stop);
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                        enum_constant_proof = ClassSourceEnumConstantProof::Stopped {
                            reason: format!("enum child body emission stopped: {error}"),
                        };
                    }
                },
                None => {
                    enum_constant_proof = ClassSourceEnumConstantProof::Refused {
                        reason: "a proved enum body group has no selected relation".to_owned(),
                    };
                }
            }
        }
        if let Some(projection) = enum_projection.as_ref()
            && !commit_enum_constants(
                &mut class_plan,
                &definition,
                &fields,
                &methods,
                projection,
                host,
            )
        {
            enum_projection = None;
            enum_constant_proof = ClassSourceEnumConstantProof::Refused {
                reason: "enum constant projection conflicted with an earlier claim".to_owned(),
            };
        }
        let enum_permitted_subclasses_covered = read_facts.access_flags & 0x4000 != 0
            && enum_projection.as_ref().is_some_and(|projection| {
                verified_enum_permitted_subclasses
                    .as_ref()
                    .is_some_and(|permitted| {
                        !permitted.is_empty()
                            && permitted.iter().all(|permitted_owner| {
                                enum_constant_body_relations.iter().any(|relation| {
                                    relation.subclass_owner == *permitted_owner
                                        && projection.folded_subclasses.contains(&relation.subclass)
                                })
                            })
                    })
            });
        if is_root {
            host.on_enum_body_relation_observation(
                &definition,
                enum_constant_body_relations,
                &enum_constant_proof,
                &enum_constructor_signatures,
            );
        }
        workspace.nested_enum_group = match enum_constant_proof {
            ClassSourceEnumConstantProof::Proved(ProvedEnumConstantGroup::Ordinary(group)) => Some(
                PreparedNestedEnumGroup::Ordinary(PreparedOrdinaryEnumGroup {
                    group,
                    constructor_signatures: enum_constructor_signatures,
                }),
            ),
            ClassSourceEnumConstantProof::Proved(ProvedEnumConstantGroup::Body(group)) => {
                match (enum_projection.as_ref(), enum_body_initializer_index) {
                    (Some(projection), Some(initializer_method_index)) => {
                        let constant_field_indices = group
                            .constants
                            .iter()
                            .map(|constant| constant.field_index)
                            .collect();
                        let subclasses = group
                            .constants
                            .iter()
                            .filter_map(|constant| constant.subclass.clone())
                            .collect();
                        Some(PreparedNestedEnumGroup::Body(PreparedBodyEnumGroup {
                            projection: projection.clone(),
                            constant_field_indices,
                            initializer_method_index,
                            subclasses,
                        }))
                    }
                    _ => None,
                }
            }
            _ => None,
        };

        let mut invalid_array_helpers: BTreeSet<u64> = array_projection_members
            .iter()
            .filter_map(|(helper_index, member_indices)| {
                let changed = member_indices.iter().any(|member_index| {
                    let originals = array_original_member_texts
                        .iter()
                        .filter(|(index, _)| index == member_index)
                        .collect::<Vec<_>>();
                    let current = methods
                        .iter()
                        .filter(|method| method.item.index == *member_index)
                        .collect::<Vec<_>>();
                    match (originals.as_slice(), current.as_slice()) {
                        ([(_, original)], [method]) => method.text != *original,
                        _ => true,
                    }
                });
                changed.then_some(*helper_index)
            })
            .collect();
        for draft in &helper_drafts {
            if draft
                .helper_indices
                .iter()
                .any(|index| invalid_array_helpers.contains(index))
            {
                invalid_array_helpers.extend(draft.helper_indices.iter().copied());
            }
        }
        for draft in &helper_drafts {
            if draft
                .helper_indices
                .iter()
                .any(|index| invalid_array_helpers.contains(index))
            {
                continue;
            }
            if !commit_first_pass(
                &mut class_plan,
                draft.boundary,
                &definition,
                draft.candidate.clone(),
                host,
            ) {
                invalid_array_helpers.extend(draft.helper_indices.iter().copied());
            }
        }
        if !invalid_array_helpers.is_empty() {
            let rejected_members: BTreeSet<u64> = array_projection_members
                .iter()
                .filter(|(helper_index, _)| invalid_array_helpers.contains(helper_index))
                .flat_map(|(_, members)| members.iter().copied())
                .collect();
            array_helper_method_indices.retain(|index| !invalid_array_helpers.contains(index));
            array_projection_markers = array_helper_method_indices
                .iter()
                .filter_map(|index| {
                    array_projection_members
                        .iter()
                        .position(|(helper_index, _)| helper_index == index)
                        .and_then(|position| array_projection_markers.get(position).cloned())
                })
                .collect();
            array_projection_method_texts.retain(|(index, _)| !rejected_members.contains(index));
            staged_member_emissions.retain(|(member, _, _, _)| !rejected_members.contains(member));
            array_projection_members
                .retain(|(helper_index, _)| !invalid_array_helpers.contains(helper_index));
        }
        ended |= ends_the_request(&execution);
        let mut hidden_assert_fields: Vec<u64> = Vec::new();
        if !ended {
            let assert_asts: Vec<(PhysicalMethodId, ClassSourceMethodAst)> = method_asts
                .iter()
                .map(|(member, ast, _, _)| (member.clone(), ast.clone()))
                .collect();
            let anonymous_candidate = assert_asts.iter().any(|(_, ast)| {
                class_source_anonymous_return_site(ast).is_some_and(|(_, target, _, _)| {
                    let target_internal = JvmBytes::from_unicode(&target.replace('.', "/"));
                    has_anonymous_inner_class_row(&assembly_context, &target_internal.0)
                })
            });
            let prior_staged_texts = array_projection_method_texts.clone();
            let method_texts_before = methods
                .iter()
                .map(|method| method.text.clone())
                .collect::<Vec<_>>();
            let staged_text_len = array_projection_method_texts.len();
            let staged_emission_len = staged_member_emissions.len();
            let omitted_len = array_helper_method_indices.len();
            host.on_assert_boundary(&methods, budget);
            match project_class_source_assert_statements(
                read_facts.access_flags,
                &read_facts.this_class.raw().0,
                &fields,
                &mut methods,
                &assert_asts,
                &enum_switch_field_use_runs,
                &assembly_context,
                initializer_field_order.as_deref(),
                enum_projection.is_some(),
                anonymous_candidate,
                integer_constant_candidates,
                &prior_staged_texts,
                structure_complete,
                &execution,
                &mut array_projection_method_texts,
                &mut staged_member_emissions,
                &mut array_helper_method_indices,
                budget,
            ) {
                Ok(Some(assert_projection)) => {
                    if commit_assert_statements(
                        &mut class_plan,
                        AssertStatementsCommit {
                            definition: &definition,
                            fields: &fields,
                            methods: &methods,
                            texts_before: &method_texts_before,
                            field_uses: &enum_switch_field_use_runs,
                            omitted_methods: &array_helper_method_indices[omitted_len..],
                            field_index: assert_projection.field_index,
                        },
                        host,
                    ) {
                        hidden_assert_fields.push(assert_projection.field_index);
                    } else {
                        for (method, text) in methods.iter_mut().zip(method_texts_before) {
                            method.text = text;
                        }
                        array_projection_method_texts.truncate(staged_text_len);
                        staged_member_emissions.truncate(staged_emission_len);
                        array_helper_method_indices.truncate(omitted_len);
                    }
                }
                Ok(None) => {}
                Err(InitializerProjectionFailure::Refused(_)) => {}
                Err(InitializerProjectionFailure::Stopped(stop)) => {
                    let (stop, diagnostic) =
                        initializer_projection_stop(&stop, budget, class_provenance.clone());
                    merge_execution(&mut execution, stop);
                    diagnostics.push(diagnostic);
                }
                Err(InitializerProjectionFailure::Error(error)) => {
                    host.on_raw_stop_error(&error);
                    merge_execution(&mut execution, stop_execution(&error, budget));
                    diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                }
            }
        }
        if structure_complete
            && !ended
            && !ends_the_request(&execution)
            && methods.len() == read_facts.methods.len()
        {
            let (header_candidate, field_candidates) = if !declared_method_asts.is_empty()
                && let Some(port) = class_port.as_mut()
            {
                match stage_declared_class_types(
                    DeclaredClassTypesInput {
                        class_facts: &read_facts,
                        class_bytes: &read_bytes,
                        definition: &definition,
                        declaration: &declaration,
                        admitted_header: generic_header.as_ref(),
                        nesting: &assembly_context,
                        fields: &fields,
                        pool: &pool,
                    },
                    port,
                    &mut execution,
                    budget,
                ) {
                    Ok(candidates) => candidates,
                    Err(stopped) => {
                        host.on_dependency_stop_consumed(budget, &stopped);
                        let (stop, notes) =
                            stopped.into_execution(budget, class_provenance.clone());
                        merge_execution(&mut execution, stop);
                        diagnostics.extend(notes);
                        (None, Vec::new())
                    }
                }
            } else {
                (None, Vec::new())
            };
            if !ends_the_request(&execution)
                && let Err(error) = project_declared_method_bodies(
                    &mut class_plan,
                    DeclaredBodiesClassInput {
                        definition: &definition,
                        class: &read_facts,
                        scans: &member_use_scans,
                        proved_direct_super_inits: &proved_direct_super_inits_by_method,
                        class_signature_present,
                        bytes: &read_bytes,
                        pool: &pool,
                        source_target,
                    },
                    DeclaredBodiesCandidates {
                        header_candidate,
                        field_candidates,
                        candidates: declared_method_asts,
                    },
                    DeclaredBodiesMutState {
                        class_declaration: &mut declaration,
                        class_generic_header: &mut generic_header,
                        methods: &mut methods,
                        body_proofs: &mut workspace.generic_method_body_proofs,
                        dispositions: &mut workspace.generic_signature_dispositions,
                        fields: &mut fields,
                        staged_texts: &mut array_projection_method_texts,
                        staged_emissions: &mut staged_member_emissions,
                    },
                    host,
                    budget,
                )
            {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
            }
        }
        (
            bridge_proofs,
            enum_switch_proofs,
            initializer_proof,
            enum_projection,
            enum_permitted_subclasses_covered,
            initializer_field_order,
            hidden_assert_fields,
            array_helper_method_indices,
            array_projection_markers,
            array_projection_method_texts,
            staged_member_emissions,
        )
    };

    let member_texts: Vec<ClassSourceProjectedMemberText> = array_projection_method_texts
        .into_iter()
        .map(|(member, text)| ClassSourceProjectedMemberText {
            member,
            text,
            emission: staged_member_emissions
                .iter()
                .find(|(emitted_member, _, _, _)| emitted_member == &member)
                .map(
                    |(_, body, extra_markers, segments)| ClassSourceProjectedMemberEmission {
                        body: body.clone(),
                        extra_markers: extra_markers.clone(),
                        segments: segments.clone(),
                    },
                ),
        })
        .collect();

    let mut sealed_header: Option<String> = None;
    let permitted_subclasses_declared = !enum_permitted_subclasses_covered
        && read_facts
            .attributes
            .iter()
            .any(|shell| shell.name.raw().0 == b"PermittedSubclasses");
    let target_refused = permitted_subclasses_declared
        && !ends_the_request(&execution)
        && source_unit_target_refusal(
            SourceUnitTargetHeader {
                source_target,
                class_name: &declaration.item.declaration.this_class,
                class_flags: declaration.item.declaration.access_flags,
            },
            &fields,
            &methods,
            |method| {
                (
                    method.item.access_flags,
                    matches!(method.item.body, MemberBodyEvidence::CodeAttribute { .. }),
                )
            },
            |field| !field.type_annotations.attributes.is_empty(),
            |method| !method.type_annotations.attributes.is_empty(),
        )
        .is_some();
    if permitted_subclasses_declared && !ends_the_request(&execution) && !target_refused {
        let release = source_target.java_release();
        let refusal = if release < 17 {
            Some((
                "source_target_refused",
                format!(
                    "a sealed class declaration needs a Java 17 source target; this request targets Java {release}."
                ),
            ))
        } else if !structure_complete {
            Some((
                "sealed_projection_refused",
                "the class structure did not read completely, so no sealed proof ran".to_owned(),
            ))
        } else if !selected_scope_is_closed_jar(host.snapshot_count(), &environment) {
            Some((
                "sealed_projection_refused",
                "a sealed class is proved only inside one plain closed JAR".to_owned(),
            ))
        } else {
            None
        };
        match (refusal, &bodies) {
            (Some((code, message)), _) => {
                record_refused(&mut diagnostics, &definition, code, message)
            }
            (None, ClassBodies::Refused(_) | ClassBodies::NotNeeded) => record_refused(
                &mut diagnostics,
                &definition,
                "sealed_projection_refused",
                "the member bodies were not read, so the sealed base cannot be proved".to_owned(),
            ),
            (None, ClassBodies::Prepared(prepared)) => {
                match prove_sealed_base_and_children(host, &definition, prepared, budget) {
                    Err(stop) => {
                        let (stop_execution, diagnostic) =
                            initializer_projection_stop(&stop, budget, class_provenance.clone());
                        merge_execution(&mut execution, stop_execution);
                        diagnostics.push(diagnostic);
                    }
                    Ok(SealedSource::Refused(code, message)) => {
                        record_refused(&mut diagnostics, &definition, code, message)
                    }
                    Ok(SealedSource::Stopped(execution_stop, demand_diagnostics)) => {
                        merge_execution(&mut execution, *execution_stop);
                        diagnostics.extend(demand_diagnostics);
                    }
                    Ok(SealedSource::Proved {
                        base,
                        children,
                        header,
                        bytes,
                    }) => match commit_sealed_declaration(
                        &mut class_plan,
                        &definition,
                        bytes,
                        budget,
                        host,
                    ) {
                        Ok(true) => {
                            sealed_header = Some(header);
                            workspace.sealed_base = Some((*base, children));
                        }
                        Ok(false) => record_refused(
                            &mut diagnostics,
                            &definition,
                            "sealed_projection_refused",
                            "the sealed header conflicted with an earlier class claim".to_owned(),
                        ),
                        Err(error) => {
                            host.on_raw_stop_error(&error);
                            record_source_stop(
                                &error,
                                &mut execution,
                                &mut diagnostics,
                                budget,
                                class_provenance.clone(),
                            );
                        }
                    },
                }
            }
        }
    }
    if let Some(header) = sealed_header {
        declaration.declaration = header;
    } else if !permitted_subclasses_declared
        && !ends_the_request(&execution)
        && source_target.java_release() >= 17
        && structure_complete
        && selected_scope_is_closed_jar(host.snapshot_count(), &environment)
        && read_bytes.get(4..8).is_some_and(|version| {
            is_non_sealed_candidate(
                u16::from_be_bytes([version[2], version[3]]),
                u16::from_be_bytes([version[0], version[1]]),
                read_facts.access_flags,
                &read_facts.attributes,
            )
        })
    {
        let mut parent_names: Vec<&[u8]> = Vec::new();
        if let Some(super_class) = &read_facts.super_class
            && super_class.raw().0 != b"java/lang/Object"
        {
            parent_names.push(&super_class.raw().0);
        }
        for iface in &read_facts.interfaces {
            parent_names.push(&iface.raw().0);
        }
        let mut permitted_by_parent = false;
        for parent_name in parent_names {
            let mut dep_execution = ExecutionReport::Complete {
                usage: budget.usage(),
            };
            let resolved =
                resolve_dependency_read_raw(host, None, parent_name, &mut dep_execution, budget)?;
            if ends_the_request(&dep_execution) {
                merge_execution(&mut execution, dep_execution);
                break;
            }
            let Some((_, parent_read)) = resolved else {
                continue;
            };
            let parent_bytes = host.read_bytes(&parent_read);
            let parent_facts = host.read_facts(&parent_read);
            match parent_permits_child(
                parent_bytes,
                &parent_facts.attributes,
                &read_facts.this_class.raw().0,
                budget,
            ) {
                Ok(true) => {
                    permitted_by_parent = true;
                    break;
                }
                Ok(false) => {}
                Err(stop) => {
                    let (stop_execution, diagnostic) =
                        initializer_projection_stop(&stop, budget, class_provenance.clone());
                    merge_execution(&mut execution, stop_execution);
                    diagnostics.push(diagnostic);
                    break;
                }
            }
        }
        if permitted_by_parent && !ends_the_request(&execution) {
            workspace.non_sealed = true;
            let type_params = generic_header
                .as_ref()
                .and_then(|header| header.type_parameters.as_deref());
            let baseline_without_non_sealed = class_declaration_with_types(
                &declaration.name,
                &declaration.item.declaration.this_class,
                declaration.item.declaration.access_flags,
                declaration.item.declaration.super_class.as_ref(),
                &declaration.item.declaration.interfaces,
                type_params,
                None,
                None,
            );
            if baseline_without_non_sealed.as_deref() == Some(declaration.declaration.as_str())
                && let Some(rebuilt) = class_declaration_with_non_sealed(
                    &declaration.name,
                    &declaration.item.declaration.this_class,
                    declaration.item.declaration.access_flags,
                    true,
                    declaration.item.declaration.super_class.as_ref(),
                    &declaration.item.declaration.interfaces,
                    ClassDeclarationGenerics {
                        parameters: type_params,
                        generic_superclass: None,
                        generic_interfaces: None,
                    },
                )
            {
                declaration.declaration = rebuilt;
            }
        }
    }

    let text_context = ClassSourceTextContext {
        source_target,
        initializer_field_order: initializer_field_order.as_deref(),
        declared_methods: read_facts.method_count,
        member_table: read_facts.stopped_at.as_ref(),
        execution: &execution,
        enum_projection: enum_projection.as_ref(),
        array_helper_indices: Some(&array_helper_method_indices),
        member_texts: Some(&member_texts),
        array_helper_markers: Some(&array_projection_markers),
        hidden_fields: Some(&hidden_assert_fields),
    };
    let WrittenRoot {
        mut text,
        map: mut writer_map,
        header_range,
        ..
    } = source_text(&declaration, &fields, &methods, &text_context);
    let mut writer_map_current = true;

    let mut record_projection: Option<RecordSourceProjection> = None;
    if !ends_the_request(&execution)
        && !header_range.is_empty()
        && read_facts
            .attributes
            .iter()
            .any(|shell| shell.name.raw().0 == b"Record")
    {
        let release = source_target.java_release();
        if release < 17 {
            if is_root {
                record_refused(
                    &mut diagnostics,
                    &definition,
                    "source_target_refused",
                    format!(
                        "a record declaration needs a Java 17 source target; this request targets Java {release}. Physical declarations, annotations and method recoveries remain in this report."
                    ),
                );
            }
        } else if structure_complete {
            let decision = match &bodies {
                ClassBodies::Prepared(prepared) => match prove_prepared_record(prepared, budget) {
                    Ok(decision) => Some(decision),
                    Err(stop) => {
                        let (stop_execution, diagnostic) =
                            initializer_projection_stop(&stop, budget, class_provenance.clone());
                        merge_execution(&mut execution, stop_execution);
                        diagnostics.push(diagnostic);
                        None
                    }
                },
                ClassBodies::Refused(_) | ClassBodies::NotNeeded => Some(
                    RecordProjectionDecision::Refused(
                        "the record's member bodies were not read, so the canonical members cannot be proved".to_owned(),
                    ),
                ),
            };
            let refused = |diagnostics: &mut Vec<Diagnostic>, message: String| {
                record_refused(
                    diagnostics,
                    &definition,
                    "record_projection_refused",
                    message,
                )
            };
            record_projection = match decision {
                Some(RecordProjectionDecision::Proved(proved)) => match &proved.nesting {
                    RecordNesting::TopLevel => {
                        if is_root {
                            match project_record_source(
                                &mut class_plan,
                                RecordSourceProjectionInput {
                                    declaration: &declaration,
                                    fields: &fields,
                                    methods: &methods,
                                    source_names,
                                    proved: &proved,
                                    execution: &execution,
                                },
                                |id| {
                                    method_asts
                                        .iter()
                                        .find(|entry| &entry.0 == id)
                                        .map(|entry| &entry.1)
                                },
                                budget,
                                host,
                            ) {
                                Ok(Some(written)) => Some(written),
                                Ok(None) => {
                                    refused(
                                        &mut diagnostics,
                                        "the record header conflicted with an earlier class claim or could not be spelled as a Java unit. Physical declarations and member recoveries remain in this report.".to_owned(),
                                    );
                                    None
                                }
                                Err(error) => {
                                    host.on_raw_stop_error(&error);
                                    record_source_stop(
                                        &error,
                                        &mut execution,
                                        &mut diagnostics,
                                        budget,
                                        class_provenance.clone(),
                                    );
                                    None
                                }
                            }
                        } else {
                            None
                        }
                    }
                    RecordNesting::StaticMember { .. } => {
                        if is_root {
                            refused(
                                &mut diagnostics,
                                "nested record class cannot be projected as a top-level record declaration; present its enclosing class to fold it. Physical declarations and member recoveries remain in this report.".to_owned(),
                            );
                        } else {
                            match emit_folded_record_custom_constructor(
                                &methods,
                                |id| {
                                    method_asts
                                        .iter()
                                        .find(|entry| &entry.0 == id)
                                        .map(|entry| &entry.1)
                                },
                                source_names,
                                &proved,
                                budget,
                            ) {
                                Ok(Some(custom_constructor)) => {
                                    workspace.folded_record = Some(FoldedRecordUnit {
                                        proved: *proved,
                                        custom_constructor,
                                    });
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    host.on_raw_stop_error(&error);
                                    record_source_stop(
                                        &error,
                                        &mut execution,
                                        &mut diagnostics,
                                        budget,
                                        class_provenance.clone(),
                                    );
                                }
                            }
                        }
                        None
                    }
                },
                Some(RecordProjectionDecision::Refused(reason)) => {
                    if is_root {
                        refused(
                            &mut diagnostics,
                            format!(
                                "{reason}. Physical declarations and member recoveries remain in this report."
                            ),
                        );
                    }
                    None
                }
                Some(RecordProjectionDecision::NotRecord) | None => None,
            };
        }
    }
    let mut record_omitted_methods = Vec::new();
    let mut record_hidden_fields = Vec::new();
    if let Some(RecordSourceProjection {
        written,
        methods,
        fields,
    }) = record_projection
    {
        text = written.text;
        writer_map = ClassSourceMap::bind_full(
            &text,
            ClassSourceMapState::NotRequested,
            Vec::new(),
            vec![ClassSourceMetadataOrigin {
                kind: ClassSourceMetadataKind::ClassHeader,
                start: written.header_range.start,
                end: written.header_range.end,
                anchor: MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: definition.clone(),
                },
            }],
            Vec::new(),
        )
        .unwrap_or_else(|| ClassSourceMap::bind(&text, Vec::new()).unwrap_or_default());
        record_omitted_methods = methods;
        record_hidden_fields = fields;
    }

    if !ends_the_request(&execution) && read_facts.this_class.raw().0.ends_with(b"/package-info") {
        let projected = proved_package_info_source(
            &declaration,
            &read_facts,
            read_bytes
                .get(4..8)
                .map(|version| {
                    (
                        u16::from_be_bytes([version[2], version[3]]),
                        u16::from_be_bytes([version[0], version[1]]),
                    )
                })
                .unwrap_or_default(),
            structure_complete,
            &execution,
        );
        match projected {
            Ok(package_text) => {
                let output_len = u64::try_from(package_text.len()).unwrap_or(u64::MAX);
                match commit_package_info(
                    &mut class_plan,
                    &definition,
                    None,
                    budget,
                    output_len,
                    host,
                ) {
                    Ok(()) => {
                        text = package_text;
                        writer_map_current = false;
                    }
                    Err(crate::class_unit::plan::CommitFailure::Conflict(_)) => {}
                    Err(crate::class_unit::plan::CommitFailure::Stopped(error)) => {
                        host.on_raw_stop_error(&error);
                        merge_execution(&mut execution, stop_execution(&error, budget));
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    }
                }
            }
            Err(reason) => {
                let marker = format!("// jarde: package-info projection refused: {reason}\n");
                let marker_len = u64::try_from(marker.len()).unwrap_or(u64::MAX);
                match commit_package_info(
                    &mut class_plan,
                    &definition,
                    Some(&marker),
                    budget,
                    marker_len,
                    host,
                ) {
                    Ok(()) => {
                        text.insert_str(0, &marker);
                        writer_map_current = false;
                    }
                    Err(crate::class_unit::plan::CommitFailure::Conflict(_)) => {}
                    Err(crate::class_unit::plan::CommitFailure::Stopped(error)) => {
                        host.on_raw_stop_error(&error);
                        merge_execution(&mut execution, stop_execution(&error, budget));
                        diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                    }
                }
            }
        }
    }
    if !ends_the_request(&execution)
        && read_facts.this_class.raw().0 == b"module-info"
        && (read_facts.access_flags & 0x8000) != 0
    {
        let class_version = read_bytes
            .get(4..8)
            .map(|version| {
                (
                    u16::from_be_bytes([version[2], version[3]]),
                    u16::from_be_bytes([version[0], version[1]]),
                )
            })
            .unwrap_or_default();
        let attr_result = class_facts_shared(&read_bytes, budget).and_then(|parsed| {
            attribute_facts(
                &read_bytes,
                &parsed.attributes,
                &parsed.constant_pool,
                budget,
            )
        });
        match attr_result {
            Ok(attr_facts) => {
                let projected = match attr_facts.module.as_ref() {
                    Some(module) => proved_module_info_source(
                        source_target,
                        &declaration,
                        &read_facts,
                        class_version,
                        structure_complete,
                        &execution,
                        module,
                    ),
                    None if source_target.java_release() < 9 => {
                        Err("module-info requires source_target >= Java 9")
                    }
                    None => Err("module-info classfile is missing its Module attribute"),
                };
                match projected {
                    Ok(module_text) => {
                        let output_len = u64::try_from(module_text.len()).unwrap_or(u64::MAX);
                        match commit_module_info(
                            &mut class_plan,
                            &definition,
                            None,
                            budget,
                            output_len,
                        ) {
                            Ok(()) => {
                                text = module_text;
                                writer_map_current = false;
                            }
                            Err(crate::class_unit::plan::CommitFailure::Conflict(_)) => {}
                            Err(crate::class_unit::plan::CommitFailure::Stopped(error)) => {
                                host.on_raw_stop_error(&error);
                                merge_execution(&mut execution, stop_execution(&error, budget));
                                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                            }
                        }
                    }
                    Err(reason) => {
                        let target_refused = source_target.java_release() < 9;
                        if target_refused {
                            let release = source_target.java_release();
                            record_refused(
                                &mut diagnostics,
                                &definition,
                                "source_target_refused",
                                format!(
                                    "a module-info declaration needs a Java 9+ source target; this request targets Java {release}."
                                ),
                            );
                        }
                        let marker =
                            format!("// jarde: module-info projection refused: {reason}\n");
                        let marker_len = u64::try_from(marker.len()).unwrap_or(u64::MAX);
                        match commit_module_info(
                            &mut class_plan,
                            &definition,
                            Some(&marker),
                            budget,
                            marker_len,
                        ) {
                            Ok(()) => {
                                if target_refused {
                                    text = marker;
                                } else {
                                    text.insert_str(0, &marker);
                                }
                                writer_map_current = false;
                            }
                            Err(crate::class_unit::plan::CommitFailure::Conflict(_)) => {}
                            Err(crate::class_unit::plan::CommitFailure::Stopped(error)) => {
                                host.on_raw_stop_error(&error);
                                merge_execution(&mut execution, stop_execution(&error, budget));
                                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
                            }
                        }
                    }
                }
            }
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(&error, class_provenance.clone()));
            }
        }
    }
    let coverage = class_source_coverage(
        class_view_coverage(search_coverage.as_ref(), &read_facts, structure_complete),
        attempted,
        declared_bodies,
        attempted == declared_bodies,
    );
    let mut anonymous_return_sites = Vec::new();
    if !ends_the_request(&execution) {
        let expected_scan_methods: Vec<PhysicalMethodId> = methods
            .iter()
            .filter(|method| {
                usize::try_from(method.item.index)
                    .ok()
                    .and_then(|index| read_facts.methods.get(index))
                    .is_some_and(|member| code_shell(member).is_some())
            })
            .map(|method| method.item.identity.clone())
            .collect();
        for (member, ast, _, _) in method_asts.iter().filter(|_| {
            structure_complete && to_u64(methods.len()).ok() == Some(read_facts.method_count)
        }) {
            let Some((origin_bcis, target, argument_bcis, site_shape)) =
                class_source_anonymous_return_site(ast)
            else {
                continue;
            };
            let target_internal = target.replace('.', "/");
            let Some(site) = unique_anonymous_allocation(
                &anonymous_allocation_scans,
                &expected_scan_methods,
                &target_internal,
            ) else {
                continue;
            };
            if !has_anonymous_inner_class_row(&assembly_context, &site.class.0) {
                continue;
            }
            if &site.member == member
                && origin_bcis.contains(&site.head_bci)
                && site
                    .constructor_bci
                    .is_some_and(|bci| origin_bcis.contains(&bci))
                && site.argument_bcis == argument_bcis
            {
                anonymous_return_sites.push((
                    member.clone(),
                    site.head_bci,
                    site.constructor_bci
                        .expect("verified allocation has constructor BCI"),
                    site.class.clone(),
                    target,
                    site_shape,
                ));
            }
        }
    }
    workspace.generic_header = generic_header;
    let class_map = if writer_map_current {
        writer_map
    } else {
        ClassSourceMap::bind(&text, Vec::new()).unwrap_or_default()
    };
    let (class_plan, first_pass_conflicts) = class_plan.into_parts();
    if !first_pass_conflicts.is_empty() {
        for conflict in &first_pass_conflicts {
            diagnostics.push(Diagnostic {
                code: "class_projection_conflict".to_owned(),
                severity: DiagnosticSeverity::Warning,
                message: projection_conflict_reason(conflict),
                provenance: Some(definition_provenance(&definition)),
            });
        }
        if !class_plan.committed().is_empty()
            && matches!(execution, ExecutionReport::Complete { .. })
        {
            execution = ExecutionReport::Partial {
                reason: TerminationReason::Unsupported {
                    code: "independent_commit_kept".to_owned(),
                },
                usage: budget.usage(),
            };
        }
    }
    drop(class_port);
    let folded_enum_switch_helpers = if !is_root
        && !config.is_single_class_policy
        && !ends_the_request(&execution)
        && enum_switch_proofs
            .iter()
            .any(|proof| proof.projected && proof.helper.is_some())
    {
        let table_sites = std::mem::take(&mut workspace.enum_switch_table_sites);
        match prove_folded_enum_switch_helpers(
            host,
            FoldedEnumSwitchHelpersInput {
                owner_definition: &definition,
                owner_this_class: &declaration.item.declaration.this_class.raw().0,
                proofs: &enum_switch_proofs,
                table_sites: &table_sites,
                folded_children: &[],
            },
            &mut execution,
            &mut diagnostics,
            budget,
        ) {
            Ok(helpers) => helpers,
            Err(error) => {
                host.on_raw_stop_error(&error);
                merge_execution(&mut execution, stop_execution(&error, budget));
                diagnostics.push(stop_diagnostic(
                    &error,
                    Some(definition_provenance(&definition)),
                ));
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    Ok(PreparedClassUnit {
        report: ClassSourceReport {
            source_target,
            runtime_profile: environment.runtime.profile.clone(),
            view: config.view.clone(),
            class: definition,
            declaration: Some(declaration),
            stages: config.stages.clone(),
            fields,
            methods,
            integer_constant_projections: Vec::new(),
            direct_override_proofs: Vec::new(),
            member_family: ClassSourceMemberFamily::Absent,
            nested_enum_family: ClassSourceNestedEnumFamily::Absent,
            nested_annotation_family: ClassSourceNestedAnnotationFamily::Absent,
            anonymous_interface_projection: ClassSourceAnonymousInterfaceProjection::Absent,
            bridge_proofs,
            enum_switch_proofs,
            initializer_proof,
            projection_inputs: ClassSourceProjectionInputs {
                omitted_methods: array_helper_method_indices
                    .iter()
                    .copied()
                    .chain(record_omitted_methods.iter().copied())
                    .collect(),
                hidden_fields: hidden_assert_fields
                    .iter()
                    .copied()
                    .chain(record_hidden_fields.iter().copied())
                    .collect(),
                markers: array_projection_markers.clone(),
                member_texts,
                enum_projection,
                folded_enum_switch_helpers,
            },
            text,
            class_map,
            limits: budget.limits().clone(),
            usage: budget.usage(),
            coverage,
            execution: with_usage(execution, budget.usage()),
            diagnostics,
        },
        family_scan,
        method_asts,
        anonymous_return_sites,
        nesting: assembly_context,
        static_target,
        class_plan,
        workspace,
    })
}

/// JVMS §4.7.6: an anonymous class is declared in the enclosing class's `InnerClasses`
/// attribute with a matching internal class name and no simple `inner_name`.
fn has_anonymous_inner_class_row(
    assembly_context: &ClassSourceAssemblyContext,
    internal_name: &[u8],
) -> bool {
    assembly_context
        .resolved_inner_classes
        .iter()
        .any(|row| row.class == internal_name && row.inner_name.is_none())
}
