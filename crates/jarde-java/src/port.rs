//! The narrow fact port recovery consumes instead of opening artifacts or resolver scopes.
//!
//! D14.3: `RecoveryFactPort` extends the existing `RecoveryHeaders` supplier — the same
//! `caller_loader` and `Error: From<jarde_reader::error::Error>` bound, no second trait set —
//! with the environment identity and the three demands every recovery entry reads through. The
//! root package implements it once (`src/fact_port.rs`); signatures use the existing physical
//! and stop types and hand the suppliers' own responses over verbatim, without a wrapper shape.

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::AnalysisStage;
use jarde_jvm::method_ir::{MethodIr, MethodIrAnalysis};
use jarde_jvm::resolver::{ReadReason, ResolvedMemberRef};
use jarde_reader::budget::Budget;
use jarde_reader::error::Error;
use jarde_reader::model::{
    CoverageState, Diagnostic, ExecutionReport, Location, OriginSet, PhysicalMethodId, Provenance,
    SnapshotId, SymbolRef, TerminationReason,
};
use jarde_reader::view::{LoaderId, PhysicalScope};

use crate::artifact::ArtifactDependency;
use crate::class_unit::{ends_the_request, stop_diagnostic, stop_execution};
pub use crate::generic_source_proof::{MemberUseScan, scan_member_uses};
pub use crate::source_proof::{DependencyResult, RecoveryHeaders, ReferenceClassHeader};
use crate::stop::StopReason;

/// An opt-in dependency proof failure preserving the original reader error or request-ending
/// resolver/analysis report and diagnostics.
#[derive(Debug, Clone)]
pub enum DependencyProofFailure {
    Error(Error),
    Report {
        execution: Box<ExecutionReport>,
        diagnostics: Vec<Diagnostic>,
    },
}

pub type DependencyProofResult<T> = std::result::Result<T, DependencyProofFailure>;

impl From<Error> for DependencyProofFailure {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl std::fmt::Display for DependencyProofFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Error(error) => std::fmt::Display::fmt(error, f),
            Self::Report { execution, .. } => match execution.as_ref() {
                ExecutionReport::Cancelled { .. } => {
                    f.write_str("dependency analysis was cancelled")
                }
                ExecutionReport::Partial { reason, .. }
                | ExecutionReport::Failed { reason, .. } => {
                    write!(f, "dependency analysis stopped: {reason:?}")
                }
                ExecutionReport::Complete { .. } => f.write_str("dependency analysis completed"),
            },
        }
    }
}

impl DependencyProofFailure {
    pub fn ends_request(&self, budget: &Budget) -> bool {
        match self {
            Self::Error(error) => ends_the_request(&stop_execution(error, budget)),
            Self::Report { execution, .. } => ends_the_request(execution),
        }
    }

    pub fn recovery_reason(&self) -> StopReason {
        match self {
            Self::Error(Error::Cancelled { .. }) => StopReason::Cancelled { at: None },
            Self::Error(Error::BudgetExceeded {
                dimension,
                limit,
                consumed,
                requested,
            }) => StopReason::Budget {
                dimension: *dimension,
                consumed: *consumed,
                requested: *requested,
                written: 0,
                limit: *limit,
                at: None,
            },
            Self::Report { execution, .. } => match execution.as_ref() {
                ExecutionReport::Cancelled { .. } => StopReason::Cancelled { at: None },
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded { .. },
                    ..
                }
                | ExecutionReport::Failed {
                    reason: TerminationReason::BudgetExceeded { .. },
                    ..
                } => StopReason::Interrupted {
                    code: "jre_budget_interrupted",
                    at: None,
                },
                _ => unreachable!("only request-ending reports leave a dependency proof"),
            },
            _ => unreachable!("only a request-ending proof stop stops recovery"),
        }
    }

    pub fn into_execution(
        self,
        budget: &Budget,
        provenance: Option<Provenance>,
    ) -> (ExecutionReport, Vec<Diagnostic>) {
        match self {
            Self::Error(error) => (
                stop_execution(&error, budget),
                vec![stop_diagnostic(&error, provenance)],
            ),
            Self::Report {
                execution,
                diagnostics,
            } => (*execution, diagnostics),
        }
    }
}

/// Accumulated product inputs, merged execution, and first request-ending stop recorded by one
/// [`RecoveryFactPort`] product pass.
#[derive(Default)]
pub struct FactPortEffects {
    pub dependencies: Vec<ArtifactDependency>,
    pub execution: Option<ExecutionReport>,
    pub stop: Option<DependencyProofFailure>,
}

/// The request-bound fact supply D14.3 fixes for recovery: the environment every demand is issued
/// against, one header demand, one member-IR demand and one bounded member-use scan.
pub trait RecoveryFactPort: RecoveryHeaders {
    /// The one resolution environment all demands of this port are bound to.
    fn environment(&self) -> &ResolutionEnvironment;

    /// Demand the header resolving `owner` for `initiating_loader`, under the read reason that
    /// justifies the read. The engine's report is handed over verbatim: uncertainty, stops and
    /// diagnostics stay in `jarde_jvm::engine::HeaderDemandReport`, not a second shape.
    fn demand_header(
        &mut self,
        initiating_loader: &LoaderId,
        owner: &[u8],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> std::result::Result<jarde_jvm::engine::HeaderDemandReport, Self::Error>;

    /// Demand one member's analysis by its exact physical identity, the requested stages and the
    /// read reason. The first demand runs; a repeat with the same exact parameters returns the
    /// kept full result; a budget stop is reported as a stop, never as a missing member.
    fn demand_member_ir(
        &mut self,
        defining_loader: &LoaderId,
        member: &PhysicalMethodId,
        stages: &[AnalysisStage],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> std::result::Result<&MethodIrAnalysis, Self::Error>;

    /// One bounded member-use scan over `ir`. `None` keeps the existing scanner's meaning — a
    /// body without `Code` — never "no uses"; partial coverage stays visible as
    /// `MemberUseScan::complete == false`. The default is the exact existing scanner: the scan is
    /// a pure IR traversal whose only failure is the reader error, handed back verbatim.
    fn scan_member_uses(
        &mut self,
        ir: &MethodIr,
        capture_bootstrap: bool,
        capture_generic_call_values: bool,
        budget: &mut Budget,
    ) -> jarde_reader::error::Result<Option<MemberUseScan>> {
        scan_member_uses(ir, capture_bootstrap, capture_generic_call_values, budget)
    }

    /// Demand one member's IR and run one bounded member-use scan over it in a single port call.
    ///
    /// Returns `Ok(None)` when the member analysis did not finish as `Complete`, resolved to a
    /// different physical member, or has no `Code`. Request-ending stops (budget / cancellation)
    /// propagate as `Err`.
    #[allow(clippy::too_many_arguments)]
    fn demand_member_use_scan(
        &mut self,
        defining_loader: &LoaderId,
        member: &PhysicalMethodId,
        stages: &[AnalysisStage],
        reason: ReadReason,
        capture_bootstrap: bool,
        capture_generic_call_values: bool,
        budget: &mut Budget,
    ) -> std::result::Result<Option<MemberUseScan>, Self::Error> {
        let analyzed = self.demand_member_ir(defining_loader, member, stages, reason, budget)?;
        if !matches!(
            analyzed.report().execution,
            jarde_reader::model::ExecutionReport::Complete { .. }
        ) || &analyzed.report().method != member
        {
            return Ok(None);
        }
        Ok(scan_member_uses(
            analyzed.ir(),
            capture_bootstrap,
            capture_generic_call_values,
            budget,
        )?)
    }

    /// Change the caller enclosing method for subsequent member-resolution demands without
    /// retaining its IR.
    fn set_enclosing(&mut self, _enclosing: Option<&PhysicalMethodId>) {}

    /// Peek at already-established generic Signature headers for optional proof scheduling without
    /// issuing a new demand.
    fn known_generic_from(
        &self,
        _loader: &LoaderId,
        _owner: &[u8],
    ) -> Option<&ReferenceClassHeader> {
        None
    }

    /// Drain the dependencies, merged execution report, and first stop recorded for the current
    /// product.
    fn take_effects(&mut self) -> FactPortEffects {
        FactPortEffects::default()
    }
}

/// Structural consumer category requested or observed by a scope-wide class census.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum CensusConsumer {
    Invocation,
    Field,
    Type,
    Constant,
    Exception,
    Signature,
    Annotation,
    InnerNest,
    Module,
    Bootstrap,
    Resource,
    Verification,
    Debug,
}

/// Closed structural operation kind observed by a scope-wide class census.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CensusOperation {
    ConstantPoolEntry,
    InvokeVirtual,
    InvokeSpecial,
    InvokeStatic,
    InvokeInterface,
    InvokeDynamic,
    GetField,
    GetStatic,
    PutField,
    PutStatic,
    New,
    NewArray,
    MultiNewArray,
    CheckCast,
    InstanceOf,
    Ldc,
    ConstantValue,
    ExceptionHandler,
    ExceptionsAttribute,
    SuperClass,
    Interface,
    FieldDescriptor,
    MethodDescriptor,
    GenericSignature,
    RecordComponent,
    Annotation,
    TypeAnnotation,
    AnnotationDefault,
    InnerClass,
    EnclosingMethod,
    NestHost,
    NestMembers,
    PermittedSubclasses,
    ModuleUses,
    ModuleProvides,
    BootstrapMethod,
    BootstrapArgument,
    ManifestMainClass,
    ManifestAgent,
    ManifestClassPath,
    ManifestAutomaticModuleName,
    ManifestMultiRelease,
    ServiceProvider,
}

/// Target carried by one owner-wide census hit.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum CensusOwnerTarget {
    Symbol(SymbolRef),
    Literal,
}

/// One structural reference hit reported by an owner-wide reference census.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CensusOwnerHit {
    pub location: Location,
    pub target: CensusOwnerTarget,
    pub operation: CensusOperation,
    pub consumer: Option<CensusConsumer>,
    pub evidence_bci: Option<u32>,
    pub evidence_opcode: Option<u8>,
    pub exact: bool,
}

/// One scanned physical range inside an owner-wide reference census.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerCensusScan {
    pub snapshot: SnapshotId,
    pub scope: PhysicalScope,
    pub hits: Vec<CensusOwnerHit>,
    pub has_more: bool,
    pub artifact_structural_state: CoverageState,
    pub unknown_candidates: u64,
    pub unsupported_categories_empty: bool,
    pub execution: ExecutionReport,
    pub diagnostics: Vec<Diagnostic>,
}

impl OwnerCensusScan {
    /// Whether this range completed with full structural coverage and zero unknown candidates.
    pub fn is_complete(&self) -> bool {
        !self.has_more
            && matches!(self.execution, ExecutionReport::Complete { .. })
            && self.artifact_structural_state == CoverageState::CompleteWithinSchema
            && self.unknown_candidates == 0
            && self.unsupported_categories_empty
    }
}

/// Result of an owner-wide structural reference census over the selected load domain's roots.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OwnerCensusOutcome {
    /// No scannable root exists, or at least one load root is external, prefixed, or nested.
    ScopeUnscannable,
    /// A snapshot referenced by a scannable load root was not supplied to the request.
    SnapshotMissing { scans: Vec<OwnerCensusScan> },
    /// Every scannable range was queried until completion or the first incomplete/stopped range.
    Scanned { scans: Vec<OwnerCensusScan> },
}

/// Result of checking whether any class in the selected scope directly mentions one method.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExternalMentionOutcome {
    /// Complete scan proved zero direct mentions of the target method.
    None,
    /// At least one direct mention exists, or the scan could not certify absence.
    PresentOrIncomplete,
    /// Budget exhaustion or cancellation ended the request during the scan.
    Stopped {
        execution: Box<ExecutionReport>,
        diagnostics: Vec<Diagnostic>,
    },
}

/// One resolved reference hit reported by a declaration-reference census.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CensusMemberRefHit {
    pub consumer: CensusConsumer,
    pub operation: CensusOperation,
    pub origin: OriginSet,
}

/// Result of a scope-wide declaration-reference census over one resolved member declaration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclarationCensusOutcome {
    /// Whether the scan performed completely with zero unresolved candidates or coverage gaps.
    pub complete: bool,
    pub hits: Vec<CensusMemberRefHit>,
    pub execution: ExecutionReport,
}

/// Narrow scope-wide reference census port consumed by class-level proofs without depending on
/// `jarde-query` or `ArtifactSnapshot`.
pub trait ClassScopeCensusPort {
    /// Census all structural references targeting internal class name `owner` across the
    /// selected load domain's scannable roots.
    fn census_owner_references(
        &mut self,
        owner: &[u8],
        budget: &mut Budget,
    ) -> std::result::Result<OwnerCensusOutcome, jarde_reader::error::Error>;

    /// Check whether any class in the selected scope directly mentions `owner` + `method` via
    /// invocation, constant-pool method handle, or bootstrap argument.
    fn has_external_method_mentions(
        &mut self,
        owner: &[u8],
        method: &PhysicalMethodId,
        provenance: Option<Provenance>,
        budget: &mut Budget,
    ) -> ExternalMentionOutcome;

    /// Census resolved references to `declaration` across the selected scope for `consumers`.
    fn census_declaration_references(
        &mut self,
        declaration: &ResolvedMemberRef,
        consumers: &[CensusConsumer],
        budget: &mut Budget,
    ) -> std::result::Result<DeclarationCensusOutcome, jarde_reader::error::Error>;
}
