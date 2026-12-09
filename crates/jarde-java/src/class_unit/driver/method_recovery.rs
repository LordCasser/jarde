//! Method-level recovery presentation, pre-body proof collection, Java 21 pattern-switch input
//! resolution, and prepared-member orchestration owned by `jarde-java`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use jarde_jvm::callee::{CalleeCandidate, CalleeReadReport};
use jarde_jvm::ir::{MethodAnalysisReport, MethodAnalysisRequest};
use jarde_jvm::method_ir::{MethodDeclaration, MethodIr, MethodIrAnalysis};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    CpEntryKind, DescriptorKind, LocalDebugTable, LocalDebugTypeTable, MethodCodeFacts,
    OutputLevel, class_facts, cp_entry, descriptor_facts,
};
use jarde_reader::error::Result;
use jarde_reader::model::{
    ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId, SymbolRef,
};
use jarde_reader::modern::modern_facts;
use jarde_reader::prepared::{MethodOrdinal, PreparedClass, PreparedClassRead};
use jarde_reader::view::{LoadRoot, LoaderId};

use crate::accessor;
use crate::artifact::{
    ArtifactBinding, ArtifactConfiguration, ArtifactDependency, ArtifactSubject, RecoveryArtifact,
};
use crate::bridge::ClassSourceBridgeCandidate;
use crate::class_unit::channels::enum_unit::{EnumMethodCodeCandidate, capture_method_code};
use crate::class_unit::channels::generic_decl::{
    KnownGenericHeaders, MemberUseScan, prove_method_declared_value_types,
};
use crate::class_unit::channels::nested_family::{
    StaticMemberTarget, attach_static_member_target, read_class_source_member_inner_targets,
};
use crate::class_unit::channels::source_proof::{
    DependencyResult, RecoveryHeaders, ReferenceClassHeader, prove_direct_parent_accessor_calls,
    prove_direct_parent_field_writes, prove_interface_super_calls, prove_reference_overload_calls,
    prove_reference_relations,
};
use crate::class_unit::channels::synthetic_hide::{ArrayHelperUseScan, scan_array_helper_uses};
use crate::class_unit::driver::{ClassProofStage, DriverMethodQueryPort, MethodRecoveryHostPort};
use crate::class_unit::model::ClassSourceAssemblyContext;
use crate::class_unit::source_model::ProvedMethodParameter;
use crate::class_unit::{definition_provenance, ends_the_request, stop_execution};
use crate::enumswitch::ClassSourceEnumSwitchCandidate;
use crate::evidence::{RecoveryEvidenceKind, RecoveryEvidenceRequest};
use crate::facts::{ClassMembers, DeclaringClass, MemberBody, MethodFacts, RecoveryFacts};
use crate::generic_source_proof::{DirectSuperclassInitContext, prove_direct_super_init_calls};
use crate::lambda;
use crate::names::DebugLocal;
use crate::pass::SourceTarget;
use crate::port::{DependencyProofFailure, DependencyProofResult, RecoveryFactPort};
use crate::report::{
    AnonymousAllocationScan, ClassEnumConstructorCandidates, ClassInitializerCandidates,
    ClassSourceAstRetention, ClassSourceCandidates, ClassSourceEnumSwitchFieldUse,
    ClassSourceMethodAst, ClassSourceOptions, DeclaredGenericTypes, DeclaredTypesCause,
    DirectSuperInitCallInput, FunctionalTargetInput, GenericConstructorCandidate,
    GenericReturnCandidate, InterfaceSuperCallInput, RecordPatternComponentInput,
    RecordPatternTargetInput, RecoveryInputOrigin, RecoveryReport, RecoveryRequest,
    ReferenceOverloadCallInput, ReferenceRelationInput, SealedSelectorInput,
    SuperclassFieldWriteInput, TypedFunctionalKind, VerifiedRecoveryRequest,
    stopped_before_recovery,
};

const MAX_RECORD_PATTERN_DEMAND_DEPTH: usize = 8;
const MAX_RECORD_PATTERN_DEMAND_CLASSES: usize = 64;

/// One method-analysis run paired with its Java recovery report, optional on-demand callee read,
/// and the recovery facts derived from that same run.
#[derive(Clone, Debug)]
pub struct RecoveredMethodUnit {
    pub analysis: MethodAnalysisReport,
    pub recovery: RecoveryReport,
    pub callees: Option<CalleeReadReport>,
    pub facts: RecoveryFacts,
}

/// Which class representation supplies same-class callee reads for a method presentation.
pub enum CalleeClass<'a> {
    Prepared(&'a PreparedClass<'a>),
    Read(&'a PreparedClassRead),
    None,
}

/// Request options controlling class-source candidate retention and proof feeds for one method
/// recovery presentation.
pub struct MethodRecoveryOptions<'a> {
    pub source_target: SourceTarget,
    pub assembly_context: Option<&'a ClassSourceAssemblyContext>,
    pub static_member_target: Option<&'a StaticMemberTarget>,
    pub(crate) typed_functional_target: Option<FunctionalTargetInput>,
    pub method_parameters: Option<&'a [ProvedMethodParameter]>,
    pub include_class_source_candidates: bool,
    pub prove_generic_return: bool,
    pub capture_enum_constructor_ast: bool,
    pub retain_all_method_asts: bool,
    pub retain_generic_call_asts: bool,
    pub pool_spelled_members: bool,
    pub dependency_inputs: &'a [ArtifactDependency],
    pub(crate) direct_generic_superclass: Option<&'a DirectSuperclassInitContext>,
}

impl MethodRecoveryOptions<'_> {
    pub fn for_source_target(source_target: SourceTarget) -> Self {
        Self {
            source_target,
            ..Self::default()
        }
    }
}

impl Default for MethodRecoveryOptions<'_> {
    fn default() -> Self {
        Self {
            source_target: SourceTarget::JAVA_8,
            assembly_context: None,
            static_member_target: None,
            typed_functional_target: None,
            method_parameters: None,
            include_class_source_candidates: false,
            prove_generic_return: false,
            capture_enum_constructor_ast: false,
            retain_all_method_asts: false,
            retain_generic_call_asts: false,
            pool_spelled_members: false,
            dependency_inputs: &[],
            direct_generic_superclass: None,
        }
    }
}

pub(crate) struct PreparedMemberRecovery {
    pub(crate) recovered: RecoveredMethodUnit,
    pub(crate) initializer: Option<ClassInitializerCandidates>,
    pub(crate) enum_constructor: Option<ClassEnumConstructorCandidates>,
    pub(crate) bridge: Option<ClassSourceBridgeCandidate>,
    pub(crate) enum_switches: Option<Vec<ClassSourceEnumSwitchCandidate>>,
    pub(crate) internal_candidates: ClassSourceCandidates,
    pub(crate) array_helper_uses: Option<ArrayHelperUseScan>,
    pub(crate) enum_switch_field_uses: Option<Vec<ClassSourceEnumSwitchFieldUse>>,
    pub(crate) member_uses: Option<MemberUseScan>,
    pub(crate) generic_return: Option<GenericReturnCandidate>,
    pub(crate) typed_functional_target: Option<FunctionalTargetInput>,
    pub(crate) generic_constructor: Option<GenericConstructorCandidate>,
    pub(crate) anonymous_allocations: Option<AnonymousAllocationScan>,
    pub(crate) ast: Option<ClassSourceMethodAst>,
    pub(crate) enum_code: Option<EnumMethodCodeCandidate>,
    pub(crate) declared_ast: Option<ClassSourceMethodAst>,
    pub(crate) proved_direct_super_inits: Vec<u32>,
}

pub(crate) struct PreparedMemberOptions<'a, 'port, P> {
    pub(crate) fact_port: &'port mut P,
    pub(crate) prove_generic_return: bool,
    pub(crate) typed_functional_kind: Option<TypedFunctionalKind>,
    pub(crate) capture_enum_group_code: bool,
    pub(crate) capture_enum_constructor_ast: bool,
    pub(crate) array_helper_census_needed: bool,
    pub(crate) capture_array_helper_use_table: bool,
    pub(crate) capture_anonymous_child_asts: bool,
    pub(crate) capture_assert_asts: bool,
    pub(crate) capture_instance_array_ctor_asts: bool,
    pub(crate) capture_record_ctor_ast: bool,
    pub(crate) capture_integer_constant_asts: bool,
    pub(crate) capture_member_uses: bool,
    pub(crate) capture_member_use_bootstrap: bool,
    pub(crate) retain_generic_call_asts: bool,
    pub(crate) static_member_target: Option<&'a StaticMemberTarget>,
    pub(crate) dependency_inputs: &'a [ArtifactDependency],
    pub(crate) direct_generic_superclass: Option<&'a DirectSuperclassInitContext>,
}

/// Retain selected physical inputs without issuing another read.
pub fn note_recovery_dependency(
    dependencies: &mut Vec<ArtifactDependency>,
    loader: &LoaderId,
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

/// Merge already-charged port dependencies into this method's artifact by identity.
pub(crate) fn adopt_ported_dependencies(
    dependencies: &mut Vec<ArtifactDependency>,
    incoming: Vec<ArtifactDependency>,
) {
    for dependency in incoming {
        if dependencies.iter().any(|previous| {
            previous.loader == dependency.loader && previous.definition == dependency.definition
        }) {
            continue;
        }
        dependencies.push(dependency);
    }
}

pub(crate) fn named_callee_candidates(
    ir: &MethodIr,
) -> Option<(PhysicalDefinitionId, Vec<CalleeCandidate>)> {
    let mut candidates: Vec<CalleeCandidate> = accessor::candidates(ir)
        .into_iter()
        .map(|candidate| {
            CalleeCandidate::new(
                candidate.call_site,
                candidate.owner.0,
                candidate.name.0,
                candidate.descriptor.0,
            )
        })
        .collect();
    candidates.extend(
        lambda::array_helper_candidates(ir)
            .into_iter()
            .map(|candidate| {
                CalleeCandidate::new(
                    candidate.call_site,
                    candidate.owner.0,
                    candidate.name.0,
                    candidate.descriptor.0,
                )
            }),
    );
    if candidates.is_empty() {
        return None;
    }
    let declaration = ir.declaration()?;
    let mut unique = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    Some((declaration.identity().owner.clone(), unique))
}

pub(crate) fn member_table(read: &CalleeReadReport) -> ClassMembers {
    let members = read
        .members()
        .iter()
        .map(|member| {
            let identity = member.identity().clone();
            let flags = member.access_flags();
            MemberBody::from_raw(
                read.raw_class().clone(),
                identity,
                flags,
                member.body().map(|body| body.facts().clone()),
            )
        })
        .collect();
    ClassMembers::from_raw(read.raw_class().clone(), members)
}

pub(crate) fn member_ordinal(
    prepared: &PreparedClass<'_>,
    method: &PhysicalMethodId,
) -> Option<MethodOrdinal> {
    match prepared.locate_method(&method.name.0, &method.descriptor.0) {
        [ordinal] => Some(*ordinal),
        _ => None,
    }
}

/// Build [`RecoveryFacts`] from one analysis run's declaration and `Code` debug tables.
pub fn recovery_facts(
    declaration: Option<&MethodDeclaration>,
    code: Option<&MethodCodeFacts>,
    method: &PhysicalMethodId,
) -> RecoveryFacts {
    let debug = debug_locals(code);
    let Some(declaration) = declaration else {
        return RecoveryFacts::new(MethodFacts::from_raw(
            method.name.clone(),
            method.descriptor.clone(),
            0,
        ))
        .with_debug_locals(debug);
    };
    RecoveryFacts::new(
        MethodFacts::from_raw(
            declaration.name().clone(),
            declaration.descriptor().clone(),
            declaration.parameter_slots(),
        )
        .with_access_flags(declaration.access_flags())
        .with_declaring_class(
            DeclaringClass::from_raw(
                declaration.class_name().clone(),
                declaration.class_access_flags(),
            )
            .with_inner_classes(declaration.inner_classes().clone()),
        ),
    )
    .with_debug_locals(debug)
}

pub(crate) fn debug_locals(code: Option<&MethodCodeFacts>) -> Vec<DebugLocal> {
    let Some(code) = code else {
        return Vec::new();
    };
    let LocalDebugTable::Read(records) = code.debug() else {
        return Vec::new();
    };
    let generic_records = match code.generic_debug() {
        LocalDebugTypeTable::Read(records) => records.as_slice(),
        LocalDebugTypeTable::Absent | LocalDebugTypeTable::Unstated => &[],
    };
    let mut local_counts = BTreeMap::new();
    for record in records {
        let key = (
            record.slot,
            record.start_bci,
            record.end_bci,
            record.name.0.as_slice(),
        );
        *local_counts.entry(key).or_insert(0usize) += 1;
    }
    let mut generic_by_local = BTreeMap::new();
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
            let local = DebugLocal::over_raw(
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

struct ObservedPortHeaders<'a, 'h, P, H> {
    port: &'a mut P,
    host: &'h mut H,
    method: &'a PhysicalMethodId,
    current_owner: &'a [u8],
}

impl<'a, P, H> KnownGenericHeaders for ObservedPortHeaders<'_, '_, P, H>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
    H: MethodRecoveryHostPort<'a>,
{
    fn known_generic(&self, loader: &LoaderId, owner: &[u8]) -> Option<&ReferenceClassHeader> {
        self.port.known_generic_from(loader, owner)
    }
}

impl<'a, P, H> ObservedPortHeaders<'_, '_, P, H>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
    H: MethodRecoveryHostPort<'a>,
{
    fn note_header(&mut self, loader: &LoaderId, owner: &[u8]) {
        if owner == self.current_owner && loader == RecoveryHeaders::caller_loader(self.port) {
            return;
        }
        let hit = self.port.known_generic_from(loader, owner).is_some();
        self.host.on_proof_header_lookup(self.method, owner, hit);
    }
}

impl<'a, P, H> RecoveryHeaders for ObservedPortHeaders<'_, '_, P, H>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
    H: MethodRecoveryHostPort<'a>,
{
    type Error = DependencyProofFailure;

    fn caller_loader(&self) -> &LoaderId {
        RecoveryHeaders::caller_loader(self.port)
    }

    fn selected_from(
        &mut self,
        loader: &LoaderId,
        owner: &[u8],
        budget: &mut Budget,
    ) -> DependencyProofResult<DependencyResult<ReferenceClassHeader>> {
        self.note_header(loader, owner);
        RecoveryHeaders::selected_from(self.port, loader, owner, budget)
    }

    fn selected_generic_from(
        &mut self,
        loader: &LoaderId,
        owner: &[u8],
        budget: &mut Budget,
    ) -> DependencyProofResult<DependencyResult<ReferenceClassHeader>> {
        self.note_header(loader, owner);
        RecoveryHeaders::selected_generic_from(self.port, loader, owner, budget)
    }

    fn resolve_member(
        &mut self,
        symbol: &SymbolRef,
        use_kind: jarde_jvm::resolver::ReferenceUse,
        budget: &mut Budget,
    ) -> DependencyProofResult<DependencyResult<jarde_jvm::resolver::ResolvedMemberRef>> {
        RecoveryHeaders::resolve_member(self.port, symbol, use_kind, budget)
    }

    fn platform_unprovided(
        &mut self,
        owner: &[u8],
        budget: &mut Budget,
    ) -> DependencyProofResult<bool> {
        RecoveryHeaders::platform_unprovided(self.port, owner, budget)
    }
}

type RecoveryProofProduct = (
    Vec<InterfaceSuperCallInput>,
    Vec<ReferenceOverloadCallInput>,
    Vec<SuperclassFieldWriteInput>,
    Vec<ReferenceRelationInput>,
    (Option<DeclaredGenericTypes>, Option<DeclaredTypesCause>),
);

struct MethodPrebodyProofs {
    interface_super_calls: Vec<InterfaceSuperCallInput>,
    reference_overload_calls: Vec<ReferenceOverloadCallInput>,
    superclass_field_writes: Vec<SuperclassFieldWriteInput>,
    reference_relations: Vec<ReferenceRelationInput>,
    declared_types: (Option<DeclaredGenericTypes>, Option<DeclaredTypesCause>),
    direct_super_init_calls: Vec<DirectSuperInitCallInput>,
    record_pattern_targets: Vec<RecordPatternTargetInput>,
    sealed_selectors: Vec<SealedSelectorInput>,
}

fn note_ported_report<'a, H: MethodRecoveryHostPort<'a>>(
    host: &mut H,
    method: &PhysicalMethodId,
    failure: &DependencyProofFailure,
    budget: &Budget,
) {
    if let DependencyProofFailure::Report {
        execution,
        diagnostics,
    } = failure
    {
        host.on_proof_original_report(Some(method), execution, diagnostics, budget);
    }
}

fn finish_ported_product<'a, T, P, H>(
    port: &mut P,
    host: &mut H,
    proved: DependencyProofResult<T>,
    method: &PhysicalMethodId,
    dependencies: &mut Vec<ArtifactDependency>,
    budget: &Budget,
) -> DependencyProofResult<T>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
    H: MethodRecoveryHostPort<'a>,
{
    let effects = port.take_effects();
    match proved {
        Ok(value) => {
            if let Some(stop) = effects.stop {
                note_ported_report(host, method, &stop, budget);
                Err(stop)
            } else {
                adopt_ported_dependencies(dependencies, effects.dependencies);
                Ok(value)
            }
        }
        Err(failure) => {
            note_ported_report(host, method, &failure, budget);
            Err(failure)
        }
    }
}

fn collect_recovery_proofs<'a, P, H>(
    port: &mut P,
    host: &mut H,
    request: &MethodAnalysisRequest,
    ir: &MethodIr,
    class_collector: bool,
    budget: &mut Budget,
) -> DependencyProofResult<RecoveryProofProduct>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
    H: MethodRecoveryHostPort<'a>,
{
    let current_owner = ir
        .declaration()
        .map(|declaration| declaration.class_name().0.as_slice())
        .unwrap_or(b"");
    host.on_interface_super_proof_start(request, budget);
    let interface_super_calls = {
        let mut headers = ObservedPortHeaders {
            port,
            host,
            method: &request.method,
            current_owner,
        };
        prove_interface_super_calls(ir, &mut headers, budget)
    };
    let interface_super_calls = match interface_super_calls {
        Ok(proved) => proved,
        Err(failure) => {
            if let DependencyProofFailure::Error(error) = &failure {
                host.on_interface_super_proof_local_depth_stop(error, budget);
            }
            return Err(failure);
        }
    };
    host.on_proof_stage(
        ClassProofStage::ReferenceOverloadPrebody,
        &request.method,
        budget,
    );
    let overload = {
        let mut headers = ObservedPortHeaders {
            port,
            host,
            method: &request.method,
            current_owner,
        };
        prove_reference_overload_calls(request, ir, &mut headers, budget)
    };
    if let Err(DependencyProofFailure::Error(error)) = &overload {
        host.on_proof_original_error(&request.method, error, budget);
    }
    let mut reference_overload_calls = overload?;
    host.on_proof_stage(
        ClassProofStage::DirectParentAccessorPrebody,
        &request.method,
        budget,
    );
    {
        let mut headers = ObservedPortHeaders {
            port,
            host,
            method: &request.method,
            current_owner,
        };
        reference_overload_calls.extend(prove_direct_parent_accessor_calls(
            ir,
            &mut headers,
            budget,
        )?);
    }
    host.on_proof_stage(
        ClassProofStage::DirectParentFieldsPrebody,
        &request.method,
        budget,
    );
    let superclass_field_writes = {
        let mut headers = ObservedPortHeaders {
            port,
            host,
            method: &request.method,
            current_owner,
        };
        prove_direct_parent_field_writes(ir, &mut headers, budget)?
    };
    host.on_proof_stage(ClassProofStage::SnapshotPrebody, &request.method, budget);
    let reference_relations = {
        let mut headers = ObservedPortHeaders {
            port,
            host,
            method: &request.method,
            current_owner,
        };
        prove_reference_relations(request, ir, &mut headers, budget)?
    };
    let loader = &request.environment.runtime.load_domain.loader;
    let declared_types = {
        let mut headers = ObservedPortHeaders {
            port,
            host,
            method: &request.method,
            current_owner,
        };
        prove_method_declared_value_types(ir, loader, &mut headers, class_collector, budget)?
    };
    Ok((
        interface_super_calls,
        reference_overload_calls,
        superclass_field_writes,
        reference_relations,
        declared_types,
    ))
}

fn supply_recovery_proofs<'a, P, H>(
    port: &mut P,
    host: &mut H,
    request: &MethodAnalysisRequest,
    analyzed: &MethodIrAnalysis,
    class_collector: bool,
    dependencies: &mut Vec<ArtifactDependency>,
    budget: &mut Budget,
) -> DependencyProofResult<RecoveryProofProduct>
where
    P: RecoveryFactPort<Error = DependencyProofFailure>,
    H: MethodRecoveryHostPort<'a>,
{
    port.set_enclosing(Some(&request.method));
    let proved =
        collect_recovery_proofs(port, host, request, analyzed.ir(), class_collector, budget);
    finish_ported_product(port, host, proved, &request.method, dependencies, budget)
}

fn read_java21_pattern_switch_inputs<'a, H: MethodRecoveryHostPort<'a>>(
    host: &mut H,
    request: &MethodAnalysisRequest,
    ir: &MethodIr,
    profile: SourceTarget,
    dependencies: &mut Vec<ArtifactDependency>,
    budget: &mut Budget,
) -> Result<DependencyProofResult<(Vec<RecordPatternTargetInput>, Vec<SealedSelectorInput>)>> {
    if profile.java_release() < 21 {
        return Ok(Ok((Vec::new(), Vec::new())));
    }
    let (Some(code), Some(decl)) = (ir.code(), ir.declaration()) else {
        return Ok(Ok((Vec::new(), Vec::new())));
    };
    let rows = ir.bootstrap_methods();
    if !decl.is_static() || rows.is_empty() || code.stopped_at.is_some() {
        return Ok(Ok((Vec::new(), Vec::new())));
    }

    const INVOKEDYNAMIC: u8 = 0xba;
    const CHECKCAST: u8 = 0xc0;
    const INSTANCEOF: u8 = 0xc1;
    const REF_INVOKE_STATIC: u8 = 6;
    const TYPE_SWITCH_NAME: &[u8] = b"typeSwitch";
    const TYPE_SWITCH_SITE_DESC: &[u8] = b"(Ljava/lang/Object;I)I";
    const SWITCH_BOOTSTRAPS: &[u8] = b"java/lang/runtime/SwitchBootstraps";
    const TYPE_SWITCH_BSM_DESC: &[u8] = b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;";
    const OBJECT_CLASS: &[u8] = b"java/lang/Object";
    const RECORD_SUPER: &[u8] = b"java/lang/Record";
    const ACC_PUBLIC: u16 = 0x0001;
    const ACC_STATIC: u16 = 0x0008;
    const ACC_FINAL: u16 = 0x0010;
    const ACC_INTERFACE: u16 = 0x0200;
    const ACC_ABSTRACT: u16 = 0x0400;
    const ACC_ANNOTATION: u16 = 0x2000;
    const ACC_ENUM: u16 = 0x4000;

    let pool = ir.constant_pool();
    let mut found_type_switch = false;
    let mut seed_classes: Vec<Vec<u8>> = Vec::new();
    let mut cast_or_instanceof_classes: Vec<Vec<u8>> = Vec::new();
    for instruction in &code.instructions {
        let Some(cp_index) = instruction.constant_pool_index else {
            continue;
        };
        if instruction.opcode == INVOKEDYNAMIC {
            let Ok(entry) = cp_entry(pool, cp_index) else {
                continue;
            };
            let CpEntryKind::InvokeDynamic {
                bootstrap_method_attr_index,
                name,
                descriptor,
                ..
            } = &entry.kind
            else {
                continue;
            };
            if name.0 != TYPE_SWITCH_NAME || descriptor.0 != TYPE_SWITCH_SITE_DESC {
                continue;
            }
            let Some(row) = rows.get(usize::from(*bootstrap_method_attr_index)) else {
                continue;
            };
            let Ok(handle) = cp_entry(pool, row.method_ref) else {
                continue;
            };
            let CpEntryKind::MethodHandle {
                reference_kind,
                reference_index,
            } = &handle.kind
            else {
                continue;
            };
            if *reference_kind != REF_INVOKE_STATIC {
                continue;
            }
            let Ok(method) = cp_entry(pool, *reference_index) else {
                continue;
            };
            let CpEntryKind::MethodRef {
                owner,
                name: bsm_name,
                descriptor: bsm_desc,
                ..
            } = &method.kind
            else {
                continue;
            };
            if owner.0 != SWITCH_BOOTSTRAPS
                || bsm_name.0 != TYPE_SWITCH_NAME
                || bsm_desc.0 != TYPE_SWITCH_BSM_DESC
            {
                continue;
            }
            found_type_switch = true;
            for arg_idx in &row.arguments {
                if let Ok(arg) = cp_entry(pool, *arg_idx)
                    && let CpEntryKind::Class { name, .. } = &arg.kind
                {
                    seed_classes.push(name.0.clone());
                }
            }
        } else if (instruction.opcode == CHECKCAST || instruction.opcode == INSTANCEOF)
            && let Ok(entry) = cp_entry(pool, cp_index)
            && let CpEntryKind::Class { name, .. } = &entry.kind
        {
            cast_or_instanceof_classes.push(name.0.clone());
        }
    }
    if !found_type_switch {
        return Ok(Ok((Vec::new(), Vec::new())));
    }

    let mut selector_candidates: Vec<Vec<u8>> = Vec::new();
    if let Ok(parsed_desc) = descriptor_facts(&decl.descriptor().0, DescriptorKind::Method) {
        for param in parsed_desc.parameters() {
            if let Some(name) = param.object_name()
                && name.0 != OBJECT_CLASS
                && !selector_candidates.contains(&name.0)
            {
                selector_candidates.push(name.0.clone());
            }
        }
    }

    let loader = request.environment.runtime.load_domain.loader.clone();
    let mut demand_execution = ExecutionReport::Complete {
        usage: budget.usage(),
    };
    let mut demand_stopped: Option<DependencyProofFailure> = None;

    type DemandedClassRead<R> =
        DependencyProofResult<Option<(jarde_jvm::resolver::ResolvedMemberRef, R)>>;

    let mut demand_class = |host: &mut H,
                            owner: &[u8],
                            dependencies: &mut Vec<ArtifactDependency>,
                            budget: &mut Budget|
     -> Result<DemandedClassRead<H::ClassRead>> {
        let selected = match host.resolve_dependency_binding(
            super::DependencyBindingQuery {
                loader: &loader,
                enclosing: Some(&request.method),
                owner,
            },
            &mut demand_execution,
            Some(&mut demand_stopped),
            Some(dependencies),
            budget,
        ) {
            Ok(selected) => selected,
            Err(error) if ends_the_request(&stop_execution(&error, budget)) => {
                host.on_raw_stop_error(&error);
                return Ok(Err(DependencyProofFailure::Error(error)));
            }
            Err(error) => return Err(error),
        };
        if let Some(stop) = demand_stopped.take() {
            return Ok(Err(stop));
        }
        match selected {
            DependencyResult::Found(found) => Ok(Ok(Some(found))),
            DependencyResult::Missing | DependencyResult::Ambiguous | DependencyResult::Unknown => {
                Ok(Ok(None))
            }
        }
    };

    let mut visited: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut worklist: VecDeque<(Vec<u8>, usize)> = VecDeque::new();
    let enqueue = |name: &[u8],
                   depth: usize,
                   visited: &mut BTreeSet<Vec<u8>>,
                   worklist: &mut VecDeque<(Vec<u8>, usize)>| {
        if name.is_empty()
            || name.starts_with(b"[")
            || name == OBJECT_CLASS
            || depth > MAX_RECORD_PATTERN_DEMAND_DEPTH
            || visited.len() >= MAX_RECORD_PATTERN_DEMAND_CLASSES
        {
            return;
        }
        if visited.insert(name.to_vec()) {
            worklist.push_back((name.to_vec(), depth));
        }
    };
    for cls in seed_classes.into_iter().chain(cast_or_instanceof_classes) {
        enqueue(&cls, 0, &mut visited, &mut worklist);
    }

    let mut record_targets: Vec<RecordPatternTargetInput> = Vec::new();
    while let Some((cls, depth)) = worklist.pop_front() {
        if let Err(error) = budget.poll() {
            if ends_the_request(&stop_execution(&error, budget)) {
                host.on_raw_stop_error(&error);
                return Ok(Err(DependencyProofFailure::Error(error)));
            }
            return Err(error);
        }
        let Some((binding, read)) = (match demand_class(host, &cls, dependencies, budget)? {
            Ok(found) => found,
            Err(stop) => return Ok(Err(stop)),
        }) else {
            continue;
        };
        let facts = host.read_facts(&read);
        let bytes = host.read_bytes(&read);
        if facts.this_class.raw().0 != cls
            || facts.access_flags & ACC_FINAL == 0
            || facts.access_flags & (ACC_INTERFACE | ACC_ABSTRACT | ACC_ANNOTATION | ACC_ENUM) != 0
            || !facts
                .super_class
                .as_ref()
                .is_some_and(|super_cls| super_cls.raw().0 == RECORD_SUPER)
        {
            continue;
        }
        if facts
            .attributes
            .iter()
            .filter(|attr| attr.name.raw().0 == b"Record")
            .count()
            != 1
        {
            continue;
        }
        let parsed_class = match class_facts(bytes, budget) {
            Ok(parsed) => parsed,
            Err(error) if ends_the_request(&stop_execution(&error, budget)) => {
                host.on_raw_stop_error(&error);
                return Ok(Err(DependencyProofFailure::Error(error)));
            }
            Err(_) => continue,
        };
        let modern = match modern_facts(bytes, &parsed_class, OutputLevel::Java8, budget) {
            Ok(modern) => modern,
            Err(error) if ends_the_request(&stop_execution(&error, budget)) => {
                host.on_raw_stop_error(&error);
                return Ok(Err(DependencyProofFailure::Error(error)));
            }
            Err(_) => continue,
        };
        let Some(record_facts) = modern.record else {
            continue;
        };
        let mut seen_names: BTreeSet<&[u8]> = BTreeSet::new();
        let mut components: Vec<RecordPatternComponentInput> =
            Vec::with_capacity(record_facts.components.len());
        let mut nested_types: Vec<Vec<u8>> = Vec::new();
        let mut valid_record = true;
        for comp in &record_facts.components {
            if comp.name.0.is_empty()
                || comp.descriptor.0.is_empty()
                || !seen_names.insert(comp.name.0.as_slice())
            {
                valid_record = false;
                break;
            }
            let Ok(field_desc) = descriptor_facts(&comp.descriptor.0, DescriptorKind::Field) else {
                valid_record = false;
                break;
            };
            let mut accessor_desc = Vec::with_capacity(comp.descriptor.0.len() + 2);
            accessor_desc.extend_from_slice(b"()");
            accessor_desc.extend_from_slice(&comp.descriptor.0);
            let has_accessor = facts.methods.iter().any(|method| {
                method.name.raw().0 == comp.name.0
                    && method.descriptor.raw().0 == accessor_desc
                    && (method.access_flags & ACC_PUBLIC != 0)
                    && (method.access_flags & (ACC_STATIC | ACC_ABSTRACT) == 0)
            });
            if !has_accessor {
                valid_record = false;
                break;
            }
            if let Some(inner) = field_desc.single().and_then(|s| s.object_name()) {
                nested_types.push(inner.0.clone());
            }
            components.push(RecordPatternComponentInput {
                name: comp.name.clone(),
                descriptor: comp.descriptor.clone(),
            });
        }
        if !valid_record {
            continue;
        }
        record_targets.push(RecordPatternTargetInput {
            definition: Some(binding.definition.clone()),
            class_name: JvmBytes(cls),
            components,
        });
        for nested in nested_types {
            enqueue(&nested, depth + 1, &mut visited, &mut worklist);
        }
    }

    let mut sealed_selectors: Vec<SealedSelectorInput> = Vec::new();
    for sel in selector_candidates {
        if let Err(error) = budget.poll() {
            if ends_the_request(&stop_execution(&error, budget)) {
                host.on_raw_stop_error(&error);
                return Ok(Err(DependencyProofFailure::Error(error)));
            }
            return Err(error);
        }
        let Some((binding, read)) = (match demand_class(host, &sel, dependencies, budget)? {
            Ok(found) => found,
            Err(stop) => return Ok(Err(stop)),
        }) else {
            continue;
        };
        let facts = host.read_facts(&read);
        let bytes = host.read_bytes(&read);
        if facts.this_class.raw().0 != sel
            || facts.access_flags & ACC_ABSTRACT == 0
            || facts.access_flags & (ACC_FINAL | ACC_ENUM | ACC_ANNOTATION) != 0
            || facts
                .attributes
                .iter()
                .filter(|attr| attr.name.raw().0 == b"PermittedSubclasses")
                .count()
                != 1
        {
            continue;
        }
        let parsed_class = match class_facts(bytes, budget) {
            Ok(parsed) => parsed,
            Err(error) if ends_the_request(&stop_execution(&error, budget)) => {
                host.on_raw_stop_error(&error);
                return Ok(Err(DependencyProofFailure::Error(error)));
            }
            Err(_) => continue,
        };
        let modern = match modern_facts(bytes, &parsed_class, OutputLevel::Java8, budget) {
            Ok(modern) => modern,
            Err(error) if ends_the_request(&stop_execution(&error, budget)) => {
                host.on_raw_stop_error(&error);
                return Ok(Err(DependencyProofFailure::Error(error)));
            }
            Err(_) => continue,
        };
        let Some(permitted_facts) = modern.permitted_subclasses else {
            continue;
        };
        if permitted_facts.permitted.is_empty() {
            continue;
        }
        let sel_is_interface = facts.access_flags & ACC_INTERFACE != 0;
        let mut seen_permitted: BTreeSet<&[u8]> = BTreeSet::new();
        let mut all_valid = true;
        for sub in &permitted_facts.permitted {
            if sub.0.is_empty()
                || sub.0.starts_with(b"[")
                || sub.0 == sel
                || !seen_permitted.insert(sub.0.as_slice())
            {
                all_valid = false;
                break;
            }
            let Some((_, sub_read)) = (match demand_class(host, &sub.0, dependencies, budget)? {
                Ok(found) => found,
                Err(stop) => return Ok(Err(stop)),
            }) else {
                all_valid = false;
                break;
            };
            let sub_facts = host.read_facts(&sub_read);
            let directly_subtypes = if sel_is_interface {
                sub_facts
                    .interfaces
                    .iter()
                    .any(|iface| iface.raw().0 == sel)
            } else {
                sub_facts
                    .super_class
                    .as_ref()
                    .is_some_and(|sup| sup.raw().0 == sel)
            };
            if sub_facts.this_class.raw().0 != sub.0 || !directly_subtypes {
                all_valid = false;
                break;
            }
        }
        if !all_valid {
            continue;
        }
        sealed_selectors.push(SealedSelectorInput {
            definition: Some(binding.definition.clone()),
            selector_class: JvmBytes(sel),
            permitted_subtypes: permitted_facts.permitted,
        });
    }

    record_targets.sort_by(|a, b| a.class_name.0.cmp(&b.class_name.0));
    sealed_selectors.sort_by(|a, b| a.selector_class.0.cmp(&b.selector_class.0));
    Ok(Ok((record_targets, sealed_selectors)))
}

/// Request, callee class access, and evidence selection for one method recovery run.
pub struct MethodRecoveryCall<'a> {
    pub request: &'a MethodAnalysisRequest,
    pub callee_class: CalleeClass<'a>,
    pub evidence: &'a RecoveryEvidenceRequest,
}

/// Present one analyzed method body through `jarde-java`'s full proof and artifact-binding
/// pipeline, returning both the recovered method unit and any same-run class-source sidecars.
pub fn recover_method_unit<'a, 'p, H, P>(
    host: &mut H,
    call: MethodRecoveryCall<'_>,
    analyzed: MethodIrAnalysis,
    options: MethodRecoveryOptions<'_>,
    shared_port: Option<&mut P>,
    budget: &mut Budget,
) -> Result<(RecoveredMethodUnit, ClassSourceCandidates)>
where
    H: MethodRecoveryHostPort<'a>,
    P: RecoveryFactPort<Error = DependencyProofFailure>,
{
    let MethodRecoveryCall {
        request,
        callee_class,
        evidence,
    } = call;
    let mut facts = recovery_facts(
        analyzed.ir().declaration(),
        analyzed.ir().code(),
        &request.method,
    );
    if let Some(parameters) = options.method_parameters
        && analyzed
            .ir()
            .code()
            .is_some_and(|code| matches!(code.debug(), LocalDebugTable::Absent))
    {
        facts = facts.with_debug_locals(
            parameters
                .iter()
                .map(|parameter| DebugLocal::named_raw(parameter.slot, parameter.name.clone()))
                .collect(),
        );
    }
    let profile = options.source_target;
    let driver_stopped = ends_the_request(&analyzed.report().execution);
    let candidates = if driver_stopped {
        None
    } else {
        named_callee_candidates(analyzed.ir())
    };
    let mut ordinal = match &callee_class {
        CalleeClass::Prepared(prepared) => member_ordinal(prepared, &request.method),
        _ => None,
    };
    let callees = match (&callee_class, &candidates) {
        (_, None) => None,
        (CalleeClass::Prepared(prepared), Some(candidates)) => Some(
            host.read_prepared_named_callees(request, candidates, prepared, analyzed.ir(), budget)?,
        ),
        (CalleeClass::Read(read), Some(candidates)) => {
            host.on_class_prepared();
            let prepared = PreparedClass::prepare(read, budget)?;
            ordinal = member_ordinal(&prepared, &request.method);
            Some(host.read_prepared_named_callees(
                request,
                candidates,
                &prepared,
                analyzed.ir(),
                budget,
            )?)
        }
        (CalleeClass::None, Some(candidates)) => {
            Some(host.read_named_callees(request, candidates, budget)?)
        }
    };
    let mut dependencies = Vec::new();
    if !driver_stopped {
        for read in &analyzed.report().reads {
            note_recovery_dependency(&mut dependencies, &read.loader, &read.definition, budget)?;
        }
        for dependency in options.dependency_inputs {
            note_recovery_dependency(
                &mut dependencies,
                &dependency.loader,
                &dependency.definition,
                budget,
            )?;
        }
    }
    let members = callees.as_ref().map(member_table);
    let member_inner_targets = match options.assembly_context.filter(|_| !driver_stopped) {
        Some(caller) => {
            let mut target_port = DriverMethodQueryPort {
                host,
                _marker: std::marker::PhantomData,
            };
            read_class_source_member_inner_targets(
                &mut target_port,
                &request.method,
                analyzed.ir(),
                caller,
                &mut dependencies,
                budget,
            )?
        }
        None => Vec::new(),
    };
    let proofs = if driver_stopped {
        Err(DependencyProofFailure::Report {
            execution: Box::new(analyzed.report().execution.clone()),
            diagnostics: analyzed.report().diagnostics.clone(),
        })
    } else {
        let base_proofs = if let Some(port) = shared_port {
            supply_recovery_proofs(
                port,
                host,
                request,
                &analyzed,
                options.include_class_source_candidates,
                &mut dependencies,
                budget,
            )
        } else {
            let mut port = match &callee_class {
                CalleeClass::Prepared(class) => host.open_fact_port(
                    Some(&request.method),
                    Some((class, &request.method.owner)),
                    None,
                )?,
                CalleeClass::Read(read) => host.open_fact_port(
                    Some(&request.method),
                    None,
                    Some((analyzed.ir(), Some(read))),
                )?,
                CalleeClass::None => {
                    host.open_fact_port(Some(&request.method), None, Some((analyzed.ir(), None)))?
                }
            };
            supply_recovery_proofs(
                &mut port,
                host,
                request,
                &analyzed,
                options.include_class_source_candidates,
                &mut dependencies,
                budget,
            )
        };
        match base_proofs {
            Ok((
                interface_super_calls,
                reference_overload_calls,
                superclass_field_writes,
                reference_relations,
                declared_types,
            )) => {
                let direct_super_result: DependencyProofResult<Vec<DirectSuperInitCallInput>> =
                    if declared_types.0.is_none()
                        && request.method.name.0 == b"<init>"
                        && let Some(direct_super) = options.direct_generic_superclass
                    {
                        match prove_direct_super_init_calls(analyzed.ir(), direct_super, budget) {
                            Ok(calls) => {
                                if !calls.is_empty() {
                                    match note_recovery_dependency(
                                        &mut dependencies,
                                        &direct_super.parent_loader,
                                        &direct_super.parent_definition,
                                        budget,
                                    ) {
                                        Ok(()) => Ok(calls),
                                        Err(error) => Err(DependencyProofFailure::Error(error)),
                                    }
                                } else {
                                    Ok(calls)
                                }
                            }
                            Err(error) => Err(DependencyProofFailure::Error(error)),
                        }
                    } else {
                        Ok(Vec::new())
                    };
                match direct_super_result {
                    Ok(direct_super_init_calls) => match read_java21_pattern_switch_inputs(
                        host,
                        request,
                        analyzed.ir(),
                        profile,
                        &mut dependencies,
                        budget,
                    )? {
                        Ok((record_pattern_targets, sealed_selectors)) => Ok(MethodPrebodyProofs {
                            interface_super_calls,
                            reference_overload_calls,
                            superclass_field_writes,
                            reference_relations,
                            declared_types,
                            direct_super_init_calls,
                            record_pattern_targets,
                            sealed_selectors,
                        }),
                        Err(stop) => Err(stop),
                    },
                    Err(stop) => Err(stop),
                }
            }
            Err(stop) => Err(stop),
        }
    };
    let MethodPrebodyProofs {
        interface_super_calls,
        reference_overload_calls,
        superclass_field_writes,
        reference_relations,
        declared_types,
        direct_super_init_calls,
        record_pattern_targets,
        sealed_selectors,
    } = match proofs {
        Ok(proved) => proved,
        Err(DependencyProofFailure::Error(error))
            if !ends_the_request(&stop_execution(&error, budget)) =>
        {
            host.on_raw_stop_error(&error);
            return Err(error);
        }
        Err(stopped) => {
            host.on_method_proof_stop(
                &request.method,
                &analyzed.report().execution,
                budget,
                &stopped,
            );
            let reason = stopped.recovery_reason();
            host.on_dependency_stop_consumed(budget, &stopped);
            let (execution, diagnostics) =
                stopped.into_execution(budget, Some(definition_provenance(&request.method.owner)));
            let stopped_request = RecoveryRequest::new(
                analyzed.ir(),
                &facts,
                profile,
                request.environment.runtime.profile.clone(),
            )
            .with_evidence(evidence.clone());
            let mut recovery =
                stopped_before_recovery(&stopped_request, reason, execution, diagnostics);
            recovery.input_origin = RecoveryInputOrigin::SelectedReads;
            host.on_pending_recovery(&request.method, &recovery);
            let analysis = analyzed.report();
            host.on_recovery_presented_run();
            host.on_owned_records(
                1 + u64::try_from(analysis.stages.len()).unwrap_or(u64::MAX)
                    + u64::try_from(analysis.reads.len()).unwrap_or(u64::MAX)
                    + u64::try_from(analysis.diagnostics.len()).unwrap_or(u64::MAX),
            );
            return Ok((
                RecoveredMethodUnit {
                    analysis: analysis.clone(),
                    recovery,
                    callees: callees.map(|read| read.without_read_details()),
                    facts,
                },
                ClassSourceCandidates::default(),
            ));
        }
    };
    host.on_proof_stage(ClassProofStage::BodyRecovery, &request.method, budget);
    let analysis = analyzed.report();
    let subject = ArtifactSubject::new(
        analysis.method.clone(),
        ordinal,
        analysis.environment_identity.clone(),
    )
    .with_recovery_implementation(host.implementation_id())
    .with_dependencies(dependencies);
    let mut projection_types = Vec::new();
    if let Some(context) = options.assembly_context {
        for row in &context.resolved_inner_classes {
            budget.charge(CountedBudgetDimension::AnalysisSteps, 1)?;
            budget.charge(
                CountedBudgetDimension::IrItems,
                1 + u64::from(row.outer_class.is_some()),
            )?;
            projection_types.push(row.class.as_slice());
            if let Some(outer) = &row.outer_class {
                projection_types.push(outer.as_slice());
            }
        }
    }
    let is_init_method = request.method.name.0 == b"<init>";
    let request = RecoveryRequest::new(
        analyzed.ir(),
        &facts,
        profile,
        request.environment.runtime.profile.clone(),
    )
    .with_projection_types(&projection_types)
    .with_evidence(evidence.clone())
    .with_subject(subject.clone())
    .with_member_inner_targets(&member_inner_targets)
    .with_interface_super_calls(&interface_super_calls)
    .with_reference_overload_calls(&reference_overload_calls)
    .with_reference_relations(&reference_relations)
    .with_record_pattern_targets(&record_pattern_targets)
    .with_sealed_selectors(&sealed_selectors)
    .with_pool_spelled_members(
        options.pool_spelled_members
            || matches!(
                request.environment.runtime.load_domain.roots.as_slice(),
                [LoadRoot::StandaloneClass { .. }]
            ),
    );
    let request = match &declared_types {
        (Some(types), _) => request.with_declared_types(types),
        (None, Some(cause)) => request.with_declared_types_cause(*cause),
        (None, None) => request,
    };
    let request = if declared_types.0.is_none() && is_init_method {
        request.with_direct_super_init_calls(&direct_super_init_calls)
    } else {
        request
    };
    let request = request.with_superclass_field_writes(&superclass_field_writes);
    let request = if let Some(target) = options.static_member_target {
        attach_static_member_target(request, target)
    } else {
        request
    };
    let request = if let Some(target) = options.typed_functional_target {
        request.with_typed_functional_target(target)
    } else {
        request
    };
    let request = match &members {
        Some(members) => request.with_members(members),
        None => request,
    };
    let java_selection = if evidence.kinds().next().is_some() {
        evidence.clone().without_expected_artifact()
    } else {
        evidence.clone()
    };
    let request = request.with_evidence(java_selection);
    let verified = VerifiedRecoveryRequest::try_from_analysis(&analyzed, request)?;
    let mut committed_artifact = None;
    let mut publication_gate = |text: &str, configuration: ArtifactConfiguration| {
        let binding = ArtifactBinding::of(&subject, &profile, text, configuration);
        let artifact = RecoveryArtifact::of(binding, evidence.expected_artifact());
        let publish = artifact.attaches();
        committed_artifact = Some(artifact);
        publish
    };
    let prove_anonymous_constructor =
        options.retain_all_method_asts && verified.preview().facts.method().name() == "<init>";
    let (mut recovery, class_source_candidates) = if options.include_class_source_candidates {
        let result = verified.recover_class(
            budget,
            ClassSourceOptions {
                prove_generic_return: options.prove_generic_return
                    || !member_inner_targets.is_empty()
                    || options.static_member_target.is_some(),
                collect_enum_constructor_candidates: options.capture_enum_constructor_ast,
                ast_retention: if options.retain_all_method_asts {
                    ClassSourceAstRetention::All
                } else if options.retain_generic_call_asts {
                    ClassSourceAstRetention::GenericCalls
                } else {
                    ClassSourceAstRetention::Required
                },
                prove_empty_constructor: prove_anonymous_constructor,
            },
            Some(&mut publication_gate),
        );
        (result.report, result.candidates)
    } else {
        (
            verified.recover_method_verified(budget, Some(&mut publication_gate)),
            ClassSourceCandidates::default(),
        )
    };
    recovery.input_origin = RecoveryInputOrigin::SelectedReads;
    recovery
        .evidence
        .record_expected_artifact(evidence.expected_artifact().cloned());
    if !recovery.produced() {
        recovery.artifact = RecoveryArtifact::not_produced(evidence.expected_artifact());
    }
    if recovery.produced()
        && let Some(artifact) = committed_artifact
    {
        if let (Some(code), Some(message)) =
            (artifact.agreement().code(), artifact.agreement().refusal())
        {
            recovery.diagnostics.push(jarde_reader::model::Diagnostic {
                code: code.into(),
                severity: jarde_reader::model::DiagnosticSeverity::Warning,
                message: message.into(),
                provenance: None,
            });
        }
        recovery.artifact = artifact;
    }
    let publish_read_details = evidence.requests(RecoveryEvidenceKind::ReadDetails)
        && recovery.produced()
        && recovery.artifact.attaches();
    let callees = match callees {
        None => None,
        Some(read) if publish_read_details => {
            host.on_read_detail_records(read.detail_records());
            Some(read)
        }
        Some(read) => Some(read.without_read_details()),
    };
    if publish_read_details {
        recovery.read_details_materialized();
    }
    let analysis = analyzed.report();
    host.on_recovery_presented_run();
    host.on_owned_records(
        1 + u64::try_from(analysis.stages.len()).unwrap_or(u64::MAX)
            + u64::try_from(analysis.reads.len()).unwrap_or(u64::MAX)
            + u64::try_from(analysis.diagnostics.len()).unwrap_or(u64::MAX),
    );
    Ok((
        RecoveredMethodUnit {
            analysis: analysis.clone(),
            recovery,
            callees,
            facts,
        },
        class_source_candidates,
    ))
}

pub(crate) struct PreparedMemberCall<'a> {
    pub(crate) source_target: SourceTarget,
    pub(crate) request: &'a MethodAnalysisRequest,
    pub(crate) prepared: &'a PreparedClass<'a>,
    pub(crate) assembly_context: &'a ClassSourceAssemblyContext,
    pub(crate) method_index: u64,
    pub(crate) method_parameters: Option<&'a [ProvedMethodParameter]>,
    pub(crate) evidence: &'a RecoveryEvidenceRequest,
}

pub(crate) fn recover_prepared_member<'a, H, P>(
    host: &mut H,
    call: PreparedMemberCall<'_>,
    options: PreparedMemberOptions<'_, '_, P>,
    budget: &mut Budget,
) -> Result<PreparedMemberRecovery>
where
    H: MethodRecoveryHostPort<'a>,
    P: RecoveryFactPort<Error = DependencyProofFailure>,
{
    let PreparedMemberCall {
        source_target,
        request,
        prepared,
        assembly_context,
        method_index,
        method_parameters,
        evidence,
    } = call;
    let analyzed = host.analyze_prepared_method_ir(prepared, request, budget)?;
    let typed_functional_target = options.typed_functional_kind.and_then(|kind| {
        let code = analyzed.ir().code()?;
        if code.stopped_at.is_some()
            || code.exception_handler_count != 0
            || !code.exception_handlers.is_empty()
        {
            return None;
        }
        let instructions = code.instructions.as_slice();
        let site = match instructions {
            [site, returned] if site.opcode == 0xba && returned.opcode == 0xb0 => site,
            [receiver, site, returned]
                if receiver.opcode == 0x2a
                    && receiver.bci == 0
                    && site.opcode == 0xba
                    && returned.opcode == 0xb0 =>
            {
                site
            }
            _ => return None,
        };
        if site.bci.checked_add(site.width) != instructions.last().map(|last| last.bci) {
            return None;
        }
        Some(FunctionalTargetInput {
            kind,
            use_site: site.bci,
            site_cp: site.constant_pool_index?,
        })
    });
    let array_helper_uses = if options.array_helper_census_needed {
        scan_array_helper_uses(
            analyzed.ir(),
            options.capture_array_helper_use_table,
            budget,
        )?
    } else {
        None
    };
    options.fact_port.set_enclosing(Some(&request.method));
    let member_uses = if options.capture_member_uses {
        options.fact_port.scan_member_uses(
            analyzed.ir(),
            options.capture_member_use_bootstrap,
            options.retain_generic_call_asts,
            budget,
        )?
    } else {
        None
    };
    let enum_code_candidate = if options.capture_enum_group_code {
        capture_method_code(method_index, &request.method, analyzed.ir(), budget)?
    } else {
        None
    };
    let integer_constant_ast = options.capture_integer_constant_asts
        && analyzed.ir().code().is_some_and(|code| {
            code.instructions.iter().any(|instruction| {
                matches!(instruction.opcode, 0xaa | 0xab)
                    || (request.method.name.0 != b"<init>"
                        && request.method.name.0 != b"<clinit>"
                        && request.method.descriptor.0.ends_with(b")[I")
                        && instruction.opcode == 0xbc)
            })
        });
    if analyzed.ir().code().is_some() {
        host.on_body_decoded();
    }
    let retain_all_method_asts = options.capture_anonymous_child_asts
        || options.array_helper_census_needed
        || options.capture_assert_asts
        || ((options.capture_instance_array_ctor_asts || options.capture_record_ctor_ast)
            && request.method.name.0 == b"<init>")
        || integer_constant_ast;
    let (recovered, class_source_candidates) = recover_method_unit(
        host,
        MethodRecoveryCall {
            request,
            callee_class: CalleeClass::Prepared(prepared),
            evidence,
        },
        analyzed,
        MethodRecoveryOptions {
            source_target,
            assembly_context: Some(assembly_context),
            static_member_target: options.static_member_target,
            typed_functional_target,
            method_parameters,
            include_class_source_candidates: true,
            prove_generic_return: options.prove_generic_return,
            capture_enum_constructor_ast: options.capture_enum_constructor_ast,
            retain_all_method_asts,
            retain_generic_call_asts: options.retain_generic_call_asts,
            pool_spelled_members: false,
            dependency_inputs: options.dependency_inputs,
            direct_generic_superclass: options.direct_generic_superclass,
        },
        Some(options.fact_port),
        budget,
    )?;
    let mut internal_candidates = class_source_candidates;
    let initializer = internal_candidates.initializer.take();
    let enum_constructor = internal_candidates.enum_constructor.take();
    let bridge = internal_candidates.bridge.take();
    let enum_switches = internal_candidates.enum_switches.take();
    let enum_switch_field_uses = internal_candidates.enum_switch_field_uses.take();
    let generic_return = internal_candidates.generic_return.take();
    let generic_constructor = internal_candidates.generic_constructor.take();
    let anonymous_allocations = internal_candidates.anonymous_allocations.take();
    let ast = internal_candidates.ast.take();
    let declared_ast = internal_candidates.declared_ast.take();
    let proved_direct_super_inits =
        std::mem::take(&mut internal_candidates.proved_direct_super_inits);
    let enum_constructor = enum_constructor.filter(|candidate| {
        candidate.complete
            && candidate.member.as_ref() == Some(&request.method)
            && matches!(
                &recovered.analysis.execution,
                ExecutionReport::Complete { .. }
            )
            && matches!(
                &recovered.recovery.execution,
                ExecutionReport::Complete { .. }
            )
    });
    Ok(PreparedMemberRecovery {
        recovered,
        initializer,
        enum_constructor,
        bridge,
        enum_switches,
        internal_candidates,
        array_helper_uses,
        enum_switch_field_uses,
        member_uses,
        generic_return,
        typed_functional_target,
        generic_constructor,
        anonymous_allocations,
        ast,
        declared_ast,
        enum_code: enum_code_candidate,
        proved_direct_super_inits,
    })
}
