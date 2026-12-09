//! Request-local fact supply for Java recovery.

use std::collections::{HashMap, hash_map::Entry};
use std::mem;

#[cfg(test)]
use jarde_java::artifact::ArtifactDependency;
use jarde_java::port::{
    CensusConsumer, CensusMemberRefHit, CensusOperation, CensusOwnerHit, CensusOwnerTarget,
    ClassScopeCensusPort, DeclarationCensusOutcome, DependencyProofFailure, DependencyResult,
    ExternalMentionOutcome, FactPortEffects, MemberUseScan, OwnerCensusOutcome, OwnerCensusScan,
    RecoveryFactPort, RecoveryHeaders, ReferenceClassHeader, scan_member_uses,
};
use jarde_jvm::engine::{
    HeaderDemandOutcome, HeaderDemandReport, HeaderDemandScope, SelectedHeader,
};
use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::AnalysisStage;
use jarde_jvm::method_ir::{MethodIr, MethodIrAnalysis};
use jarde_jvm::resolver::{
    DeclarationRefQuery, HeaderRead, ReadReason, ReferenceUse, ResolutionAnalysis,
    ResolvedMemberRef,
};
use jarde_query::query::{
    ConsumerKind, ConsumerSchema, QueryAnalysis, QueryRelation, QueryRequest, QueryTarget,
    XrefCertainty, XrefOperation, XrefTarget,
};
use jarde_query::xref::{
    CandidateFilter, ScanReadPolicy, scan_candidates_with_policy_and_prefilter,
};
use jarde_reader::artifact::{ArtifactSnapshot, EntryReadMode};
use jarde_reader::budget::Budget;
use jarde_reader::error::Result as ReaderResult;
use jarde_reader::model::{
    CoverageState, Diagnostic, ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId,
    Provenance, SnapshotId, SymbolRef,
};
use jarde_reader::prepared::{PreparedClass, PreparedClassRead};
use jarde_reader::view::{LoadRoot, LoaderId, PhysicalScope};

use crate::facade::{
    ExactCensusIndex, dependency_resolution, ends_the_request, error_ends_the_request,
    merge_execution, note_recovery_dependency, stop_diagnostic, stop_execution,
};

type ProofResult<T> = Result<T, DependencyProofFailure>;

/// The class facts the enclosing operation already holds. The scope still elects a definition.
pub(crate) enum FactPortClass<'a> {
    Driver {
        ir: &'a MethodIr,
        read: Option<&'a PreparedClassRead>,
    },
    Prepared {
        class: &'a PreparedClass<'a>,
        definition: &'a PhysicalDefinitionId,
    },
}

impl<'a> FactPortClass<'a> {
    fn bytes_for(&self, definition: &PhysicalDefinitionId) -> Option<&'a [u8]> {
        match self {
            Self::Prepared {
                class,
                definition: prepared,
            } if *prepared == definition => Some(class.bytes()),
            Self::Driver {
                ir,
                read: Some(read),
            } if ir.declaration()?.identity().owner == *definition
                && read.location == definition.location
                && read.class_bytes == definition.class_bytes =>
            {
                Some(read.bytes())
            }
            _ => None,
        }
    }

    fn prepared_for(&self, definition: &PhysicalDefinitionId) -> Option<&'a PreparedClass<'a>> {
        match self {
            Self::Prepared {
                class,
                definition: prepared,
            } if *prepared == definition => Some(class),
            _ => None,
        }
    }
}

#[derive(Eq, Hash, PartialEq)]
struct MemberIrDemand {
    loader: LoaderId,
    member: PhysicalMethodId,
    stages: Vec<AnalysisStage>,
}

fn effects_check_active(effects: &FactPortEffects) -> ProofResult<()> {
    match &effects.stop {
        Some(stop) => Err(stop.clone()),
        None => Ok(()),
    }
}

fn effects_merge_execution(effects: &mut FactPortEffects, incoming: ExecutionReport) {
    match &mut effects.execution {
        Some(execution) => merge_execution(execution, incoming),
        None => effects.execution = Some(incoming),
    }
}

fn effects_note_report(
    effects: &mut FactPortEffects,
    execution: &ExecutionReport,
    diagnostics: &[Diagnostic],
) {
    if ends_the_request(execution) {
        effects
            .stop
            .get_or_insert_with(|| DependencyProofFailure::Report {
                execution: Box::new(execution.clone()),
                diagnostics: diagnostics.to_vec(),
            });
    }
    effects_merge_execution(effects, execution.clone());
}

fn effects_track_error<T>(
    effects: &mut FactPortEffects,
    result: ReaderResult<T>,
    budget: &Budget,
) -> ProofResult<T> {
    result.map_err(|error| {
        let execution = stop_execution(&error, budget);
        let failure = DependencyProofFailure::Error(error);
        if ends_the_request(&execution) {
            effects.stop.get_or_insert_with(|| failure.clone());
            effects_merge_execution(effects, execution);
        }
        failure
    })
}

fn effects_note_inputs(
    effects: &mut FactPortEffects,
    reads: &[HeaderRead],
    mut selected: Option<(&LoaderId, &PhysicalDefinitionId)>,
    budget: &mut Budget,
) -> ProofResult<()> {
    let result = (|| {
        for read in reads {
            if selected == Some((&read.loader, &read.definition)) {
                selected = None;
            }
            note_recovery_dependency(
                &mut effects.dependencies,
                &read.loader,
                &read.definition,
                budget,
            )?;
        }
        if let Some((loader, definition)) = selected {
            note_recovery_dependency(&mut effects.dependencies, loader, definition, budget)?;
        }
        Ok(())
    })();
    effects_track_error(effects, result, budget)
}

pub(crate) struct FactPortImpl<'a> {
    scope: HeaderDemandScope<'a>,
    environment: &'a ResolutionEnvironment,
    current_class: Option<FactPortClass<'a>>,
    enclosing: Option<PhysicalMethodId>,
    generic_headers: HashMap<(LoaderId, PhysicalDefinitionId), ReferenceClassHeader>,
    completed_ir: HashMap<MemberIrDemand, MethodIrAnalysis>,
    incomplete_ir: Option<MethodIrAnalysis>,
    effects: FactPortEffects,
}

impl<'a> FactPortImpl<'a> {
    pub(crate) fn open(
        content: &'a [ArtifactSnapshot],
        environment: &'a ResolutionEnvironment,
        enclosing: Option<&'a PhysicalMethodId>,
        current_class: Option<FactPortClass<'a>>,
    ) -> ReaderResult<Self> {
        Self::open_with_read_mode(
            content,
            environment,
            enclosing,
            current_class,
            EntryReadMode::Direct,
        )
    }

    pub(crate) fn open_with_read_mode(
        content: &'a [ArtifactSnapshot],
        environment: &'a ResolutionEnvironment,
        enclosing: Option<&'a PhysicalMethodId>,
        current_class: Option<FactPortClass<'a>>,
        read_mode: EntryReadMode,
    ) -> ReaderResult<Self> {
        let scope =
            HeaderDemandScope::open_with_read_mode(content, environment, enclosing, read_mode)?;
        let scope = match &current_class {
            Some(FactPortClass::Driver { ir, .. }) => scope.with_method_ir(ir),
            Some(FactPortClass::Prepared { class, definition }) => {
                scope.with_prepared_class(class, definition)?
            }
            None => scope,
        };
        Ok(Self {
            scope,
            environment,
            current_class,
            enclosing: enclosing.cloned(),
            generic_headers: HashMap::new(),
            completed_ir: HashMap::new(),
            incomplete_ir: None,
            effects: FactPortEffects::default(),
        })
    }

    /// Change the caller method within a class task without retaining its IR.
    pub(crate) fn set_enclosing(&mut self, enclosing: Option<&PhysicalMethodId>) {
        self.enclosing = enclosing.cloned();
    }

    /// Peek at established Signature facts for optional proof scheduling. A proof that consumes
    /// a selected definition demands it through the port so its input is recorded for the product.
    pub(crate) fn known_generic_from(
        &self,
        loader: &LoaderId,
        owner: &[u8],
    ) -> Option<&ReferenceClassHeader> {
        let selected = self.scope.known_header_from(loader, owner)?;
        self.generic_headers
            .get(&(selected.defining_loader, selected.definition))
    }

    /// Finish the current product and hand over its inputs, execution, and first stop. A bulk
    /// class task can reuse the selected facts for the next method under its own budget.
    pub(crate) fn take_effects(&mut self) -> FactPortEffects {
        mem::take(&mut self.effects)
    }

    fn selected_header(
        &mut self,
        loader: &LoaderId,
        owner: &[u8],
        budget: &mut Budget,
    ) -> ProofResult<DependencyResult<SelectedHeader>> {
        let report = self.demand_header(loader, owner, ReadReason::RequestedDefinition, budget)?;
        effects_check_active(&self.effects)?;
        if !matches!(report.execution, ExecutionReport::Complete { .. })
            || !report.environment_problems.is_empty()
        {
            return Ok(DependencyResult::Unknown);
        }
        Ok(match report.outcome {
            HeaderDemandOutcome::Found(selected) => DependencyResult::Found(selected),
            HeaderDemandOutcome::Missing { uncertain: false } => DependencyResult::Missing,
            HeaderDemandOutcome::Ambiguous { .. } => DependencyResult::Ambiguous,
            HeaderDemandOutcome::Missing { uncertain: true }
            | HeaderDemandOutcome::Unknown { .. } => DependencyResult::Unknown,
        })
    }

    fn project_header(
        &mut self,
        loader: &LoaderId,
        owner: &[u8],
        generic: bool,
        budget: &mut Budget,
    ) -> ProofResult<DependencyResult<ReferenceClassHeader>> {
        let selected = match self.selected_header(loader, owner, budget)? {
            DependencyResult::Found(selected) => selected,
            DependencyResult::Missing => return Ok(DependencyResult::Missing),
            DependencyResult::Ambiguous => return Ok(DependencyResult::Ambiguous),
            DependencyResult::Unknown => return Ok(DependencyResult::Unknown),
        };
        let key = (
            selected.defining_loader.clone(),
            selected.definition.clone(),
        );
        if let Some(header) = self.generic_headers.get(&key) {
            return Ok(DependencyResult::Found(header.clone()));
        }
        let mut header = ReferenceClassHeader::from_selected_header(&selected);
        if generic && header.generic_signatures.is_none() {
            let facts = &selected.facts;
            let bytes = selected
                .bytes()
                .or_else(|| self.current_class.as_ref()?.bytes_for(&selected.definition));
            let Some(bytes) = bytes else {
                return Ok(DependencyResult::Unknown);
            };
            let parsed = header.with_generic_signatures(
                bytes,
                &facts.attributes,
                &facts.constant_pool,
                budget,
            );
            header = match effects_track_error(&mut self.effects, parsed, budget) {
                Ok(header) => header,
                Err(_) if self.effects.stop.is_none() => return Ok(DependencyResult::Unknown),
                Err(stopped) => return Err(stopped),
            };
        }
        if header.generic_signatures.is_some() {
            self.generic_headers.insert(key, header.clone());
        }
        Ok(DependencyResult::Found(header))
    }
}

impl RecoveryHeaders for FactPortImpl<'_> {
    type Error = DependencyProofFailure;

    fn caller_loader(&self) -> &LoaderId {
        self.scope.caller_loader()
    }

    fn selected_from(
        &mut self,
        initiating_loader: &LoaderId,
        owner: &[u8],
        budget: &mut Budget,
    ) -> ProofResult<DependencyResult<ReferenceClassHeader>> {
        self.project_header(initiating_loader, owner, false, budget)
    }

    fn selected_generic_from(
        &mut self,
        initiating_loader: &LoaderId,
        owner: &[u8],
        budget: &mut Budget,
    ) -> ProofResult<DependencyResult<ReferenceClassHeader>> {
        self.project_header(initiating_loader, owner, true, budget)
    }

    fn resolve_member(
        &mut self,
        symbol: &SymbolRef,
        use_kind: ReferenceUse,
        budget: &mut Budget,
    ) -> ProofResult<DependencyResult<ResolvedMemberRef>> {
        effects_check_active(&self.effects)?;
        let resolved = self
            .scope
            .resolve_member(self.enclosing.as_ref(), symbol, use_kind, budget);
        let (report, support) = effects_track_error(&mut self.effects, resolved, budget)?;
        effects_note_report(&mut self.effects, &report.execution, &report.diagnostics);
        effects_check_active(&self.effects)?;
        // Binding support includes the headers already held by the scope.
        effects_note_inputs(&mut self.effects, &support, None, budget)?;
        Ok(match dependency_resolution(&report) {
            DependencyResult::Found(()) => report
                .resolved
                .map_or(DependencyResult::Unknown, DependencyResult::Found),
            DependencyResult::Missing => DependencyResult::Missing,
            DependencyResult::Ambiguous => DependencyResult::Ambiguous,
            DependencyResult::Unknown => DependencyResult::Unknown,
        })
    }

    fn platform_unprovided(&mut self, owner: &[u8], budget: &mut Budget) -> ProofResult<bool> {
        let loader = self.caller_loader().clone();
        Ok(matches!(
            self.selected_header(&loader, owner, budget)?,
            DependencyResult::Missing
        ))
    }
}

impl RecoveryFactPort for FactPortImpl<'_> {
    fn environment(&self) -> &ResolutionEnvironment {
        self.environment
    }

    fn demand_header(
        &mut self,
        initiating_loader: &LoaderId,
        owner: &[u8],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> ProofResult<HeaderDemandReport> {
        effects_check_active(&self.effects)?;
        let before = self.scope.confirmed_reads().len();
        let demanded = self
            .scope
            .demand_from_loader(initiating_loader, owner, reason, budget);
        let report = effects_track_error(&mut self.effects, demanded, budget)?;
        effects_note_report(&mut self.effects, &report.execution, &report.diagnostics);
        if self.effects.stop.is_none() {
            let selected = match &report.outcome {
                HeaderDemandOutcome::Found(header) => {
                    Some((&header.defining_loader, &header.definition))
                }
                _ => None,
            };
            effects_note_inputs(
                &mut self.effects,
                &self.scope.confirmed_reads()[before..],
                selected,
                budget,
            )?;
        }
        Ok(report)
    }

    fn demand_member_ir(
        &mut self,
        defining_loader: &LoaderId,
        member: &PhysicalMethodId,
        stages: &[AnalysisStage],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> ProofResult<&MethodIrAnalysis> {
        effects_check_active(&self.effects)?;
        effects_track_error(&mut self.effects, budget.poll(), budget)?;
        self.incomplete_ir = None;
        let demand = MemberIrDemand {
            loader: defining_loader.clone(),
            member: member.clone(),
            stages: AnalysisStage::ALL
                .into_iter()
                .filter(|stage| stages.contains(stage))
                .collect(),
        };
        // A repeat consumes the original run. Its read records keep the reason of that run.
        let analysis = match self.completed_ir.entry(demand) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let prepared = self
                    .current_class
                    .as_ref()
                    .and_then(|class| class.prepared_for(&member.owner));
                let demanded = self.scope.analyze_member_ir(
                    defining_loader,
                    member,
                    stages,
                    reason,
                    prepared,
                    budget,
                );
                let analysis = effects_track_error(&mut self.effects, demanded, budget)?;
                let report = analysis.report();
                effects_note_report(&mut self.effects, &report.execution, &report.diagnostics);
                effects_check_active(&self.effects)?;
                if matches!(report.execution, ExecutionReport::Complete { .. }) {
                    entry.insert(analysis)
                } else {
                    self.incomplete_ir.insert(analysis)
                }
            }
        };
        let report = analysis.report();
        let selected = matches!(report.execution, ExecutionReport::Complete { .. })
            .then_some((&report.loader, &report.method.owner));
        effects_note_inputs(&mut self.effects, &report.reads, selected, budget)?;
        Ok(analysis)
    }

    fn demand_member_use_scan(
        &mut self,
        defining_loader: &LoaderId,
        member: &PhysicalMethodId,
        stages: &[AnalysisStage],
        reason: ReadReason,
        capture_bootstrap: bool,
        capture_generic_call_values: bool,
        budget: &mut Budget,
    ) -> ProofResult<Option<MemberUseScan>> {
        let scanned = {
            let analyzed =
                self.demand_member_ir(defining_loader, member, stages, reason, budget)?;
            if !matches!(
                analyzed.report().execution,
                ExecutionReport::Complete { .. }
            ) || &analyzed.report().method != member
            {
                return Ok(None);
            }
            scan_member_uses(
                analyzed.ir(),
                capture_bootstrap,
                capture_generic_call_values,
                budget,
            )
        };
        effects_track_error(&mut self.effects, scanned, budget)
    }

    fn set_enclosing(&mut self, enclosing: Option<&PhysicalMethodId>) {
        FactPortImpl::set_enclosing(self, enclosing);
    }

    fn known_generic_from(&self, loader: &LoaderId, owner: &[u8]) -> Option<&ReferenceClassHeader> {
        FactPortImpl::known_generic_from(self, loader, owner)
    }

    fn take_effects(&mut self) -> FactPortEffects {
        FactPortImpl::take_effects(self)
    }
}

/// Thin root-crate adapter implementing [`ClassScopeCensusPort`] over `ArtifactSnapshot`,
/// `ResolutionEnvironment`, `EntryReadMode`, and optional read-only `ExactCensusIndex`.
pub(crate) struct CensusPortImpl<'a> {
    content: &'a [ArtifactSnapshot],
    environment: &'a ResolutionEnvironment,
    read_mode: EntryReadMode,
    census_index: Option<&'a ExactCensusIndex>,
    #[cfg(test)]
    test_owner_child: Option<PhysicalDefinitionId>,
    #[cfg(test)]
    test_load_roots: Option<Vec<LoadRoot>>,
}

impl<'a> CensusPortImpl<'a> {
    pub(crate) fn new(
        content: &'a [ArtifactSnapshot],
        environment: &'a ResolutionEnvironment,
        read_mode: EntryReadMode,
        census_index: Option<&'a ExactCensusIndex>,
    ) -> Self {
        Self {
            content,
            environment,
            read_mode,
            census_index,
            #[cfg(test)]
            test_owner_child: None,
            #[cfg(test)]
            test_load_roots: None,
        }
    }

    fn scan_policy(&self) -> ScanReadPolicy {
        match self.read_mode {
            EntryReadMode::Direct => ScanReadPolicy::WalkedLinear,
            EntryReadMode::RetainedRoot => ScanReadPolicy::RetainedRoot,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_owner_policy(
        mut self,
        child: PhysicalDefinitionId,
        load_roots: Vec<LoadRoot>,
    ) -> Self {
        self.test_owner_child = Some(child);
        self.test_load_roots = Some(load_roots);
        self
    }
}

fn to_query_consumer(consumer: CensusConsumer) -> ConsumerKind {
    match consumer {
        CensusConsumer::Invocation => ConsumerKind::Invocation,
        CensusConsumer::Field => ConsumerKind::Field,
        CensusConsumer::Type => ConsumerKind::Type,
        CensusConsumer::Constant => ConsumerKind::Constant,
        CensusConsumer::Exception => ConsumerKind::Exception,
        CensusConsumer::Signature => ConsumerKind::Signature,
        CensusConsumer::Annotation => ConsumerKind::Annotation,
        CensusConsumer::InnerNest => ConsumerKind::InnerNest,
        CensusConsumer::Module => ConsumerKind::Module,
        CensusConsumer::Bootstrap => ConsumerKind::Bootstrap,
        CensusConsumer::Resource => ConsumerKind::Resource,
        CensusConsumer::Verification => ConsumerKind::Verification,
        CensusConsumer::Debug => ConsumerKind::Debug,
    }
}

fn from_query_consumer(consumer: ConsumerKind) -> CensusConsumer {
    match consumer {
        ConsumerKind::Invocation => CensusConsumer::Invocation,
        ConsumerKind::Field => CensusConsumer::Field,
        ConsumerKind::Type => CensusConsumer::Type,
        ConsumerKind::Constant => CensusConsumer::Constant,
        ConsumerKind::Exception => CensusConsumer::Exception,
        ConsumerKind::Signature => CensusConsumer::Signature,
        ConsumerKind::Annotation => CensusConsumer::Annotation,
        ConsumerKind::InnerNest => CensusConsumer::InnerNest,
        ConsumerKind::Module => CensusConsumer::Module,
        ConsumerKind::Bootstrap => CensusConsumer::Bootstrap,
        ConsumerKind::Resource => CensusConsumer::Resource,
        ConsumerKind::Verification => CensusConsumer::Verification,
        ConsumerKind::Debug => CensusConsumer::Debug,
    }
}

fn from_query_operation(operation: XrefOperation) -> CensusOperation {
    match operation {
        XrefOperation::ConstantPoolEntry => CensusOperation::ConstantPoolEntry,
        XrefOperation::InvokeVirtual => CensusOperation::InvokeVirtual,
        XrefOperation::InvokeSpecial => CensusOperation::InvokeSpecial,
        XrefOperation::InvokeStatic => CensusOperation::InvokeStatic,
        XrefOperation::InvokeInterface => CensusOperation::InvokeInterface,
        XrefOperation::InvokeDynamic => CensusOperation::InvokeDynamic,
        XrefOperation::GetField => CensusOperation::GetField,
        XrefOperation::GetStatic => CensusOperation::GetStatic,
        XrefOperation::PutField => CensusOperation::PutField,
        XrefOperation::PutStatic => CensusOperation::PutStatic,
        XrefOperation::New => CensusOperation::New,
        XrefOperation::NewArray => CensusOperation::NewArray,
        XrefOperation::MultiNewArray => CensusOperation::MultiNewArray,
        XrefOperation::CheckCast => CensusOperation::CheckCast,
        XrefOperation::InstanceOf => CensusOperation::InstanceOf,
        XrefOperation::Ldc => CensusOperation::Ldc,
        XrefOperation::ConstantValue => CensusOperation::ConstantValue,
        XrefOperation::ExceptionHandler => CensusOperation::ExceptionHandler,
        XrefOperation::ExceptionsAttribute => CensusOperation::ExceptionsAttribute,
        XrefOperation::SuperClass => CensusOperation::SuperClass,
        XrefOperation::Interface => CensusOperation::Interface,
        XrefOperation::FieldDescriptor => CensusOperation::FieldDescriptor,
        XrefOperation::MethodDescriptor => CensusOperation::MethodDescriptor,
        XrefOperation::GenericSignature => CensusOperation::GenericSignature,
        XrefOperation::RecordComponent => CensusOperation::RecordComponent,
        XrefOperation::Annotation => CensusOperation::Annotation,
        XrefOperation::TypeAnnotation => CensusOperation::TypeAnnotation,
        XrefOperation::AnnotationDefault => CensusOperation::AnnotationDefault,
        XrefOperation::InnerClass => CensusOperation::InnerClass,
        XrefOperation::EnclosingMethod => CensusOperation::EnclosingMethod,
        XrefOperation::NestHost => CensusOperation::NestHost,
        XrefOperation::NestMembers => CensusOperation::NestMembers,
        XrefOperation::PermittedSubclasses => CensusOperation::PermittedSubclasses,
        XrefOperation::ModuleUses => CensusOperation::ModuleUses,
        XrefOperation::ModuleProvides => CensusOperation::ModuleProvides,
        XrefOperation::BootstrapMethod => CensusOperation::BootstrapMethod,
        XrefOperation::BootstrapArgument => CensusOperation::BootstrapArgument,
        XrefOperation::ManifestMainClass => CensusOperation::ManifestMainClass,
        XrefOperation::ManifestAgent => CensusOperation::ManifestAgent,
        XrefOperation::ManifestClassPath => CensusOperation::ManifestClassPath,
        XrefOperation::ManifestAutomaticModuleName => CensusOperation::ManifestAutomaticModuleName,
        XrefOperation::ManifestMultiRelease => CensusOperation::ManifestMultiRelease,
        XrefOperation::ServiceProvider => CensusOperation::ServiceProvider,
    }
}

fn scannable_owner_ranges(load_roots: &[LoadRoot]) -> Option<Vec<(SnapshotId, PhysicalScope)>> {
    let mut ranges = Vec::<(SnapshotId, PhysicalScope)>::new();
    let mut unscannable_root = false;
    for load_root in load_roots {
        let range = match load_root {
            LoadRoot::StandaloneClass { snapshot } => {
                Some((snapshot.clone(), PhysicalScope::SnapshotAll))
            }
            LoadRoot::Container { origin, prefix } => {
                if !prefix.0.is_empty() || !origin.steps.is_empty() {
                    unscannable_root = true;
                }
                Some((
                    origin.snapshot.clone(),
                    PhysicalScope::ArtifactTree {
                        root_container: origin.root_container.clone(),
                    },
                ))
            }
            LoadRoot::External { .. } => None,
        };
        if let Some(range) = range {
            if !ranges.contains(&range) {
                ranges.push(range);
            }
        } else {
            unscannable_root = true;
        }
    }
    (!unscannable_root && !ranges.is_empty()).then_some(ranges)
}

impl ClassScopeCensusPort for CensusPortImpl<'_> {
    fn census_owner_references(
        &mut self,
        owner: &[u8],
        budget: &mut Budget,
    ) -> ReaderResult<OwnerCensusOutcome> {
        #[cfg(test)]
        let load_roots = self
            .test_load_roots
            .as_deref()
            .unwrap_or(&self.environment.runtime.load_domain.roots);
        #[cfg(not(test))]
        let load_roots = &self.environment.runtime.load_domain.roots;

        let Some(ranges) = scannable_owner_ranges(load_roots) else {
            return Ok(OwnerCensusOutcome::ScopeUnscannable);
        };
        let consumers = ConsumerSchema::new(
            1,
            [
                ConsumerKind::Invocation,
                ConsumerKind::Field,
                ConsumerKind::Type,
                ConsumerKind::Constant,
                ConsumerKind::Exception,
                ConsumerKind::Signature,
                ConsumerKind::Annotation,
                ConsumerKind::InnerNest,
                ConsumerKind::Module,
                ConsumerKind::Bootstrap,
                ConsumerKind::Resource,
            ],
        );
        let mut scans = Vec::with_capacity(ranges.len());
        for (snapshot_id, scope) in ranges {
            budget.poll()?;
            let Some(snapshot) = self
                .content
                .iter()
                .find(|candidate| candidate.id() == &snapshot_id)
            else {
                return Ok(OwnerCensusOutcome::SnapshotMissing { scans });
            };
            #[cfg(test)]
            if let Some(child) = &self.test_owner_child {
                crate::facade::owner_census_policy_tests::before_scan(child, budget);
            }
            let scan_result = scan_candidates_with_policy_and_prefilter(
                snapshot,
                &scope,
                &consumers,
                CandidateFilter::Owner {
                    owner: JvmBytes(owner.to_vec()),
                },
                0,
                self.scan_policy(),
                budget,
                &mut |loc| {
                    self.census_index
                        .is_none_or(|index| index.may_mention_owner(loc, owner))
                },
            );
            #[cfg(test)]
            let scan_result = match &self.test_owner_child {
                Some(child) => {
                    crate::facade::owner_census_policy_tests::scanned(child, scan_result)
                }
                None => scan_result,
            };
            let scan = scan_result?;
            let hits = scan
                .items
                .into_iter()
                .map(|item| CensusOwnerHit {
                    location: item.source.location,
                    target: match item.target {
                        XrefTarget::Symbol { value } => CensusOwnerTarget::Symbol(value),
                        XrefTarget::Literal { .. } => CensusOwnerTarget::Literal,
                    },
                    operation: from_query_operation(item.operation),
                    consumer: item.consumer.map(from_query_consumer),
                    evidence_bci: item.evidence.bci,
                    evidence_opcode: item.evidence.opcode,
                    exact: item.certainty == XrefCertainty::Exact,
                })
                .collect();
            let mapped = OwnerCensusScan {
                snapshot: snapshot_id,
                scope,
                hits,
                has_more: scan.has_more,
                artifact_structural_state: scan.coverage.dimensions.artifact_structural.state,
                unknown_candidates: scan.coverage.unknown_candidates,
                unsupported_categories_empty: scan.coverage.unsupported_categories.is_empty(),
                execution: scan.execution,
                diagnostics: scan.diagnostics,
            };
            let complete = mapped.is_complete();
            scans.push(mapped);
            if !complete {
                break;
            }
        }
        Ok(OwnerCensusOutcome::Scanned { scans })
    }

    fn has_external_method_mentions(
        &mut self,
        owner: &[u8],
        method: &PhysicalMethodId,
        provenance: Option<Provenance>,
        budget: &mut Budget,
    ) -> ExternalMentionOutcome {
        let Some(snapshot) = self
            .content
            .iter()
            .find(|candidate| candidate.id() == &self.environment.runtime.physical.snapshot)
        else {
            return ExternalMentionOutcome::PresentOrIncomplete;
        };
        let symbol = SymbolRef::Method {
            owner: JvmBytes(owner.to_vec()),
            name: method.name.clone(),
            descriptor: method.descriptor.clone(),
        };
        let request = QueryRequest {
            relation: QueryRelation::MentionsSymbol,
            target: QueryTarget::Symbol {
                value: symbol.clone(),
            },
            physical: self.environment.runtime.physical.clone(),
            consumers: ConsumerSchema::new(
                1,
                [
                    ConsumerKind::Invocation,
                    ConsumerKind::Constant,
                    ConsumerKind::Bootstrap,
                ],
            ),
            max_items: 1,
            cursor: None,
        };
        match jarde_query::query::execute_with_policy_and_prefilter(
            snapshot,
            &request,
            self.scan_policy(),
            budget,
            &mut |loc| {
                self.census_index
                    .is_none_or(|index| index.may_mention_symbol(loc, &symbol))
            },
        ) {
            Ok(report) if ends_the_request(&report.execution) => ExternalMentionOutcome::Stopped {
                execution: Box::new(report.execution),
                diagnostics: report.diagnostics,
            },
            Ok(report)
                if report.analysis == QueryAnalysis::Performed
                    && matches!(report.execution, ExecutionReport::Complete { .. })
                    && report.coverage.dimensions.artifact_structural.state
                        == CoverageState::CompleteWithinSchema
                    && !report.page.has_more
                    && report.items.is_empty() =>
            {
                ExternalMentionOutcome::None
            }
            Ok(_) => ExternalMentionOutcome::PresentOrIncomplete,
            Err(error) if error_ends_the_request(&error, budget) => {
                ExternalMentionOutcome::Stopped {
                    execution: Box::new(stop_execution(&error, budget)),
                    diagnostics: vec![stop_diagnostic(&error, provenance)],
                }
            }
            Err(_) => ExternalMentionOutcome::PresentOrIncomplete,
        }
    }

    fn census_declaration_references(
        &mut self,
        declaration: &ResolvedMemberRef,
        consumers: &[CensusConsumer],
        budget: &mut Budget,
    ) -> ReaderResult<DeclarationCensusOutcome> {
        let query = DeclarationRefQuery {
            environment: self.environment.clone(),
            declaration: declaration.clone(),
            scope: self.environment.runtime.physical.scope.clone(),
            consumers: ConsumerSchema::new(1, consumers.iter().copied().map(to_query_consumer)),
            max_items: 0,
        };
        let scanned = jarde_jvm::declaration_references_with_scan_policy_and_prefilter(
            self.content,
            &query,
            self.scan_policy(),
            budget,
            &mut |loc| {
                self.census_index.is_none_or(|index| {
                    index.may_mention_declaration_member(loc, &query.declaration.member)
                })
            },
        )?;
        let complete = scanned.analysis == ResolutionAnalysis::Performed
            && scanned.environment_problems.is_empty()
            && scanned.unsupported_categories.is_empty()
            && scanned.unresolved_candidates == 0
            && !scanned.has_more
            && matches!(scanned.execution, ExecutionReport::Complete { .. })
            && scanned.coverage.artifact_structural.state == CoverageState::CompleteWithinSchema
            && scanned.coverage.runtime_resolution.state == CoverageState::CompleteWithinSchema;
        let hits = scanned
            .items
            .into_iter()
            .map(|item| CensusMemberRefHit {
                consumer: from_query_consumer(item.consumer),
                operation: from_query_operation(item.operation),
                origin: item.origin,
            })
            .collect();
        Ok(DeclarationCensusOutcome {
            complete,
            hits,
            execution: scanned.execution,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_jvm::engine::analyze_method_ir_owning_the_read;
    use jarde_jvm::ir::MethodAnalysisRequest;
    use jarde_reader::artifact::ArtifactInput;
    use jarde_reader::budget::Limits;
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalVariant,
    };
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, ModuleMode, MultiReleasePolicy,
        PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty, RuntimeView,
    };

    const CLASS_NAME: &[u8] = b"scope/GenericScopeBoundary";
    const CLASS: &[u8] = include_bytes!(
        "../crates/jarde-java/tests/fixtures/s2b-static-class-scope-boundary-r1/classes/scope/GenericScopeBoundary.class"
    );

    fn fixture() -> (
        ArtifactSnapshot,
        ResolutionEnvironment,
        PhysicalMethodId,
        Budget,
    ) {
        let mut budget = Budget::new(Limits {
            input_bytes: 1 << 20,
            read_bytes: 1 << 20,
            entry_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 8,
            class_headers: 8,
            method_bodies: 8,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        let snapshot =
            ArtifactSnapshot::open(ArtifactInput::bytes(CLASS.to_vec()), &mut budget).unwrap();
        let load_domain = LoadDomain {
            loader: LoaderId("app".into()),
            parent_loader: None,
            delegation: DelegationPolicy::ParentFirst,
            roots: vec![LoadRoot::StandaloneClass {
                snapshot: snapshot.id().clone(),
            }],
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        };
        let environment = ResolutionEnvironment {
            domains: vec![load_domain.clone()],
            providers: Vec::new(),
            runtime: RuntimeView {
                physical: PhysicalView {
                    snapshot: snapshot.id().clone(),
                    scope: PhysicalScope::SnapshotAll,
                },
                profile: RuntimeProfile {
                    java_release: 8,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                load_domain,
            },
        };
        let member = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: snapshot.id().clone(),
                },
                class_bytes: ClassBytesId {
                    digest: Digest(snapshot.id().0.clone()),
                    length: snapshot.len(),
                },
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"pass".to_vec()),
            descriptor: JvmBytes(b"(Ljava/lang/Object;)Ljava/lang/Object;".to_vec()),
        };
        (snapshot, environment, member, budget)
    }

    #[test]
    fn driver_header_reuse_keeps_product_inputs_and_the_first_typed_stop() {
        let (snapshot, environment, member, mut budget) = fixture();
        let content = std::slice::from_ref(&snapshot);
        let request = MethodAnalysisRequest {
            environment,
            method: member,
            stages: vec![AnalysisStage::RawFacts],
        };
        let driver = analyze_method_ir_owning_the_read(content, &request, &mut budget).unwrap();
        let mut port = FactPortImpl::open(
            content,
            &request.environment,
            Some(&request.method),
            Some(FactPortClass::Driver {
                ir: driver.analysis().ir(),
                read: driver.read(),
            }),
        )
        .unwrap();
        let loader = &request.environment.runtime.load_domain.loader;
        let member = &request.method;
        let before = budget.usage();
        let inputs = [ArtifactDependency {
            loader: loader.clone(),
            definition: member.owner.clone(),
        }];
        for _ in 0..2 {
            let selected = port
                .selected_generic_from(loader, CLASS_NAME, &mut budget)
                .unwrap()
                .found()
                .expect("the driver's generic declaration");
            assert!(
                selected
                    .generic_signatures
                    .as_ref()
                    .unwrap()
                    .class
                    .is_some()
            );
            assert!(port.known_generic_from(loader, CLASS_NAME).is_some());
            assert_eq!(port.take_effects().dependencies, inputs);
        }
        let symbol = SymbolRef::Method {
            owner: JvmBytes(CLASS_NAME.to_vec()),
            name: member.name.clone(),
            descriptor: member.descriptor.clone(),
        };
        let resolved = port
            .resolve_member(&symbol, ReferenceUse::InvokeStatic, &mut budget)
            .unwrap()
            .found()
            .expect("the selected static member");
        assert_eq!(resolved.definition, member.owner);
        assert_eq!(port.take_effects().dependencies, inputs);
        assert_eq!(budget.usage().class_headers, before.class_headers);
        assert_eq!(budget.usage().class_bytes, before.class_bytes);
        budget.cancellation_token().cancel();
        let report = port
            .demand_header(
                loader,
                CLASS_NAME,
                ReadReason::RequestedDefinition,
                &mut budget,
            )
            .unwrap();
        assert!(matches!(
            report.execution,
            ExecutionReport::Cancelled { .. }
        ));
        let Err(DependencyProofFailure::Report {
            execution,
            diagnostics,
        }) = port.selected_from(loader, CLASS_NAME, &mut budget)
        else {
            panic!("expected the original header stop");
        };
        assert_eq!(*execution, report.execution);
        assert_eq!(diagnostics, report.diagnostics);
        let Some(DependencyProofFailure::Report {
            execution,
            diagnostics,
        }) = port.take_effects().stop
        else {
            panic!("expected the original header stop in the product handover");
        };
        assert_eq!(*execution, report.execution);
        assert_eq!(diagnostics, report.diagnostics);
        assert!(port.take_effects().stop.is_none());
    }

    #[test]
    fn member_ir_reuse_keeps_the_first_read_reason_across_stage_order_and_reasons() {
        let (snapshot, environment, member, mut budget) = fixture();
        let loader = &environment.runtime.load_domain.loader;
        let mut port =
            FactPortImpl::open(std::slice::from_ref(&snapshot), &environment, None, None).unwrap();
        let first = port
            .demand_member_ir(
                loader,
                &member,
                &[AnalysisStage::RawCfg, AnalysisStage::RawFacts],
                ReadReason::CalleeMemberBody,
                &mut budget,
            )
            .unwrap()
            .report()
            .clone();
        assert!(matches!(first.execution, ExecutionReport::Complete { .. }));
        assert!(
            first
                .reads
                .iter()
                .any(|read| read.reason == ReadReason::CalleeMemberBody)
        );
        let evidence = port.take_effects();
        let repeated = port
            .demand_member_ir(
                loader,
                &member,
                &[
                    AnalysisStage::RawFacts,
                    AnalysisStage::RawCfg,
                    AnalysisStage::RawFacts,
                ],
                ReadReason::DriverMethodBody,
                &mut budget,
            )
            .unwrap();
        assert_eq!(repeated.report(), &first);
        assert_eq!(budget.usage().method_bodies, 1);
        assert_eq!(port.take_effects().dependencies, evidence.dependencies);
        budget.cancellation_token().cancel();
        assert!(
            port.demand_member_ir(
                loader,
                &member,
                &[AnalysisStage::RawFacts, AnalysisStage::RawCfg],
                ReadReason::DriverMethodBody,
                &mut budget
            )
            .is_err()
        );
        assert_eq!(budget.usage().method_bodies, 1);
    }

    #[test]
    fn demand_member_use_scan_reuses_cached_ir_and_propagates_cancellation() {
        let (snapshot, environment, member, mut budget) = fixture();
        let loader = &environment.runtime.load_domain.loader;
        let mut port =
            FactPortImpl::open(std::slice::from_ref(&snapshot), &environment, None, None).unwrap();
        let first = port
            .demand_member_use_scan(
                loader,
                &member,
                &[AnalysisStage::RawFacts, AnalysisStage::RawCfg],
                ReadReason::RequestedDefinition,
                false,
                false,
                &mut budget,
            )
            .unwrap()
            .expect("member with Code yields a use scan");
        assert!(first.complete);
        assert_eq!(first.member.as_ref(), Some(&member));
        assert!(!first.bootstrap_captured);
        assert_eq!(budget.usage().method_bodies, 1);

        let second = port
            .demand_member_use_scan(
                loader,
                &member,
                &[AnalysisStage::RawFacts, AnalysisStage::RawCfg],
                ReadReason::RequestedDefinition,
                true,
                false,
                &mut budget,
            )
            .unwrap()
            .expect("bootstrap pass reuses cached MethodIr");
        assert!(second.complete);
        assert!(second.bootstrap_captured);
        assert_eq!(budget.usage().method_bodies, 1);

        budget.cancellation_token().cancel();
        assert!(
            port.demand_member_use_scan(
                loader,
                &member,
                &[AnalysisStage::RawFacts, AnalysisStage::RawCfg],
                ReadReason::RequestedDefinition,
                false,
                false,
                &mut budget,
            )
            .is_err()
        );
        assert!(port.take_effects().stop.is_some());
    }
}
