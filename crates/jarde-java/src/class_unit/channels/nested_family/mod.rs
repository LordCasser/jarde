//! Class-unit nested, member, local, anonymous, and double-brace folding channel.
//!
//! Owns the closed class-level semantics for nested enums, nested annotations, static/instance
//! member class folding, anonymous interface/superclass folding, double-brace initialization
//! folding, member-inner/static target resolution, and scope-wide external-use closure proofs.

pub mod anonymous_fold;
pub mod closure;
pub mod double_brace;
pub mod member_fold;
pub mod nested_members;
pub mod proofs;
pub mod targets;

pub(crate) use anonymous_fold::project_class_source_anonymous_interface;
pub use anonymous_fold::{
    AnonymousSuperCaptureSite, AnonymousSuperValCapture, anonymous_child_name,
    anonymous_val_capture_field, complete_anonymous_method, prove_anonymous_super_val_capture,
};
pub use closure::{
    AccessBridgeProof, AccessBridgeUseScans, AnonymousDescendantCaptureXrefs,
    AnonymousOwnerCensusPath, access_bridge_scan_stop, method_declares_code,
    prove_anonymous_owner_xrefs, prove_anonymous_owner_xrefs_with_stop, prove_fold_access_bridges,
    prove_fold_external_use_census, prove_member_family_external_use_closure,
};
pub(crate) use double_brace::project_class_source_double_brace;
pub use member_fold::{
    FamilySignatureProjectionContext, FamilySignatureReread, InstanceFoldPlan,
    MemberCallsProofInput, MemberFoldPlan, StaticFoldOwnerTexts, StaticFoldTarget,
    StaticMemberFamilyProjectionInput, family_recovery_token_span, generic_static_member_shape,
    has_supported_generic_member_family_header, interface_declaration_only_shape,
    prepare_class_source_instance_member_fold, project_class_source_declaration_pair,
    project_class_source_generic_static_member_family, project_class_source_member_family,
    project_class_source_member_fold, project_family_signature_record,
    project_static_fold_owner_texts, prove_class_source_member_calls,
    prove_class_source_member_capture, static_declaration_only_shape,
};
pub(crate) use member_fold::{
    prepare_class_source_declaration_pair, prepare_class_source_member_family,
    prepare_class_source_static_member_fold,
};
pub use nested_members::{
    NestedAnnotationPreparation, NestedEnumPreparation, PreparedNestedEnum,
    project_class_source_nested_annotation, project_class_source_nested_enum,
    publish_prepared_nested_enum,
};
pub(crate) use nested_members::{prepare_nested_annotation_family, prepare_nested_enum_family};
pub use proofs::*;
pub use targets::{
    StaticFamilyTargetInput, StaticMemberTarget, attach_static_member_target,
    caller_member_relation_agrees, class_source_member_inner_candidates,
    member_inner_resolution_stop, nested_record_nest_closure_agrees, prove_static_family_target,
    read_class_source_member_inner_targets,
};

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::method_ir::{MethodDeclaration, MethodIrAnalysis};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{ClassMemberFacts, MethodCodeFacts};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    Diagnostic, ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId, Provenance,
};

use crate::artifact::ArtifactDependency;
use crate::class_unit::ClassRecoveryWorkspace;
use crate::class_unit::model::ClassSourceAssemblyContext;
use crate::class_unit::plan::{
    CandidatePlan, ClassModificationPlan, CommittedCandidate, Conflict, Declaration, OriginSeed,
    Placement, ProjectionKind,
};
use crate::class_unit::source_model::{
    ClassSourceOutcome, ClassSourceReport, MemberFamilyDerivedProjection,
};
use crate::class_unit::{ends_the_request, stop_execution};
use crate::port::OwnerCensusOutcome;
use crate::report::{
    AnonymousAllocationScan, ClassSourceMethodAst, GenericConstructorCandidate,
    RecoveryInputOrigin, RecoveryReport, RecoveryRequest, VerifiedRecoveryRequest,
};

/// One retained method AST tuple produced during physical class preparation for downstream
/// anonymous and double-brace folding.
pub type RetainedMethodAst = (
    PhysicalMethodId,
    ClassSourceMethodAst,
    Option<GenericConstructorCandidate>,
    Option<AnonymousAllocationScan>,
);

/// Physical preparation product returned for a child class prepared recursively through
/// [`ClassUnitPreparationPort`].
pub(crate) struct PreparedChildClassUnit {
    pub report: ClassSourceReport,
    pub method_asts: Vec<RetainedMethodAst>,
    pub nesting: ClassSourceAssemblyContext,
    pub workspace: ClassRecoveryWorkspace,
}

/// Narrow read/query port consumed by nested/member/anonymous/double-brace proofs without
/// depending on `ArtifactSnapshot`, `jarde-query`, or root-crate `Engine` internals.
pub trait NestedFamilyQueryPort {
    /// Opaque confirmed class read held by the root adapter so bytes/facts/source move without
    /// extra materialization or re-reading.
    type ClassRead;
    /// Request-ending failure carrier preserving the root adapter's original error or stopped
    /// execution report and diagnostics.
    type Failure: From<Error>;

    /// The resolution environment bound to this class-source request.
    fn environment(&self) -> &ResolutionEnvironment;

    /// Number of artifact snapshots supplied to this request (used for closed-jar scope checks).
    fn snapshot_count(&self) -> usize;

    /// Resolve `owner` in the selected environment, retaining its raw bytes and facts.
    fn resolve_dependency_read_raw(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Self::ClassRead)>>;

    /// Resolve `owner` with full request-ending stop propagation into [`Self::Failure`].
    fn resolve_dependency_proof_read(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> std::result::Result<Option<(PhysicalDefinitionId, Self::ClassRead)>, Self::Failure>;

    /// Resolve `owner` and record all binding dependencies in `dependencies`.
    fn resolve_dependency_binding(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        owner: &[u8],
        execution: &mut ExecutionReport,
        dependencies: &mut Vec<ArtifactDependency>,
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Self::ClassRead)>>;

    /// Borrow the raw classfile bytes of a resolved class read.
    fn read_bytes<'a>(&self, read: &'a Self::ClassRead) -> &'a [u8];

    /// Borrow the decoded class member facts of a resolved class read.
    fn read_facts<'a>(&self, read: &'a Self::ClassRead) -> &'a ClassMemberFacts;

    /// Borrow the read diagnostics recorded while reading the class.
    fn read_diagnostics<'a>(&self, read: &'a Self::ClassRead) -> &'a [Diagnostic];

    /// Consume a resolved class read and extract its [`ClassMemberFacts`], immediately dropping
    /// any retained byte buffers.
    fn take_read_facts(&self, read: Self::ClassRead) -> ClassMemberFacts;

    /// Analyze one physical method's IR under the request's read mode and analysis stages.
    fn analyze_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        budget: &mut Budget,
    ) -> Result<MethodIrAnalysis>;

    /// Analyze one capture dependency method's IR, merging execution and returning a
    /// [`Self::Failure`] on any request-ending stop.
    fn analyze_capture_method_ir(
        &mut self,
        method: &PhysicalMethodId,
        execution: &mut ExecutionReport,
        budget: &mut Budget,
    ) -> std::result::Result<MethodIrAnalysis, Self::Failure>;

    /// Run `scan_member_uses` over every `Code`-bearing method in `identities` for access-bridge
    /// hiding closure.
    fn collect_access_bridge_use_scans(
        &mut self,
        identities: &[PhysicalMethodId],
        budget: &mut Budget,
    ) -> Result<AccessBridgeUseScans>;

    /// Run an owner-wide structural reference census over `child_name`, allowing test-only policy
    /// observation hooks in the root adapter to stay outside `jarde-java`.
    fn census_owner_references(
        &mut self,
        child: &PhysicalDefinitionId,
        child_name: &[u8],
        census_path: &mut AnonymousOwnerCensusPath,
        budget: &mut Budget,
    ) -> Result<OwnerCensusOutcome>;

    /// Construct a [`Self::Failure`] from a request-ending execution report and diagnostics.
    fn failure_from_report(
        &self,
        execution: ExecutionReport,
        diagnostics: Vec<Diagnostic>,
    ) -> Self::Failure;

    /// Whether `failure` ends the shared request under `budget`.
    fn failure_ends_request(&self, failure: &Self::Failure, budget: &Budget) -> bool;

    /// Convert `failure` into its `(ExecutionReport, Vec<Diagnostic>)` stop payload.
    fn failure_into_execution(
        &self,
        failure: Self::Failure,
        budget: &Budget,
        provenance: Option<Provenance>,
    ) -> (ExecutionReport, Vec<Diagnostic>);

    /// Optional adapter hook invoked before capture-stop sensitive channel prefixes.
    fn on_capture_stop_prefix(
        &mut self,
        _stage: &str,
        _root: &ClassSourceReport,
        _target: Option<&JvmBytes>,
    ) {
    }

    /// Optional adapter hook invoked before owner-census sensitive channel prefixes.
    fn on_owner_census_prefix(
        &mut self,
        _stage: &str,
        _root: &ClassSourceReport,
        _target: Option<&JvmBytes>,
    ) {
    }

    /// Optional adapter hook invoked when an anonymous owner census succeeds.
    fn on_owner_census_accepted(&mut self, _child: &PhysicalDefinitionId) {}

    /// Optional adapter hook invoked when instance-capture lifetime observation begins.
    fn on_instance_capture_begin(
        &mut self,
        _definition: &PhysicalDefinitionId,
        _facts: &ClassMemberFacts,
        _root: &ClassSourceReport,
    ) {
    }

    /// Optional adapter hook invoked at instance-capture lifetime checkpoints.
    fn on_instance_capture_point(&mut self, _stage: &str) {}
}

/// Options controlling recursive physical child-class preparation.
pub(crate) struct ChildClassPreparationOptions {
    pub(crate) include_class_item: bool,
    pub(crate) execution: ExecutionReport,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) retain_asts: bool,
}

/// Crate-internal recursive child-preparation and post-assembly commit port collapsed inside
/// `jarde-java` (`driver::DriverNestedPort`) so nested/anonymous/member folding calls
/// `prepare_physical_class_source` and `commit_*` directly without crossing back to `src/facade.rs`.
pub(crate) trait ClassUnitPreparationPort: NestedFamilyQueryPort {
    /// Prepare one already-resolved physical child class sequentially under the shared budget.
    fn prepare_child_class(
        &mut self,
        definition: &PhysicalDefinitionId,
        read: Self::ClassRead,
        options: ChildClassPreparationOptions,
        budget: &mut Budget,
    ) -> Result<PreparedChildClassUnit>;

    /// Submit one post-assembly candidate plan through the root adapter's commit gate.
    #[allow(clippy::result_large_err)]
    fn commit_post(
        &mut self,
        plan: &mut ClassModificationPlan,
        candidate: CandidatePlan<()>,
    ) -> std::result::Result<CommittedCandidate<()>, Conflict>;

    /// Submit an anonymous interface/nested-anonymous/superclass projection through the root
    /// adapter's post-assembly commit gate.
    #[allow(clippy::too_many_arguments, clippy::result_large_err)]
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
    ) -> std::result::Result<(), Conflict>;

    /// Optional adapter hook invoked at the start of anonymous-interface projection.
    fn on_anonymous_interface_start(&mut self, _root: &ClassSourceReport) {}

    /// Optional adapter hook to override root nesting in anonymous-interface policy tests.
    fn override_anonymous_root_nesting(
        &mut self,
        _root_nesting: &ClassSourceAssemblyContext,
    ) -> Option<ClassSourceAssemblyContext> {
        None
    }

    /// Optional adapter hook to transform child facts in anonymous-interface policy tests.
    fn override_anonymous_child_facts(&mut self, facts: ClassMemberFacts) -> ClassMemberFacts {
        facts
    }

    /// Optional adapter hook to transform child nesting in anonymous-interface policy tests.
    fn override_anonymous_child_nesting(
        &mut self,
        nesting: ClassSourceAssemblyContext,
    ) -> ClassSourceAssemblyContext {
        nesting
    }

    /// Optional adapter hook to transform a prepared anonymous child in policy tests.
    fn override_anonymous_prepared(
        &mut self,
        child: ClassSourceReport,
        child_asts: Vec<RetainedMethodAst>,
    ) -> (ClassSourceReport, Vec<RetainedMethodAst>) {
        (child, child_asts)
    }

    /// Optional adapter hook invoked right before anonymous-interface emission.
    fn on_anonymous_interface_emit(&mut self, _budget: &mut Budget) {}

    /// Optional adapter hook invoked at the double-brace post-body checkpoint.
    fn on_double_brace_postbody(&mut self, _root_method: &PhysicalMethodId, _budget: &mut Budget) {}
}

pub(crate) fn charge_item(budget: &mut Budget) -> Result<()> {
    budget.charge(CountedBudgetDimension::ResultItems, 1)
}

pub(crate) fn publish_diagnostics(
    incoming: Vec<Diagnostic>,
    out: &mut Vec<Diagnostic>,
    budget: &mut Budget,
) -> Result<()> {
    for diagnostic in incoming {
        charge_item(budget)?;
        out.push(diagnostic);
    }
    Ok(())
}

pub(crate) fn error_ends_the_request(error: &Error, budget: &Budget) -> bool {
    ends_the_request(&stop_execution(error, budget))
}

pub(crate) fn extend_request_ending_member_diagnostics(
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

pub(crate) fn note_recovery_dependency(
    dependencies: &mut Vec<ArtifactDependency>,
    loader: &jarde_reader::view::LoaderId,
    definition: &PhysicalDefinitionId,
    budget: &mut Budget,
) -> Result<()> {
    for previous in dependencies.iter() {
        budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
        if &previous.loader == loader && &previous.definition == definition {
            return Ok(());
        }
    }
    budget.charge(CountedBudgetDimension::IrItems, 1)?;
    dependencies.push(ArtifactDependency {
        loader: loader.clone(),
        definition: definition.clone(),
    });
    Ok(())
}

pub(crate) fn derived_origin_seeds<'a>(
    derived: impl IntoIterator<Item = &'a MemberFamilyDerivedProjection>,
) -> Vec<OriginSeed> {
    derived
        .into_iter()
        .map(|projection| OriginSeed::Derived {
            kind: projection.kind,
            anchors: projection.anchors.clone(),
        })
        .collect()
}

pub(crate) fn child_hidden(plan: &ClassModificationPlan, child: &PhysicalDefinitionId) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt.hidden_targets.iter().any(
            |(target, _)| matches!(target, Declaration::Child(definition) if definition == child),
        )
    })
}

pub(crate) fn declaration_hidden(
    plan: &ClassModificationPlan,
    key_method: &PhysicalMethodId,
) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt
            .hidden_targets
            .iter()
            .any(|(target, _)| matches!(target, Declaration::Method { id, .. } if id == key_method))
    })
}

pub(crate) fn double_brace_derived(
    plan: &ClassModificationPlan,
) -> Vec<MemberFamilyDerivedProjection> {
    let ids: Vec<_> = plan
        .committed()
        .iter()
        .filter(|receipt| receipt.channel == ProjectionKind::DoubleBrace)
        .map(|receipt| receipt.id)
        .collect();
    plan.live_derived()
        .iter()
        .filter(|(id, _)| ids.contains(id))
        .map(|(_, projection)| projection.clone())
        .collect()
}

pub(crate) fn projection_conflict_reason(conflict: &Conflict) -> String {
    format!("projection refused by the class modification plan: {conflict:?}")
}

pub(crate) fn recovery_facts(
    declaration: Option<&MethodDeclaration>,
    code: Option<&MethodCodeFacts>,
    method: &PhysicalMethodId,
) -> crate::RecoveryFacts {
    let debug = debug_locals(code);
    let Some(declaration) = declaration else {
        return crate::RecoveryFacts::new(crate::MethodFacts::from_raw(
            method.name.clone(),
            method.descriptor.clone(),
            0,
        ))
        .with_debug_locals(debug);
    };
    crate::RecoveryFacts::new(
        crate::MethodFacts::from_raw(
            declaration.name().clone(),
            declaration.descriptor().clone(),
            declaration.parameter_slots(),
        )
        .with_access_flags(declaration.access_flags())
        .with_declaring_class(
            crate::DeclaringClass::from_raw(
                declaration.class_name().clone(),
                declaration.class_access_flags(),
            )
            .with_inner_classes(declaration.inner_classes().clone()),
        ),
    )
    .with_debug_locals(debug)
}

fn debug_locals(code: Option<&MethodCodeFacts>) -> Vec<crate::DebugLocal> {
    let Some(code) = code else {
        return Vec::new();
    };
    let jarde_reader::classfile::LocalDebugTable::Read(records) = code.debug() else {
        return Vec::new();
    };
    let generic_records = match code.generic_debug() {
        jarde_reader::classfile::LocalDebugTypeTable::Read(records) => records.as_slice(),
        jarde_reader::classfile::LocalDebugTypeTable::Absent
        | jarde_reader::classfile::LocalDebugTypeTable::Unstated => &[],
    };
    let mut local_counts = std::collections::BTreeMap::new();
    for record in records {
        let key = (
            record.slot,
            record.start_bci,
            record.end_bci,
            record.name.0.as_slice(),
        );
        *local_counts.entry(key).or_insert(0usize) += 1;
    }
    let mut generic_by_local = std::collections::BTreeMap::new();
    for generic in generic_records {
        let key = (
            generic.slot,
            generic.start_bci,
            generic.end_bci,
            generic.name.0.as_slice(),
        );
        generic_by_local
            .entry(key)
            .or_insert_with(Vec::new)
            .push(generic);
    }
    records
        .iter()
        .map(|record| {
            let key = (
                record.slot,
                record.start_bci,
                record.end_bci,
                record.name.0.as_slice(),
            );
            let local = crate::DebugLocal::over_raw(
                record.slot,
                record.name.clone(),
                record.start_bci,
                record.end_bci,
            );
            if local_counts.get(&key) == Some(&1)
                && let Some([generic]) = generic_by_local.get(&key).map(Vec::as_slice)
            {
                local.with_type_metadata(record.descriptor.0.clone(), generic.signature.0.clone())
            } else {
                local
            }
        })
        .collect()
}

pub(crate) fn recover_selected_unbound(
    analyzed: &MethodIrAnalysis,
    request: &RecoveryRequest<'_>,
    budget: &mut Budget,
) -> Result<RecoveryReport> {
    let verified = VerifiedRecoveryRequest::try_from_analysis(analyzed, request.clone())?;
    let mut report = verified.recover_method_verified(budget, None);
    report.input_origin = RecoveryInputOrigin::SelectedReads;
    Ok(report)
}
