//! The analysis driver: the one module that calls the resolver, the environment and the IR.
//!
//! Everything a P2 request does beyond the facade's argument handling lives here: the
//! resolver's request checks and report assembly, the environment validation that decides
//! whether a request starts at all, and the method-analysis driver that schedules the pass
//! table, reads one driver method through the reader, and turns every pass outcome into the
//! report's stage, coverage, read and execution planes.
//!
//! The four entry points below are what the facade delegates to, one line each; the
//! composition story — which entry runs what, and what a caller observes — is documented on
//! `jarde::Engine`, which is the surface a consumer names.

use jarde_query::xref::ScanReadPolicy;
use jarde_reader::artifact::{ArtifactSnapshot, EntryReadMode};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    BootstrapMethodFacts, BytecodeStop, ClassFacts, MemberHeader, MethodCodeFacts,
    VersionCapability, version_rule_diagnostic,
};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    Coverage, Diagnostic, DiagnosticSeverity, ExecutionReport, PhysicalDefinitionId,
    TerminationReason,
};
use jarde_reader::prepared::{PreparedClass, PreparedClassRead};

use crate::environment::{EnvironmentIdentity, EnvironmentProblem};
use crate::frame::{FrameMethod, FrameOutcome, IR_FRAME_DEFERRED, IR_FRAME_INCONSISTENT};
use crate::ir::{
    MemberIrDemand, MethodAnalysisReport, MethodAnalysisRequest, MethodBodyState, NoBodyKind,
    StageResult, StageState,
};
use crate::method_ir::{MethodDeclaration, MethodIr, MethodIrAnalysis};
use crate::passes::{FactLedger, IR_PASS_NOT_IMPLEMENTED, IrPhase, PassDescriptor, implemented};
use crate::ssa::{IR_SSA_INCONSISTENT, SsaOutcome};
use std::sync::Arc;

#[path = "header_demand.rs"]
mod header_demand;

pub use header_demand::{
    HeaderDemandOutcome, HeaderDemandReport, HeaderDemandScope, ResolutionGap, SelectedHeader,
};

/// Access flags that declare a member without a body: `ACC_ABSTRACT` and `ACC_NATIVE`.
const ACC_ABSTRACT: u16 = 0x0400;
const ACC_NATIVE: u16 = 0x0100;

/// Code of a raw CFG that was not built because the body decode stopped before its end.
const IR_RAW_CFG_INCOMPLETE_BODY: &str = "ir_raw_cfg_incomplete_body";

/// Demand-bound symbol resolution under an explicit environment (P2 entry point).
///
/// The request shape is checked first, then the resolution itself runs under the caller's
/// budget; [`crate::resolver::ResolutionReport`] carries the outcome. The facade
/// (`jarde::Engine::resolve_symbol`) documents the full contract a consumer observes.
pub fn resolve_symbol(
    content: &[ArtifactSnapshot],
    request: &crate::resolver::ResolutionRequest,
    budget: &mut Budget,
) -> Result<crate::resolver::ResolutionReport> {
    crate::resolver::validate_request(content, request)?;
    Ok(crate::resolver::resolution_report(content, request, budget))
}

/// The same resolution with the physical header already held by a method IR read.
///
/// Only a search position holding that exact immutable definition reuses its facts. Search
/// order, caller validation and defining-loader decisions are unchanged. Reused facts are not
/// reported as new reads; unavailable IR header facts simply leave the ordinary search intact.
pub fn resolve_symbol_from_ir(
    content: &[ArtifactSnapshot],
    request: &crate::resolver::ResolutionRequest,
    ir: &MethodIr,
    budget: &mut Budget,
) -> Result<crate::resolver::ResolutionReport> {
    crate::resolver::validate_request(content, request)?;
    Ok(crate::resolver::resolution_report_with_ir(
        content,
        request,
        Some(ir),
        budget,
    ))
}

/// Resolve a symbol using the header facts already established by a matching prepared read.
/// This is a read-sharing entry only: request validation and the resolver's declared searches
/// remain unchanged, and the prepared binding must identify the supplied physical definition.
#[doc(hidden)]
pub fn resolve_symbol_from_prepared(
    content: &[ArtifactSnapshot],
    request: &crate::resolver::ResolutionRequest,
    prepared: &PreparedClass<'_>,
    definition: &PhysicalDefinitionId,
    budget: &mut Budget,
) -> Result<crate::resolver::ResolutionReport> {
    crate::resolver::validate_request(content, request)?;
    crate::providers::require_prepared_definition(prepared, definition)?;
    Ok(crate::resolver::resolution_report_with_header(
        content,
        request,
        Some((definition, prepared.facts_handle())),
        budget,
    ))
}

/// Declaration-reference scan under an explicit environment (P2 entry point).
///
/// Same request-level check as [`resolve_symbol`]; the scan itself is the resolver's, and
/// candidates no search could decide are reported as unresolved rather than excluded.
pub fn declaration_references(
    content: &[ArtifactSnapshot],
    query: &crate::resolver::DeclarationRefQuery,
    budget: &mut Budget,
) -> Result<crate::resolver::DeclarationRefReport> {
    declaration_references_with_scan_policy_and_prefilter(
        content,
        query,
        ScanReadPolicy::WalkedLinear,
        budget,
        &mut |_| true,
    )
}

/// Runs [`declaration_references`] with an explicit root-entry [`EntryReadMode`].
pub fn declaration_references_with_read_mode(
    content: &[ArtifactSnapshot],
    query: &crate::resolver::DeclarationRefQuery,
    read_mode: EntryReadMode,
    budget: &mut Budget,
) -> Result<crate::resolver::DeclarationRefReport> {
    declaration_references_with_read_mode_and_prefilter(
        content,
        query,
        read_mode,
        budget,
        &mut |_| true,
    )
}

/// Runs [`declaration_references`] with both an explicit root-entry [`EntryReadMode`] and a
/// caller-supplied zero-false-negative class pre-filter invoked before opening archive `.class`
/// entries.
pub fn declaration_references_with_read_mode_and_prefilter(
    content: &[ArtifactSnapshot],
    query: &crate::resolver::DeclarationRefQuery,
    read_mode: EntryReadMode,
    budget: &mut Budget,
    should_scan_class: &mut dyn FnMut(&jarde_reader::model::PhysicalClassLocation) -> bool,
) -> Result<crate::resolver::DeclarationRefReport> {
    let scan_policy = match read_mode {
        EntryReadMode::Direct => ScanReadPolicy::Direct,
        EntryReadMode::RetainedRoot => ScanReadPolicy::RetainedRoot,
    };
    declaration_references_with_scan_policy_and_prefilter(
        content,
        query,
        scan_policy,
        budget,
        should_scan_class,
    )
}

/// Runs [`declaration_references`] with an explicit Phase-1 [`ScanReadPolicy`] and a
/// caller-supplied zero-false-negative class pre-filter invoked before opening archive `.class`
/// entries.
///
/// Phase-2 resolution uses [`ScanReadPolicy::header_read_mode`], keeping `HeaderClosure`
/// decoupled from Phase-1 walked-linear container handles.
pub fn declaration_references_with_scan_policy_and_prefilter(
    content: &[ArtifactSnapshot],
    query: &crate::resolver::DeclarationRefQuery,
    scan_policy: ScanReadPolicy,
    budget: &mut Budget,
    should_scan_class: &mut dyn FnMut(&jarde_reader::model::PhysicalClassLocation) -> bool,
) -> Result<crate::resolver::DeclarationRefReport> {
    crate::resolver::validate_declaration_reference_query(content, query)?;
    crate::resolver::declaration_reference_report_with_scan_policy_and_prefilter(
        content,
        query,
        scan_policy,
        budget,
        should_scan_class,
    )
}

/// Bounded reflection and `ServiceLoader` pattern scan under an explicit environment (P4 2.3
/// entry point).
///
/// The request shape is checked first, exactly like [`resolve_symbol`]'s. The scan itself is
/// [`crate::reflection`]'s: it enumerates the classes of the explicit scope, analyses the bodies
/// that name a registered overload and answers one site per call site, and the facade
/// (`jarde::Engine::reflection_patterns`) documents the contract a consumer observes.
pub fn reflection_patterns(
    content: &[ArtifactSnapshot],
    request: &crate::reflection::ReflectionPatternRequest,
    budget: &mut Budget,
) -> Result<crate::reflection::ReflectionPatternReport> {
    crate::reflection::validate_request(content, request)?;
    crate::reflection::reflection_patterns(content, request, budget)
}

/// Method IR analysis under an explicit environment (P2 entry point).
///
/// The request and the requested stages are validated against the fixed pass table before
/// anything runs, and the declared environment is checked before a read is attempted: a
/// rejected environment never starts the pipeline, and a schedule the table cannot serve is an
/// input error rather than a half-initialized run. What the scheduled passes then do, and what
/// each stop keeps, is [`run_method_analysis`]'s contract; the report is assembled from the
/// validated request and the run.
///
/// This entry answers with the report alone and drops the IR payload of the run;
/// [`analyze_method_ir`] performs the very same run and hands both over.
pub fn analyze_method(
    content: &[ArtifactSnapshot],
    request: &MethodAnalysisRequest,
    budget: &mut Budget,
) -> Result<MethodAnalysisReport> {
    Ok(analyze_request(content, request, DriverInput::Content, budget)?.report)
}

/// The same analysis, handing over the IR payload of the same run (P3 1.1 entry point).
///
/// One request is one run: this entry performs exactly what [`analyze_method`] performs — the same
/// request and schedule validation, the same environment check, the same passes under the same
/// budget, the same stop and the same report — and returns the tables those passes published
/// beside it, so a recovery consumer does not run the pipeline a second time to get them.
///
/// The payload is owned by the caller for as long as it keeps the returned value, and reads
/// through it are ordinary borrows ([`crate::method_ir`]); the report states the phases, the
/// quality, the coverage, the execution and the diagnostics of that one run, and a stopped or
/// refused run hands over exactly what it published, which is nothing at all for a request whose
/// environment was rejected.
pub fn analyze_method_ir(
    content: &[ArtifactSnapshot],
    request: &MethodAnalysisRequest,
    budget: &mut Budget,
) -> Result<MethodIrAnalysis> {
    Ok(analyze_request(content, request, DriverInput::Content, budget)?.into_analysis())
}

/// Runs [`analyze_method_ir`] with an explicit root-entry [`EntryReadMode`].
pub fn analyze_method_ir_with_read_mode(
    content: &[ArtifactSnapshot],
    request: &MethodAnalysisRequest,
    read_mode: EntryReadMode,
    budget: &mut Budget,
) -> Result<MethodIrAnalysis> {
    Ok(
        analyze_request_with_read_mode(content, request, DriverInput::Content, read_mode, budget)?
            .into_analysis(),
    )
}

/// One method-analysis run, with the class read the run performed handed over beside it
/// (`add-demand-driven-core-results` tasks 3.1/3.3).
///
/// A consumer of one operation may need the class this run read a second time — the recovery
/// presentation's same-class callee read is exactly that consumer — and the run keeps nothing of the
/// read it performed beyond the tables it published: a caller that only has
/// [`analyze_method_ir`]'s payload would have to read the definition again. This value is that run
/// and the trusted read it was answered from, so the operation can *prepare* the class once over the
/// very bytes it decoded from and hand that preparation to the consumer instead.
#[derive(Debug)]
pub struct AnalyzedMethod {
    analysis: MethodIrAnalysis,
    read: Option<PreparedClassRead>,
}

impl AnalyzedMethod {
    /// The report and payload of the run, as [`analyze_method_ir`] publishes them.
    pub fn analysis(&self) -> &MethodIrAnalysis {
        &self.analysis
    }

    /// The trusted read this run's driver class was read as, when the run read one.
    ///
    /// `None` exactly when this run read no class of its own: a request whose environment was
    /// rejected reads nothing, and neither does one whose driver member declares no body beyond the
    /// read that located it. The read is the one the run's own `raw_facts` pass consumed — the same
    /// definition, the same bytes, the same identity — and it keeps the container the class was read
    /// out of, so a later loader binding query over that container is answered from it.
    pub fn read(&self) -> Option<&PreparedClassRead> {
        self.read.as_ref()
    }

    /// The run's analysis and the read it performed, by value.
    pub fn into_parts(self) -> (MethodIrAnalysis, Option<PreparedClassRead>) {
        (self.analysis, self.read)
    }
}

/// The same analysis as [`analyze_method_ir`], handing over the class read the run performed.
///
/// One run, one read: this entry performs exactly what [`analyze_method_ir`] performs — the same
/// request and schedule validation, the same environment check, the same passes, the same report,
/// the same charges — and returns the trusted read of the class that run read beside the result.
pub fn analyze_method_ir_owning_the_read(
    content: &[ArtifactSnapshot],
    request: &MethodAnalysisRequest,
    budget: &mut Budget,
) -> Result<AnalyzedMethod> {
    analyze_request(content, request, DriverInput::Content, budget).map(Analyzed::into_owning)
}

/// The same analysis, from a class the caller already prepared (bulk task 2.3, driver half).
///
/// A bulk operation prepares one class once and analyses every method that class declares
/// (`jarde_reader::prepared`): this is the entry that runs the second half of that lifecycle. It
/// performs **exactly** what [`analyze_method_ir`] performs — the same request and schedule
/// validation, the same environment check, the same passes over the same `MethodIr` shape, the same
/// report — with one difference: the `raw_facts` pass does not read the class again. The driver
/// member is located in the prepared member table, its body is decoded by the prepared class's own
/// decoder (the same implementation [`jarde_reader::classfile::method_code_facts`] delegates to),
/// and the class's constant pool, `BootstrapMethods` table and declaration come from the facts the
/// preparation read — taken as the preparation's **own shared handle**
/// ([`jarde_reader::prepared::PreparedClass::facts_handle`]), so `M` methods of one class share one
/// constant pool and one member table instead of each of them holding a copy. The binding check
/// reads the same handle, the payload keeps it, and the class's declared name reaches the member's
/// declaration exactly as the direct path states it.
///
/// What that changes for a caller:
///
/// * the class's own read was paid **once**, by the preparation: this entry charges no
///   `ClassHeaders` **for the definition it consumes**, and a class with `N` methods costs `N` body
///   decodes behind one class read however many of those methods are analysed. (The binding search
///   below is the direct read's own, so a declared order that makes it examine another position
///   charges that position exactly as the direct read would: what is not charged twice is the
///   definition's own read. A container some live handle already holds is likewise not read again:
///   the binding query of every method of one class reaches the verified directory the
///   preparation's own read was answered from.);
/// * the read record it publishes is still the driver demand
///   ([`crate::resolver::ReadReason::DriverMethodBody`]) of the definition the request names, and it
///   states the preparation as its source: the same bytes, the same physical identity, one read;
/// * the loader binding is not skipped. The prepared class's own coordinate and trusted class-bytes
///   identity must be the definition the request claims (`class_definition_mismatch` otherwise), and
///   the declared loader's order must select exactly that `(loader, definition)` pair for the name
///   the class declares ([`crate::providers::UNBOUND_DEFINITION`] otherwise) — the same checks the
///   direct read performs, decided from the facts the preparation established instead of a second
///   read of the same bytes.
///
/// What it deliberately does **not** do: it stores nothing, memoizes nothing and owns nothing of the
/// prepared class beyond the borrow, so the caller keeps owning the class lifecycle (one
/// preparation, its bodies decoded one at a time, the facts released when the class task ends). A
/// caller that has no prepared class uses [`analyze_method_ir`] and gets the same report from the
/// request's own read.
pub fn analyze_prepared_method_ir(
    content: &[ArtifactSnapshot],
    prepared: &PreparedClass<'_>,
    request: &MethodAnalysisRequest,
    budget: &mut Budget,
) -> Result<MethodIrAnalysis> {
    Ok(analyze_request(content, request, DriverInput::Prepared(prepared), budget)?.into_analysis())
}

/// One member's IR demand under a closure the caller owns: the driver half of
/// `HeaderDemandScope::analyze_member_ir`, and the one entry a scope hands that method to.
///
/// The legacy entries above state a whole request and run over a closure of their own. A
/// demand-driven consumer already holds the one environment, the one environment decision and the
/// one header closure of its request ([`HeaderDemandScope`]) and names one member of one selected
/// class by its exact physical identity; this entry runs exactly the run the legacy entries run —
/// the same stage and schedule validation, the same passes under the same budget, the same stops,
/// the same charges and the same report planes under the same environment decision — with the
/// demand **borrowed** ([`MemberIrDemand`]) instead of an owned request that clones the
/// environment, and with every read recorded in `closure` instead of in a closure of this entry's
/// own. The environment is the closure's: the content it was validated against is not handed over
/// again, because the caller validated it once ([`crate::environment::validate_environment`]) and
/// every member demand of the same request reuses that decision.
///
/// What the caller states, and what the report states back:
///
/// * `defining_loader` is the loader that defines the member's class. The driver read is bound
///   to it exactly as the legacy read is bound to the request's load domain — that loader's own
///   order has to select the `(loader, definition)` pair for the name the class declares
///   ([`crate::providers::HeaderClosure::bind_definition`]) — and it anchors the frames' named
///   references, because JVMS 5.4.3.1 resolves the names a class file holds from that class's
///   defining loader. The report's `loader` is this loader, which is the value the legacy entry
///   publishes too;
/// * `reason` reaches the read record as given. The report's `reads` holds the records this
///   demand **added** to `closure`: a header the closure had already read under the same
///   `(loader, definition)` binding is not recorded a second time, so the caller's own confirmed
///   reads stay the one cumulative list;
/// * the report's `environment_identity` is the caller's validated decision for
///   `demand.environment` ([`crate::environment::validate_environment`]), cloned into the report
///   exactly as a legacy request clones the decision it reached itself; `problems` is that same
///   decision, so a rejected environment yields the `environment_problems` and the unperformed run
///   a legacy request gets, and nothing is read. The decision is the caller's because a scope
///   reaches it once and every member demand of the same request reuses it — nothing here
///   validates the environment a second time;
/// * `source` says where the driver member's class comes from ([`DriverInput`]): an identity read
///   through `closure`, a class the caller prepared (its own shared body decode), or a header the
///   caller already holds with the bytes it was read from.
///
/// A stop is never an absence: a budget stop, a cancellation, an unbound definition or a damaged
/// body is the report's own stage state, execution and diagnostics — the same mapping the legacy
/// entries publish. `Err` is reserved for the demand's own shape refusals, the ones the legacy
/// entries raise too: a stage list that is empty or that the pass table cannot serve.
pub(crate) fn analyze_member_ir_in_scope(
    closure: &mut crate::providers::HeaderClosure<'_>,
    demand: &MemberIrDemand<'_>,
    problems: &[EnvironmentProblem],
    environment_identity: &EnvironmentIdentity,
    source: DriverInput<'_>,
    budget: &mut Budget,
) -> Result<MethodIrAnalysis> {
    crate::ir::validate_stages(demand.stages)?;
    run_demand(
        closure,
        demand,
        problems,
        environment_identity,
        source,
        budget,
    )
    .map(Analyzed::into_analysis)
}

/// The legacy entries' run: one validated request over a closure of its own.
///
/// The legacy entries differ in one thing only — where the driver member's class is read — and
/// everything behind that is the one driver every consumer shares ([`run_demand`]): a fresh
/// closure over the request's own environment, the environment decision the request's entry
/// reaches itself, the request's demand ([`MethodAnalysisRequest::demand`]) and the source. A
/// prepared input cannot take a second path through the request checks, the environment check or
/// the passes.
fn analyze_request(
    content: &[ArtifactSnapshot],
    request: &MethodAnalysisRequest,
    source: DriverInput<'_>,
    budget: &mut Budget,
) -> Result<Analyzed> {
    analyze_request_with_read_mode(content, request, source, EntryReadMode::Direct, budget)
}

fn analyze_request_with_read_mode(
    content: &[ArtifactSnapshot],
    request: &MethodAnalysisRequest,
    source: DriverInput<'_>,
    read_mode: EntryReadMode,
    budget: &mut Budget,
) -> Result<Analyzed> {
    crate::ir::validate_request(content, request)?;
    let mut closure = crate::providers::HeaderClosure::new(content, &request.environment)
        .with_read_mode(read_mode);
    let (problems, environment_identity) =
        crate::environment::validate_environment(content, &request.environment);
    run_demand(
        &mut closure,
        &request.demand(),
        &problems,
        &environment_identity,
        source,
        budget,
    )
}

/// Where the `raw_facts` pass reads the driver member's class from.
///
/// One member IR demand reads one class: the definition it names. Read here, it is one header
/// read by identity through the closure the demand runs under — the read whose bytes the body is
/// decoded from. Held by the caller already, it is a [`PreparedClass`] or a header with the bytes
/// it was read from, and this pass consumes that evidence instead of repeating the read. All are
/// the same pass with the same facts; this names the one difference between them, and it is
/// deliberately demand-local: no value of this type outlives the call that built it, and nothing
/// of the class is stored beside it.
#[derive(Clone, Copy)]
pub(crate) enum DriverInput<'a> {
    /// The demand's own content: one header read by identity, as every single-method request does.
    Content,
    /// A class the caller already prepared for this demand's own definition.
    Prepared(&'a PreparedClass<'a>),
    /// The header of the definition the caller already holds, with the verified bytes it was read
    /// from. Nothing is materialized or parsed again: the loader binding is the prepared read's
    /// own check, and the body is decoded from these bytes as the identity read decodes its own.
    KnownHeader {
        facts: &'a Arc<ClassFacts>,
        bytes: &'a [u8],
    },
}

/// One demand's report, and what its run produced.
struct Analyzed {
    /// The report of the run, assembled from the validated demand and the run itself.
    report: MethodAnalysisReport,
    /// The read-only payload of the tables the run published ([`MethodIr`]).
    ir: MethodIr,
    /// The trusted read this run's driver class was read as, when the run read one itself: the read
    /// the `raw_facts` pass consumed, handed over so a consumer of the same class does not read it
    /// again.
    read: Option<PreparedClassRead>,
}

impl Analyzed {
    /// The report and the payload of the run, as [`analyze_method_ir`] publishes them.
    fn into_analysis(self) -> MethodIrAnalysis {
        MethodIrAnalysis::new(self.report, self.ir)
    }

    /// The same analysis, handing over the read the run performed
    /// ([`analyze_method_ir_owning_the_read`]).
    fn into_owning(self) -> AnalyzedMethod {
        let Self { report, ir, read } = self;
        AnalyzedMethod {
            analysis: MethodIrAnalysis::new(report, ir),
            read,
        }
    }
}

/// The one driver entry: validates the schedule of one member IR demand and runs it, through the
/// closure its reads are recorded in, under the environment decision the caller already reached.
///
/// The run is constructed in one place because one demand gets one run: every entry above differs
/// only in what it hands back from this, never in what was performed, charged or stopped. The
/// environment decision is an input for the same reason the closure is: a legacy request reaches
/// it right before this call, and a scope reaches it once for every member demand of its request,
/// so neither path validates the environment a second time per member.
fn run_demand(
    closure: &mut crate::providers::HeaderClosure<'_>,
    demand: &MemberIrDemand<'_>,
    problems: &[EnvironmentProblem],
    environment_identity: &EnvironmentIdentity,
    source: DriverInput<'_>,
    budget: &mut Budget,
) -> Result<Analyzed> {
    let scheduled = crate::passes::validate_requested_stages(demand.stages)?;
    let (run, ir, read) = if problems.is_empty() {
        run_method_analysis(closure, demand, source, scheduled, budget)
    } else {
        // A rejected environment never yields a definition and never starts a read, so the
        // pipeline is not run at all; the report names the problems and the capability that did
        // not run, and no pass published a table for the payload to hold.
        (
            crate::ir::AnalysisRun::not_performed(
                &scheduled
                    .iter()
                    .map(|pass| pass.phase.stage())
                    .collect::<Vec<_>>(),
                crate::ir::METHOD_ANALYSIS_NOT_IMPLEMENTED,
                budget,
            ),
            MethodIr::new(None, None, None, None, None, Vec::new(), None),
            None,
        )
    };
    Ok(Analyzed {
        report: crate::ir::analysis_report(
            demand,
            problems.to_vec(),
            environment_identity.clone(),
            run,
        ),
        ir,
        read,
    })
}

/// Reports a scheduled pass this build does not implement: its stage fails under
/// `ir_pass_not_implemented`, the phases behind it stay `NotPerformed`, and the run terminates
/// as the unsupported capability it is.
fn report_unimplemented(
    run: &mut crate::ir::AnalysisRun,
    index: usize,
    phase: IrPhase,
    budget: &Budget,
) -> ExecutionReport {
    run.stages[index].state = StageState::Failed {
        code: IR_PASS_NOT_IMPLEMENTED.to_string(),
    };
    run.diagnostics.push(Diagnostic {
        code: IR_PASS_NOT_IMPLEMENTED.to_string(),
        severity: DiagnosticSeverity::Error,
        message: format!(
            "the phase `{}` is not implemented in this engine build: the phases before it ran, \
             and this request has no result for it or for the phases behind it",
            phase.code()
        ),
        provenance: None,
    });
    ExecutionReport::Failed {
        reason: TerminationReason::Unsupported {
            code: IR_PASS_NOT_IMPLEMENTED.to_string(),
        },
        usage: budget.usage(),
    }
}

/// What the scheduled passes of one method-analysis request produced: the run, and the read-only
/// payload of the tables it published ([`MethodIr`]).
///
/// The ledger is the single accounting path (3.2): every pass publishes its facts through
/// [`FactLedger::apply`], and it is applied only after the pass completed, so a stopped run
/// keeps exactly the facts of its last valid phase and `last_completed` stays the highest
/// *completed* phase. The first stop governs the run's termination; the stage results name
/// every pass the run reached, and the passes behind a stop stay `NotPerformed`.
///
/// What "raw" means for the implemented passes is 3.3's contract: `raw_facts` projects the
/// reader's own facts (1.2) and `raw_cfg` builds the blocks, edges, instruction-level throw
/// sites, handler facts and effect facts of the decoded prefix, marking a body whose decode
/// stopped early as `Partial` instead of pretending the graph covers the whole method.
/// `legacy_normalization` is 3.4's contract over that graph: one call context per `jsr` site,
/// the return point of every `ret` from the context that owns it, the exception records that
/// cross a call, and a reported refusal — dialect violation or unestablished call graph —
/// instead of an invented one. `canonical_cfg` is 3.5's contract over exactly those contexts:
/// the bounded clone normalization, which publishes a canonical graph, stops under
/// `ir_legacy_normalization_unbounded` when its own bound is reached, and is the artifact that
/// makes the report's quality plane `Conservative`. `frame` is 4.1–4.2's contract over that graph:
/// the descriptor-driven slot state of every block the entry reaches, with the initialization
/// conversions of a constructor call applied to every alias of the token it was given, which stops
/// under `ir_frame_deferred` where an uninitialized value stands in a place that would need a
/// conversion this build does not define and under `ir_frame_inconsistent` where the bytes
/// contradict themselves.
#[allow(
    clippy::type_complexity,
    reason = "one run's three products (its report state, its payload and the read it consumed) \
              returned together; a struct for them would be a fourth public type for one caller"
)]
fn run_method_analysis(
    closure: &mut crate::providers::HeaderClosure<'_>,
    request: &MemberIrDemand<'_>,
    source: DriverInput<'_>,
    scheduled: &[PassDescriptor],
    budget: &mut Budget,
) -> (crate::ir::AnalysisRun, MethodIr, Option<PreparedClassRead>) {
    crate::observation::started(crate::observation::PIPELINE);
    let mut run = crate::ir::AnalysisRun {
        body: MethodBodyState::NotInspected,
        stages: scheduled
            .iter()
            .map(|pass| StageResult {
                stage: pass.phase.stage(),
                state: StageState::NotPerformed,
            })
            .collect(),
        reads: Vec::new(),
        coverage: Coverage::not_requested(),
        quality: crate::ir::Quality::Fallback,
        execution: ExecutionReport::Complete {
            usage: budget.usage(),
        },
        diagnostics: Vec::new(),
    };
    let mut ledger = FactLedger::new();
    let mut stop: Option<ExecutionReport> = None;
    let mut facts: Option<Arc<MethodCodeFacts>> = None;
    // The class file's version, as the reader classifies it, and the raw graph of this run:
    // `legacy_normalization` reads both, and both are facts of the passes that already completed.
    // The classification travels with the read instead of the two version fields coming back
    // together, so the rules that decide a dialect are read from one authority — the reader's own
    // (`jarde_reader::classfile::version_capability`) — rather than restated per pass.
    let mut version: Option<VersionCapability> = None;
    let mut raw: Option<crate::cfg::RawCfgOutcome> = None;
    // The call contexts 3.4b established, kept for `canonical_cfg` (3.5): the payload stays in
    // this run, so the cloning pass consumes the proven contexts instead of re-deriving them.
    let mut contexts: Option<crate::call_context::CallContexts> = None;
    // Whether this run published a canonical graph: the one artifact that makes the report's
    // quality `Conservative` instead of `Fallback`.
    let mut canonical_cfg: Option<Box<crate::canonical::CanonicalCfg>> = None;
    // The declaration facts the `frame` pass reads beside the body and the graph — the member's
    // flags, the class file's own name and its constant pool — which are part of the one header
    // read `raw_facts` performed.
    let mut declaration: Option<FrameDeclaration> = None;
    // What the located member's own declaration says (P3 3.1): the flags, the raw name and
    // descriptor, the parameter slots they imply and the identity the read was bound to. It is read
    // off the same header read `raw_facts` performs — the member it located — and travels in the
    // payload, so a consumer above this crate reads the class file's own statement instead of
    // assuming anything about the member or reading the class a second time.
    let mut member: Option<Box<MethodDeclaration>> = None;
    // The frames 4.1 published. 4.2 is their first consumer, so the payload stays in this run
    // under the same plan the canonical graph is kept under — and it is what the run hands over
    // to the recovery layer (P3 1.1).
    let mut frame_table: Option<Box<crate::frame::FrameTable>> = None;
    // The names 4.3 published, over exactly those frames and the canonical graph: the artifact the
    // next slice consumes, kept in this run for the same reason and handed over with it.
    let mut ssa_table: Option<Box<crate::ssa::SsaTable>> = None;
    // The trusted read the `raw_facts` pass consumed, when it consumed one: it travels out of this
    // run so a consumer of the same class (the recovery presentation's callee read) does not read
    // the definition again.
    let mut read = None;
    for (index, pass) in scheduled.iter().enumerate() {
        if !implemented(pass.phase) {
            stop = stop.or(Some(report_unimplemented(
                &mut run, index, pass.phase, budget,
            )));
            break;
        }
        match pass.phase {
            IrPhase::RawFacts => {
                let decoded = match read_driver(closure, request, source, &mut run, budget) {
                    Ok(DriverRead::Decoded {
                        facts,
                        version: read_version,
                        declaration: read_declaration,
                        member: read_member,
                        class_read,
                    }) => {
                        version = Some(read_version);
                        declaration = Some(read_declaration);
                        member = read_member;
                        read = class_read;
                        facts
                    }
                    Ok(DriverRead::DeclaredWithoutBody(class_read)) => {
                        // The member declares no body: no pass can run, and the request is
                        // complete as far as its input allows. Every scheduled stage stays
                        // `NotPerformed`, which is what "no phase ran" means, and the body fact
                        // says why.
                        read = class_read;
                        break;
                    }
                    Err(error) => {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                        break;
                    }
                };
                // The reader's own stop is a fact of this pass: the facts it returned are the
                // reliable prefix, so the stage is `Partial` and the request keeps the
                // reader's reason instead of a second, invented one.
                if let Some((execution, diagnostic)) = reader_stop(&decoded, budget) {
                    run.stages[index].state = StageState::Partial;
                    run.diagnostics.push(diagnostic);
                    stop = stop.or(Some(execution));
                } else {
                    run.stages[index].state = StageState::Completed;
                }
                if let Err(error) = ledger.apply(pass) {
                    // Unreachable while the table is the one the schedule was validated
                    // against; a ledger refusal would still be a stop, not a silent publish.
                    let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                    run.stages[index].state = stage_state(&execution);
                    run.diagnostics.push(diagnostic);
                    stop = stop.or(Some(execution));
                    break;
                }
                let cancelled = matches!(decoded.execution, ExecutionReport::Cancelled { .. });
                facts = Some(decoded);
                if cancelled {
                    // A cancelled request performs no further pass; a budget or decode stop
                    // over a reliable prefix does, because the graph of that prefix is still a
                    // sound part of the answer.
                    break;
                }
            }
            IrPhase::RawCfg => {
                let Some(decoded) = facts.as_ref() else {
                    // This pass requires what `raw_facts` publishes, so a run that reached it
                    // without those facts is the ledger's own `ir_pass_prerequisite_missing`:
                    // the same single accounting path decides it, instead of a second copy of
                    // the check here (the schedule validation makes it unreachable).
                    if let Err(error) = ledger.apply(pass) {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                    }
                    break;
                };
                crate::observation::started(crate::observation::RAW_CFG);
                match crate::cfg::raw_cfg(decoded, budget) {
                    Ok(outcome) => {
                        if let Err(error) = ledger.apply(pass) {
                            let (execution, diagnostic) =
                                crate::ir::terminal(&error, budget.usage());
                            run.stages[index].state = stage_state(&execution);
                            run.diagnostics.push(diagnostic);
                            stop = stop.or(Some(execution));
                            break;
                        }
                        run.stages[index].state = if outcome.cfg.completeness.is_complete() {
                            StageState::Completed
                        } else {
                            StageState::Partial
                        };
                        // The graph and the effect facts are the raw pass's own payload: 3.4/3.5
                        // consume them, the report keeps publishing their status planes, and they
                        // stay out of the handoff of P3 1.1, which publishes the canonical tables of
                        // this run instead of this raw one. The payload stays in this run because
                        // the next pass reads it.
                        crate::observation::published(crate::observation::RAW_CFG);
                        raw = Some(outcome);
                    }
                    Err(error) => {
                        let (execution, diagnostic) = raw_cfg_failure(&error, decoded, budget);
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                        break;
                    }
                }
            }
            IrPhase::LegacyNormalization => {
                let (Some(decoded), Some(raw), Some(version)) =
                    (facts.as_ref(), raw.as_ref(), version.as_ref())
                else {
                    // The pass requires the facts of the two passes before it, so a run that
                    // reached it without them is the ledger's own `ir_pass_prerequisite_missing`
                    // (the schedule validation makes it unreachable).
                    if let Err(error) = ledger.apply(pass) {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                    }
                    break;
                };
                // The format's own version rule comes first, because this is the phase that reads
                // the class file's version at all: a major below the minimum the format defines,
                // or a modern minor that is neither 0 nor 65535, is not a dialect to normalize but
                // a version the format has no class file for. The verdict and its wording are the
                // reader's own — the same code, message and `Error` severity the header plan
                // publishes for these bytes — and the run keeps what the phases before this one
                // produced: the raw facts and the raw graph of the body stay published, nothing
                // canonical is built over them, and the reason travels with them.
                //
                // Whether such a body is *readable* is a different question and stays a different
                // plane: the decode of the body and its coverage are the `raw_facts` facts above,
                // and `verification` stays `NotPerformed` whatever this refusal says about the
                // version.
                if let Some(refusal) = version_rule_diagnostic(version) {
                    let code = refusal.code.clone();
                    run.stages[index].state = StageState::Failed { code: code.clone() };
                    run.diagnostics.push(Diagnostic {
                        code: code.clone(),
                        severity: refusal.severity,
                        message: format!(
                            "{}: the raw facts and the raw graph of this body are kept, and the \
                             method builds no call contexts",
                            refusal.message
                        ),
                        provenance: None,
                    });
                    stop = stop.or(Some(ExecutionReport::Failed {
                        reason: TerminationReason::Error { code },
                        usage: budget.usage(),
                    }));
                    break;
                }
                crate::observation::started(crate::observation::CONTEXTS);
                match crate::call_context::call_contexts(
                    decoded,
                    raw,
                    version.version.major,
                    budget,
                ) {
                    Ok(crate::call_context::CallContextOutcome::Established(established)) => {
                        if let Err(error) = ledger.apply(pass) {
                            let (execution, diagnostic) =
                                crate::ir::terminal(&error, budget.usage());
                            run.stages[index].state = stage_state(&execution);
                            run.diagnostics.push(diagnostic);
                            stop = stop.or(Some(execution));
                            break;
                        }
                        // The fact covers the decoded prefix: on a body whose decode stopped
                        // early the stage is `Partial` for the same reason `raw_cfg` is, and no
                        // second diagnostic repeats what the reader already reported.
                        run.stages[index].state = if raw.cfg.completeness.is_complete() {
                            StageState::Completed
                        } else {
                            StageState::Partial
                        };
                        // The contexts are a payload of this run alone: they stay in it because the
                        // canonical CFG pass consumes exactly this payload instead of re-deriving
                        // any return point (3.5), and the read-only handoff of P3 1.1 publishes the
                        // canonical graph rather than the contexts it was built from.
                        crate::observation::published(crate::observation::CONTEXTS);
                        contexts = Some(established);
                    }
                    Ok(crate::call_context::CallContextOutcome::Forbidden { message }) => {
                        // A dialect violation, not a limitation: the raw facts are kept, the
                        // method gets no call contexts and must not enter the canonical CFG.
                        let code = crate::call_context::IR_LEGACY_OPCODE_FORBIDDEN.to_string();
                        run.stages[index].state = StageState::Failed { code: code.clone() };
                        run.diagnostics.push(Diagnostic {
                            code: code.clone(),
                            severity: DiagnosticSeverity::Error,
                            message,
                            provenance: None,
                        });
                        stop = stop.or(Some(ExecutionReport::Failed {
                            reason: TerminationReason::Error { code },
                            usage: budget.usage(),
                        }));
                        break;
                    }
                    Ok(crate::call_context::CallContextOutcome::Unresolved { message }) => {
                        // The raw facts are the part of the answer that survives: the run is
                        // partial under the pass's own code, and no call graph was invented.
                        let code = crate::call_context::IR_CALL_CONTEXT_UNRESOLVED.to_string();
                        run.stages[index].state = StageState::Partial;
                        run.diagnostics.push(Diagnostic {
                            code: code.clone(),
                            severity: DiagnosticSeverity::Warning,
                            message,
                            provenance: None,
                        });
                        stop = stop.or(Some(ExecutionReport::Partial {
                            reason: TerminationReason::Error { code },
                            usage: budget.usage(),
                        }));
                        break;
                    }
                    Err(error) => {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                        break;
                    }
                }
            }
            IrPhase::CanonicalCfg => {
                let (Some(decoded), Some(raw), Some(contexts)) =
                    (facts.as_ref(), raw.as_ref(), contexts.as_ref())
                else {
                    // The pass requires the facts of the passes before it, so a run that reached
                    // it without them is the ledger's own `ir_pass_prerequisite_missing` (the
                    // schedule validation makes it unreachable).
                    if let Err(error) = ledger.apply(pass) {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                    }
                    break;
                };
                crate::observation::started(crate::observation::CANONICAL);
                match crate::canonical::canonical_cfg(
                    decoded,
                    raw,
                    contexts,
                    request.method,
                    budget,
                ) {
                    Ok(crate::canonical::CanonicalOutcome::Canonical(graph)) => {
                        if let Err(error) = ledger.apply(pass) {
                            let (execution, diagnostic) =
                                crate::ir::terminal(&error, budget.usage());
                            run.stages[index].state = stage_state(&execution);
                            run.diagnostics.push(diagnostic);
                            stop = stop.or(Some(execution));
                            break;
                        }
                        // The graph covers the decoded prefix: a body whose decode stopped early
                        // gets the canonical graph of that prefix and says so, exactly like the
                        // two passes before it.
                        run.stages[index].state = if graph.completeness.is_complete() {
                            StageState::Completed
                        } else {
                            StageState::Partial
                        };
                        // The graph is the first table of the read-only handoff (P3 1.1): the run
                        // keeps it for the passes above and hands it over in its payload, and the
                        // report's quality plane is about the fact that it exists and nothing else.
                        crate::observation::published(crate::observation::CANONICAL);
                        canonical_cfg = Some(graph);
                    }
                    Ok(crate::canonical::CanonicalOutcome::Fallback { message }) => {
                        // The normalization stopped on a bound of its own: the raw bytecode facts
                        // and the proven call contexts are what survives, the canonical fact is
                        // not published, and the pass says why instead of completing over a graph
                        // it could not build.
                        let code = crate::canonical::IR_LEGACY_NORMALIZATION_UNBOUNDED.to_string();
                        run.stages[index].state = StageState::Partial;
                        run.diagnostics.push(Diagnostic {
                            code: code.clone(),
                            severity: DiagnosticSeverity::Warning,
                            message,
                            provenance: None,
                        });
                        stop = stop.or(Some(ExecutionReport::Partial {
                            reason: TerminationReason::Error { code },
                            usage: budget.usage(),
                        }));
                        break;
                    }
                    Err(error) => {
                        let (execution, diagnostic) = canonical_failure(&error, budget);
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                        break;
                    }
                }
            }
            IrPhase::Frame => {
                let (Some(decoded), Some(graph), Some(declaration)) =
                    (facts.as_ref(), canonical_cfg.as_ref(), declaration.as_ref())
                else {
                    // The pass requires the facts of the passes before it, so a run that reached
                    // it without them is the ledger's own `ir_pass_prerequisite_missing` (the
                    // schedule validation makes it unreachable).
                    if let Err(error) = ledger.apply(pass) {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                    }
                    break;
                };
                let method = frame_method(request, declaration);
                crate::observation::started(crate::observation::FRAMES);
                match crate::frame::frames(decoded, graph, &method, budget) {
                    Ok(FrameOutcome::Frames(table)) => {
                        if let Err(error) = ledger.apply(pass) {
                            let (execution, diagnostic) =
                                crate::ir::terminal(&error, budget.usage());
                            run.stages[index].state = stage_state(&execution);
                            run.diagnostics.push(diagnostic);
                            stop = stop.or(Some(execution));
                            break;
                        }
                        // The frames cover the decoded prefix: a body whose decode stopped early
                        // gets the frames of that prefix and says so, like every pass before this
                        // one.
                        run.stages[index].state = if graph.completeness.is_complete() {
                            StageState::Completed
                        } else {
                            StageState::Partial
                        };
                        // The table is a table of the read-only handoff (P3 1.1): 4.2 reads it, and
                        // the run hands it over in its payload beside the graph it was derived
                        // from.
                        crate::observation::published(crate::observation::FRAMES);
                        frame_table = Some(table);
                    }
                    Ok(FrameOutcome::Unsupported { message }) => {
                        // A state this build does not prove — an uninitialized value used where
                        // only an initialized reference is meaningful, which no conversion here
                        // defines and which this pass does not call illegal either. The phases
                        // before this one keep their facts, no `Frames` fact is published, and the
                        // reason is the frame slice's own boundary code rather than a claim about
                        // the bytes.
                        let code = IR_FRAME_DEFERRED.to_string();
                        run.stages[index].state = StageState::Partial;
                        run.diagnostics.push(Diagnostic {
                            code: code.clone(),
                            severity: DiagnosticSeverity::Warning,
                            message,
                            provenance: None,
                        });
                        stop = stop.or(Some(ExecutionReport::Partial {
                            reason: TerminationReason::Error { code },
                            usage: budget.usage(),
                        }));
                        break;
                    }
                    Ok(FrameOutcome::Inconsistent { message }) => {
                        // The body contradicts itself: the frames before the fault are not a
                        // partial answer about a state that never existed, so nothing is
                        // published and the code says what happened. The severity is the one the
                        // reader's own stops use for a damaged method — an error, unlike the
                        // boundary of this build above.
                        let code = IR_FRAME_INCONSISTENT.to_string();
                        run.stages[index].state = StageState::Partial;
                        run.diagnostics.push(Diagnostic {
                            code: code.clone(),
                            severity: DiagnosticSeverity::Error,
                            message,
                            provenance: None,
                        });
                        stop = stop.or(Some(ExecutionReport::Partial {
                            reason: TerminationReason::Error { code },
                            usage: budget.usage(),
                        }));
                        break;
                    }
                    Err(error) => {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                        break;
                    }
                }
            }
            IrPhase::Ssa => {
                let (Some(decoded), Some(graph), Some(published), Some(declaration)) = (
                    facts.as_ref(),
                    canonical_cfg.as_ref(),
                    frame_table.as_ref(),
                    declaration.as_ref(),
                ) else {
                    // The pass requires what the passes before it publish, so a run that reached it
                    // without them is the ledger's own `ir_pass_prerequisite_missing` (the schedule
                    // validation makes it unreachable).
                    if let Err(error) = ledger.apply(pass) {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                    }
                    break;
                };
                let method = frame_method(request, declaration);
                crate::observation::started(crate::observation::SSA);
                match crate::ssa::ssa(decoded, graph, published, &method, budget) {
                    Ok(SsaOutcome::Ssa(names)) => {
                        if let Err(error) = ledger.apply(pass) {
                            let (execution, diagnostic) =
                                crate::ir::terminal(&error, budget.usage());
                            run.stages[index].state = stage_state(&execution);
                            run.diagnostics.push(diagnostic);
                            stop = stop.or(Some(execution));
                            break;
                        }
                        // The names cover the decoded prefix, like every pass before this one: a
                        // body whose decode stopped early gets the names of that prefix and says so.
                        run.stages[index].state = if graph.completeness.is_complete() {
                            StageState::Completed
                        } else {
                            StageState::Partial
                        };
                        // The table is a table of the read-only handoff (P3 1.1): the run hands it
                        // over in its payload, and the effect facts it carries are the canonical
                        // graph's own `Effects`, which this pass re-publishes — the
                        // canonicalization invalidated the raw pass's copy.
                        crate::observation::published(crate::observation::SSA);
                        ssa_table = Some(names);
                    }
                    Ok(SsaOutcome::Inconsistent { message }) => {
                        // The frames, the graph and the instructions of this body contradict each
                        // other about a slot. Like every contradiction in this pipeline, it is an
                        // error rather than a boundary of this build, nothing is published, and the
                        // phases before this one keep their facts.
                        let code = IR_SSA_INCONSISTENT.to_string();
                        run.stages[index].state = StageState::Partial;
                        run.diagnostics.push(Diagnostic {
                            code: code.clone(),
                            severity: DiagnosticSeverity::Error,
                            message,
                            provenance: None,
                        });
                        stop = stop.or(Some(ExecutionReport::Partial {
                            reason: TerminationReason::Error { code },
                            usage: budget.usage(),
                        }));
                        break;
                    }
                    Err(error) => {
                        let (execution, diagnostic) = crate::ir::terminal(&error, budget.usage());
                        run.stages[index].state = stage_state(&execution);
                        run.diagnostics.push(diagnostic);
                        stop = stop.or(Some(execution));
                        break;
                    }
                }
            }
        }
    }
    // Quality of the produced artifact: the canonical CFG is the artifact this slice produces,
    // so a run that published one is `Conservative`, and a run that never got there — because it
    // stopped, or because the caller never scheduled the pass — is `Fallback`. The plane is about
    // the artifact and not about the coverage or the termination: a canonical graph of a
    // truncated prefix is still the faithful low-level structure it is.
    run.quality = if canonical_cfg.is_some() {
        crate::ir::Quality::Conservative
    } else {
        crate::ir::Quality::Fallback
    };
    // A published frame table always holds the entry block of the body it describes: it is the
    // one state the fixpoint starts from. The check is what keeps the payload of this run tied to
    // the fact the ledger recorded instead of becoming an unread local.
    debug_assert!(
        frame_table
            .as_ref()
            .is_none_or(|table| !table.blocks().is_empty()),
        "a published frame table holds at least the entry state"
    );
    // The same property for the names 4.3 published: a table of a body whose entry block the
    // frames hold always names at least that block, so an empty one would mean the payload of this
    // run lost the fact the ledger recorded.
    debug_assert!(
        ssa_table
            .as_ref()
            .is_none_or(|table| !table.blocks().is_empty()),
        "a published SSA table names at least the entry block"
    );
    run.execution = match stop {
        // The usage of the whole request, under whichever termination stopped it first.
        Some(execution) => jarde_reader::accounting::with_usage(execution, budget.usage()),
        None => ExecutionReport::Complete {
            usage: budget.usage(),
        },
    };
    // What this run hands over (P3 1.1): the very tables the passes published, moved into the
    // payload in phase order, each present exactly when its pass published one. Nothing here
    // re-derives an artifact from the report, and nothing was read, charged or run again to build
    // it — a stopped run hands over the tables it published before the stop, and a run that never
    // reached a pass hands over `None` for it.
    //
    // The decode facts the `raw_facts` pass read travel with them (P3 1.3b): the body and the
    // class's constant pool are the one source of the symbolic vocabulary a presentation needs,
    // and moving them in is a move — no pass is re-run, nothing is re-read and nothing is
    // charged twice for it. The block that owns the pool is the same header read that filled every
    // pass above, so the pool handed over is the pool those passes read. The class's
    // `BootstrapMethods` table travels the same way (P3 2.1): it is the one fact an
    // `invokedynamic`'s bootstrap index resolves against, and it was read by that same header read.
    let (fact_bundle, bootstrap_methods) = match declaration {
        Some(declaration) => (Some(declaration.facts), declaration.bootstrap_methods),
        None => (None, Vec::new()),
    };
    let ir = MethodIr::new(
        canonical_cfg,
        frame_table,
        ssa_table,
        facts,
        fact_bundle,
        bootstrap_methods,
        member,
    );
    crate::observation::published(crate::observation::PIPELINE);
    (run, ir, read)
}

/// What the `raw_facts` pass found for the driver method.
///
/// 完整解码事实由当前类任务共享，IR 仅持有同一 Arc；派生表仍属于各次 run。
/// The decoded facts are indirect because they are much larger than the alternative: the enum is
/// built once per request and passed on to the next pass, and the indirection keeps the common
/// path from moving a `MethodCodeFacts` by value twice. The class file's version travels with them
/// — as the reader classifies it, which is what the format's own version rule needs — because the
/// dialect decisions of the later passes are the class file's version alone and nothing else
/// ([`crate::ir::AnalysisStage::LegacyNormalization`]).
enum DriverRead {
    /// The member has a body and the reader decoded (at least a prefix of) it.
    Decoded {
        facts: Arc<MethodCodeFacts>,
        version: VersionCapability,
        /// The declaration facts the later passes need beside the body.
        declaration: FrameDeclaration,
        /// What the located member's own declaration says about the member (P3 3.1), from the same
        /// header read that located it and decoded the body — together with what that read states
        /// about the class declaring it (its `this_class` and its access flags), so a consumer that
        /// has to know which kind of class the member belongs to reads this run's own evidence.
        /// Boxed for the same reason `facts` is:
        /// the enum is moved once per request and the common path is the one that does not move a
        /// `MethodDeclaration` by value.
        member: Option<Box<MethodDeclaration>>,
        /// The trusted read this body came from, when the pass read one itself
        /// ([`DriverInput::Content`]): the read a consumer of the same class consumes instead of
        /// reading the definition again. `None` for [`DriverInput::Prepared`] and
        /// [`DriverInput::KnownHeader`], whose evidence is the caller's own and stays the caller's
        /// own.
        class_read: Option<PreparedClassRead>,
    },
    /// The member's own declaration says it has no body: there is nothing to analyze, and that
    /// is a fact about the member rather than a failure of the request. The class was still read to
    /// state that, so the read travels with it when this pass performed one.
    DeclaredWithoutBody(Option<PreparedClassRead>),
}

/// The declaration facts a later pass reads beside the decoded body.
///
/// They come from the one header read `raw_facts` performs and are kept instead of read again:
/// whether the member is static and what it is called decide the entry frame, the class file's
/// own name is the type of an initialized `this`, and its constant pool is where the descriptor
/// of every `invoke*`, field access, `ldc` and array creation lives. The pool is moved out of the
/// header facts, so the request holds exactly one copy of it.
struct FrameDeclaration {
    /// Raw access flags of the member.
    access_flags: u16,
    /// The class's own facts, as the shared handle of the read that produced them: the class file's
    /// internal name (`this_class`), its superclass, its constant pool and its attribute shells.
    ///
    /// The frame pass reads the name as the type of an initialized `this`, the superclass for one
    /// decision — whether an `invokespecial <init>` of that class is one of the two constructor
    /// calls JVMS 4.9.2 lets an instance initialization method make on its own uninitialized `this`
    /// — and the pool for every descriptor a named reference needs. All of it is the class file's
    /// own statement, taken from the one header read this request already performed, and shared
    /// rather than copied per method.
    facts: Arc<ClassFacts>,
    /// The class's `BootstrapMethods` table, in attribute order; empty when it declares none.
    ///
    /// The one fact an `invokedynamic`'s `bootstrap_method_attr_index` resolves against, read from
    /// the same attribute enumeration the member was located in (P3 2.1). A class without the
    /// attribute reads nothing for it.
    bootstrap_methods: Vec<BootstrapMethodFacts>,
}

/// The declaration facts one IR pass reads beside the body and the graph, as the frame-family
/// passes take them.
///
/// `frame` and `ssa` read the same view of the member and its class: the flags and name decide the
/// entry frame, the descriptor decides the parameter slots and the `invoke*` shapes, the class's
/// own name is the type of an initialized `this` and its superclass is the one other constructor
/// call JVMS 4.9.2 permits, the pool is where every descriptor lives, and the loader is the anchor
/// of this demand's named references: the loader that defines the member's class, which the
/// driver read was bound to. One constructor keeps the two passes reading one view instead of two
/// copies of it.
fn frame_method<'a>(
    request: &'a MemberIrDemand<'_>,
    declaration: &'a FrameDeclaration,
) -> FrameMethod<'a> {
    FrameMethod {
        access_flags: declaration.access_flags,
        name: &request.method.name.0,
        descriptor: &request.method.descriptor.0,
        owner: &declaration.facts.this_class.raw().0,
        super_class: declaration
            .facts
            .super_class
            .as_ref()
            .map(|name| name.raw().0.as_slice()),
        pool: &declaration.facts.constant_pool,
        loader: request.defining_loader,
    }
}

/// Reads the driver member through the source the demand runs under.
///
/// The passes below ([`read_driver_method`], [`read_prepared_driver_method`] and
/// [`read_known_header_driver_method`]) differ only in where the class comes from; all answer with
/// the same [`DriverRead`] and fill the same planes of `run`, so the pipeline behind this dispatch
/// — every pass, every stop and every table — cannot tell them apart.
///
/// The reads are the closure's, whichever the source: the driver read is recorded in the closure
/// the demand runs under, and the run's read plane publishes the records this demand **added** to
/// it — after the read was attempted, exactly like every other header read of this engine (a
/// refused charge records nothing), so a binding the loader refuses keeps the record of the read it
/// was decided on. A header the closure had already read under the same `(loader, definition)`
/// binding is not recorded a second time: the closure owns the one cumulative list, and a demand
/// that reuses such a read states nothing it did not read.
fn read_driver(
    closure: &mut crate::providers::HeaderClosure<'_>,
    request: &MemberIrDemand<'_>,
    source: DriverInput<'_>,
    run: &mut crate::ir::AnalysisRun,
    budget: &mut Budget,
) -> Result<DriverRead> {
    let before = closure.reads().len();
    let read = match source {
        DriverInput::Content => read_driver_method(closure, request, run, budget),
        DriverInput::Prepared(prepared) => {
            read_prepared_driver_method(closure, prepared, request, run, budget)
        }
        DriverInput::KnownHeader { facts, bytes } => {
            read_known_header_driver_method(closure, facts, bytes, request, run, budget)
        }
    };
    run.reads = crate::resolver::published_reads_since(closure, before);
    read
}

/// Reads the driver method's class header and body, and fills the planes that follow from it.
///
/// This is the work of the `raw_facts` pass: one header read by identity through the closure the
/// demand runs under (which also charges `ClassHeaders` and checks that the bytes are the ones the
/// definition names), the member lookup by raw name and descriptor, and one `MethodBodies` attempt
/// before the decode. The member's declaration decides the body fact: a member with no `Code`
/// attribute that declares itself abstract or native is `DeclaredWithoutBody`, and a member whose
/// declaration contradicts the class-file format is the structured failure the reader would raise
/// for it.
///
/// The class the demand names is claimed under its defining loader, and that claim is what the
/// header read **binds**: the loader's own search order has to select exactly that
/// `(loader, definition)` pair before any runtime semantics are built on it (the 0.1 contract,
/// D25). A definition that loader would not select — one no position of its order holds, one it
/// cannot tell apart, one a nearer position shadows with another definition — stops the pass under
/// [`crate::providers::UNBOUND_DEFINITION`]; the read that happened stays in `reads`, so the
/// physical facts survive the refusal. The two snapshots involved do not have to be equal: a
/// definition provided by a depending root is a legitimate dependency, and the check is the
/// loader's decision, never snapshot equality.
fn read_driver_method(
    closure: &mut crate::providers::HeaderClosure<'_>,
    request: &MemberIrDemand<'_>,
    run: &mut crate::ir::AnalysisRun,
    budget: &mut Budget,
) -> Result<DriverRead> {
    let read = closure.read_own_definition(
        request.defining_loader,
        &request.method.owner,
        crate::resolver::demand_for(request.reason),
        budget,
    )?;
    read_unprepared_driver_member(
        &read.header.facts,
        read.read.bytes(),
        request,
        // The read this pass performed travels out of the pass
        // (`DriverRead::Decoded::class_read`): it is the class a consumer of the same request's
        // operation prepares once instead of reading again (`AnalyzedMethod::read`).
        Some(read.read.clone()),
        run,
        budget,
    )
}

/// Reads the driver member out of a header the caller already holds, with the bytes it was read
/// from ([`DriverInput::KnownHeader`]).
///
/// The same pass as [`read_driver_method`] with the materialization left out: the header facts and
/// the verified bytes are the caller's own evidence — a scope that selected this definition and
/// kept its bytes — so nothing is read or parsed again. What stays is the one decision only the
/// declared order can answer, the loader binding of [`crate::providers::HeaderClosure::bind_definition`]
/// — the prepared read's own check, answered without a read when the closure already decided the
/// name — and the member half every unprepared read shares
/// ([`read_unprepared_driver_member`]): the member is located in the held facts and its body is
/// decoded from the held bytes, one `MethodBodies` attempt, exactly as the identity read decodes
/// its own. No read is handed back: the bytes are the caller's and stay the caller's.
fn read_known_header_driver_method(
    closure: &mut crate::providers::HeaderClosure<'_>,
    facts: &Arc<ClassFacts>,
    bytes: &[u8],
    request: &MemberIrDemand<'_>,
    run: &mut crate::ir::AnalysisRun,
    budget: &mut Budget,
) -> Result<DriverRead> {
    closure.bind_definition(
        request.defining_loader,
        &request.method.owner,
        facts,
        crate::resolver::demand_for(request.reason),
        budget,
    )?;
    read_unprepared_driver_member(facts, bytes, request, None, run, budget)
}

/// The member half of a driver read whose class is held as facts and bytes, written once for the
/// two sources that hold it that way.
///
/// The identity read ([`read_driver_method`]) and the held header
/// ([`read_known_header_driver_method`]) differ only in where the facts and the bytes come from.
/// From the member on, both locate the member in the header's own table, decide the body fact,
/// charge one `MethodBodies` attempt, decode the body from the very bytes the facts were parsed
/// from and finish through the tail every source shares ([`finish_driver_read`]). `class_read` is
/// the trusted read the identity read performed, handed over with the statement; a held header has
/// none to hand back.
fn read_unprepared_driver_member(
    facts: &Arc<ClassFacts>,
    bytes: &[u8],
    request: &MemberIrDemand<'_>,
    class_read: Option<PreparedClassRead>,
    run: &mut crate::ir::AnalysisRun,
    budget: &mut Budget,
) -> Result<DriverRead> {
    let mut matching = facts.methods.iter().filter(|member| {
        member.name.raw().0 == request.method.name.0
            && member.descriptor.raw().0 == request.method.descriptor.0
    });
    let Some(member) = matching.next() else {
        return Err(driver_member_not_found(request));
    };
    if matching.next().is_some() {
        return Err(ambiguous_method());
    }
    if matches!(
        driver_member_body(member, run)?,
        DriverMember::DeclaredWithoutBody
    ) {
        // The class was read to state this, and the read is handed over with the statement: a
        // consumer of the same class (the recovery presentation's callee read) may still need it.
        return Ok(DriverRead::DeclaredWithoutBody(class_read));
    }
    // One body read attempt, charged before the read; the member has a body, so the attempt is
    // a body the demand really states. From here on the body is a located one: a decode that
    // fails is a failure of this pass, not a missing body.
    budget.charge(CountedBudgetDimension::MethodBodies, 1)?;
    run.body = MethodBodyState::Present;
    let decoded = Arc::new(jarde_reader::classfile::method_code_facts(
        bytes, member, budget,
    )?);
    // The facts of the very read the body came from, as the tail of the pass reads them: the
    // class file's version (the dialect of every later pass is this and nothing else, classified
    // once by the reader's own rule over the two version fields), the class's own name and flags,
    // its superclass and its attribute shells — the `BootstrapMethods` table among them — and the
    // constant pool this demand reads. The read's own bundle travels **by handle**: this run
    // keeps one pool, and the pool of no other class is read for it.
    let class = DriverClass {
        bytes,
        version: jarde_reader::classfile::version_capability(
            facts.major_version,
            facts.minor_version,
        ),
        this_class: facts.this_class.raw().clone(),
        access_flags: facts.access_flags,
        // The one bundle this read produced, shared with the payload, the binding check and the
        // passes: the payload no longer takes the pool out of the facts, it holds the same facts.
        facts: Arc::clone(facts),
    };
    finish_driver_read(
        run,
        class,
        member,
        decoded,
        request.method.clone(),
        class_read,
        budget,
    )
}

/// The existing input error for more than one exact raw member match.
pub(crate) fn ambiguous_method() -> Error {
    Error::invalid_input(
        "classfile_method_ambiguous",
        "multiple methods exactly matched the raw name and descriptor",
    )
}

/// Whether the member declares a `Code` attribute at all, decided from the header's shells so
/// the question costs no read.
pub(crate) fn has_code_attribute(member: &MemberHeader) -> bool {
    member
        .attributes
        .iter()
        .any(|shell| shell.name.raw().0.as_slice() == b"Code")
}

/// The body kind a member's own access flags declare, when it declares one.
fn no_body_kind(access_flags: u16) -> Option<NoBodyKind> {
    if access_flags & ACC_ABSTRACT != 0 {
        Some(NoBodyKind::Abstract)
    } else if access_flags & ACC_NATIVE != 0 {
        Some(NoBodyKind::Native)
    } else {
        None
    }
}

/// The class one driver read produced, as the tail of the pass reads it.
///
/// Both sources of a driver read — the request's own header read and a class the caller already
/// prepared — state exactly this: the bytes the member was located in and the class's own
/// declaration facts. Naming them here is what lets that tail ([`finish_driver_read`]) be written
/// **once**, so the two sources cannot drift in the version they classify, the pool they hand to the
/// frame pass or the class's own name and flags they put beside the member. A fact one source does
/// not have fails to compile instead of quietly taking a default.
///
/// Both sources hand over the **same bundle by handle**: the class facts one read produced, shared
/// by every method that consumes them ([`jarde_reader::classfile::ClassFacts`]). The request's own
/// read shares the bundle it just parsed; a prepared class shares the one its preparation produced,
/// so `M` methods of that class share one constant pool and one member table instead of copying them
/// per method. What each run still owns is what it produces: its decoded body, its tables and its
/// `BootstrapMethods` table.
struct DriverClass<'a> {
    /// The class bytes the body was decoded from: the span the read published.
    bytes: &'a [u8],
    /// The class file's version, as the reader classifies it.
    version: VersionCapability,
    /// The class's own internal name (`this_class`), as the read that produced the bytes decoded it.
    this_class: jarde_reader::model::JvmBytes,
    /// The class's own access flags.
    access_flags: u16,
    /// The class's own facts — its constant pool, its attribute shells and its name — as the shared
    /// handle of the read that produced them.
    facts: Arc<ClassFacts>,
}

/// The tail every driver read shares: the coverage plane of the decoded body and the facts the later
/// passes and the payload read.
///
/// Written once for both sources of [`DriverRead`]. `class` says where the bytes and the class facts
/// came from, `record` is the member the read located in them and `identity` is the physical method
/// the request states — never one re-derived from the read — so the member's own declaration, the
/// class file's version, the `BootstrapMethods` table the `invokedynamic` sites resolve against and
/// the pool the frame and SSA passes read are exactly what a single-method read publishes for the
/// same bytes.
///
/// The class's `BootstrapMethods` table is read from *this* read's shells and bytes (P3 2.1): the
/// shell was already enumerated where the class was read, the bytes are the ones the decode came
/// from, and the pool it resolves against is the very pool this run keeps. A class that declares no
/// such attribute reads nothing and charges nothing — a class *with* one pays its own attribute
/// bytes, which is what every other attribute read in this pipeline does. A read that fails is
/// propagated rather than swallowed: the reader validates that the bootstrap handle and every
/// argument are loadable constants (JVMS 4.7.23), so a class that fails it is one whose structure
/// contradicts the format, and this pass already treats a body read that fails the same way. An
/// empty table therefore means "this class declares no bootstrap table", never "the table could not
/// be read".
fn finish_driver_read(
    run: &mut crate::ir::AnalysisRun,
    class: DriverClass<'_>,
    record: &MemberHeader,
    decoded: Arc<MethodCodeFacts>,
    identity: jarde_reader::model::PhysicalMethodId,
    class_read: Option<PreparedClassRead>,
    budget: &mut Budget,
) -> Result<DriverRead> {
    run.coverage = jarde_reader::classfile::method_code_coverage(
        decoded.code_span.length,
        &decoded.instructions,
        decoded.exception_handlers.len(),
        decoded.exception_handler_count,
        &decoded.execution,
        decoded.stopped_at.as_ref(),
    )?;
    let DriverClass {
        bytes,
        version,
        this_class,
        access_flags,
        facts,
    } = class;
    let bootstrap_methods = match facts
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0.as_slice() == b"BootstrapMethods")
    {
        Some(shell) => {
            jarde_reader::classfile::bootstrap_methods(bytes, shell, &facts.constant_pool, budget)?
        }
        None => Vec::new(),
    };
    // Decode this selected method preparation's complete InnerClasses rows from the same bytes
    // as the bootstrap table. Preserve outer/inner boundaries for source consumers; an absent
    // attribute states no rows. This existing path runs per method, not once per prepared class.
    let inner_classes = match facts
        .attributes
        .iter()
        .find(|shell| shell.name.raw().0.as_slice() == b"InnerClasses")
    {
        Some(shell) => {
            let attributes = jarde_reader::classfile::attribute_facts(
                bytes,
                std::slice::from_ref(shell),
                &facts.constant_pool,
                budget,
            )?;
            jarde_reader::classfile::resolve_inner_classes(
                &facts.constant_pool,
                &attributes.inner_classes,
                budget,
            )?
        }
        None => Vec::new(),
    };
    // The declaration facts the `frame` pass reads beside the body and the graph. The class's own
    // facts stay the shared bundle the read produced; only the member's own flags and the class's
    // declared name are this run's own values.
    let declaration = FrameDeclaration {
        access_flags: record.access_flags,
        facts,
        bootstrap_methods,
    };
    Ok(DriverRead::Decoded {
        facts: decoded,
        version,
        declaration,
        // The member's own declaration (P3 3.1), taken from the member the read located rather than
        // from the request: the flags and the descriptor are what the class file states, and the
        // parameter slots those two imply are derived once, from that same statement.
        //
        // The declaring class's own two facts travel with it (the declaring-class handoff): the read
        // that located the member is the one that holds `this_class` and the class's access flags —
        // the same read whose version, pool and attributes every pass above reads — so the class the
        // member is declared in, and whether it is an interface, are stated from the bytes this
        // request really read. Nothing here is derived from the request's owner spelling, the
        // definition's entry name or the host classpath, and nothing else of the read is copied:
        // the two fields are all a consumer needs to tell an interface's `default` method from an
        // ordinary one.
        member: MethodDeclaration::new(
            record.access_flags,
            record.name.raw().clone(),
            record.descriptor.raw().clone(),
            identity,
            this_class,
            access_flags,
            inner_classes.into(),
        )
        .map(Box::new),
        class_read,
    })
}

/// Whether one located member record declares a body, or why it declares none.
enum DriverMember {
    /// The record has a `Code` entry: the pass charges one `MethodBodies` attempt and decodes it.
    WithBody,
    /// The record declares no body and its own flags say which kind (the run's body plane and
    /// diagnostic are filled here).
    DeclaredWithoutBody,
}

/// Decides, from one located member record, whether this request has a body to decode.
///
/// Both sources of a driver read locate the member's own record — the request's own header read, or
/// the prepared class's member table — and both decide the same three things before any body read:
/// a record with a `Code` entry has a body; a record without one whose flags declare `abstract` or
/// `native` is a declaration that states there is no body, which the run's body plane publishes
/// (`DeclaredWithoutBody`, with the diagnostic naming the kind and no phase run); and a record
/// without one that declares neither contradicts the class-file format
/// (`classfile_method_has_no_code`). Written once so the two sources cannot drift in the code, the
/// body state or the diagnostic they publish for the same record.
fn driver_member_body(
    record: &MemberHeader,
    run: &mut crate::ir::AnalysisRun,
) -> Result<DriverMember> {
    if has_code_attribute(record) {
        return Ok(DriverMember::WithBody);
    }
    match no_body_kind(record.access_flags) {
        Some(no_body_kind) => {
            // The declaration says there is no body: the body plane states that fact, no pass can
            // run on it, and the request is complete as far as its input allows.
            run.body = MethodBodyState::DeclaredWithoutBody { no_body_kind };
            run.diagnostics.push(Diagnostic {
                code: "ir_method_declared_without_body".to_string(),
                severity: DiagnosticSeverity::Info,
                message: format!(
                    "the driver method declares no `Code` attribute and its access flags \
                     say {no_body_kind:?}: the request has no body to analyze, so no phase ran"
                ),
                provenance: None,
            });
            Ok(DriverMember::DeclaredWithoutBody)
        }
        None => Err(Error::invalid_input(
            "classfile_method_has_no_code",
            "the driver method declares no `Code` attribute and is neither abstract nor native, \
             so its declaration contradicts the class-file format",
        )),
    }
}

/// The refusal of a driver request whose class declares no member under the requested raw name and
/// descriptor, whichever source located nothing.
fn driver_member_not_found(request: &MemberIrDemand<'_>) -> Error {
    Error::invalid_input(
        "classfile_method_not_found",
        format!(
            "the driver method `{}` `{}` is not declared by its own class definition",
            String::from_utf8_lossy(&request.method.name.0),
            String::from_utf8_lossy(&request.method.descriptor.0),
        ),
    )
}

/// Reads the driver member out of a class the caller already prepared (bulk task 2.3).
///
/// The same pass as [`read_driver_method`], with the class read replaced by the prepared evidence
/// the caller holds:
///
/// * the prepared class's own coordinate and class-bytes identity must be the definition the request
///   names ([`crate::providers::require_prepared_definition`]) — the physical binding check of the
///   direct read, decided from the identity its read established;
/// * the loader binding is the defining loader's: its declared order must select exactly that
///   `(loader, definition)` pair, which is the same binding check the direct read performs and the
///   same read record it publishes ([`crate::providers::HeaderClosure::bind_definition`]), under
///   the reason the demand states. Nothing is read for it: the position holding this definition is
///   answered from the facts the preparation read;
/// * the member is located in the prepared member table, and one body attempt is charged before its
///   decode, exactly as the direct read charges it. The decode is
///   [`PreparedClass::method_code`], the same implementation
///   [`jarde_reader::classfile::method_code_facts`] delegates to, so the two paths cannot drift in
///   the facts a body publishes, in the code a stop answers with or in the bytes they charge;
/// * the class file's version, the declaration facts and the member's own statement come from the
///   prepared facts and the class bytes, through the same tail ([`finish_driver_read`]) the direct
///   read uses.
///
/// What this costs and what it does not is the whole point of the entry: **no `ClassHeaders` charge
/// for the definition itself** (the class was read, verified and parsed once, when it was prepared)
/// and no second parse of it, while every per-body charge of the direct read stays — one
/// `MethodBodies` attempt per decoded body, the body's own `AttributeBytes` and `CodeBytes`, and the
/// attribute bytes the `BootstrapMethods` table costs this run. The binding check may still examine
/// another position of the declared order and charge that read: it is the same check and the same
/// charge the direct read makes.
///
/// A class whose member table did not read to its declared end is refused with the stop's own code
/// ([`crate::providers::require_prepared_member_table`]) rather than answered from its prefix: the
/// records after the stop were never read, so "this class declares no such member" is not a
/// conclusion a prepared class may publish. The direct read of such a class is an error too (the
/// strict structure read refuses it), and this refusal names the table position instead of guessing
/// at the member.
fn read_prepared_driver_method(
    closure: &mut crate::providers::HeaderClosure<'_>,
    prepared: &PreparedClass<'_>,
    request: &MemberIrDemand<'_>,
    run: &mut crate::ir::AnalysisRun,
    budget: &mut Budget,
) -> Result<DriverRead> {
    crate::providers::require_prepared_definition(prepared, &request.method.owner)?;
    let facts = prepared.class_facts();
    // The read happened where the class was prepared, and this is the demand that consumes it: the
    // binding check is the direct read's, decided without reading a byte of the definition again.
    // The record of the read is published by the dispatch above, exactly like the direct path: a
    // binding the loader refuses keeps the physical facts it was decided on.
    closure.bind_definition(
        request.defining_loader,
        &request.method.owner,
        prepared.facts_handle(),
        crate::resolver::demand_for(request.reason),
        budget,
    )?;
    crate::providers::require_prepared_member_table(prepared)?;
    let located = prepared.locate_method(&request.method.name.0, &request.method.descriptor.0);
    if located.len() > 1 {
        return Err(ambiguous_method());
    }
    let Some(ordinal) = located.first().copied() else {
        return Err(driver_member_not_found(request));
    };
    // The locator was built from this class's own slots, so an ordinal it answers with has a slot:
    // the disagreement is refused rather than read as a member of some other position.
    let record = prepared.slot(ordinal).ok_or_else(|| {
        Error::invalid_input(
            "classfile_method_header_mismatch",
            format!(
                "the prepared locator answered with method ordinal {}, which this class has no \
                 record for",
                ordinal.0
            ),
        )
    })?;
    if matches!(
        driver_member_body(&record.header, run)?,
        DriverMember::DeclaredWithoutBody
    ) {
        return Ok(DriverRead::DeclaredWithoutBody(None));
    }
    // The same charge the direct read makes, before the same decode: the member has a body, so the
    // attempt is a body the request really demands, and a decode that fails is a failure of this
    // pass rather than a missing body.
    run.body = MethodBodyState::Present;
    let decoded = prepared.shared_method_code(ordinal, budget)?;
    // The class facts as the prepared read established them, taken as the **shared handle** the
    // preparation produced: every method of this class reads one constant pool and one member table
    // through it, and the payload of each method holds that handle instead of a copy of the class.
    let class = DriverClass {
        bytes: prepared.bytes(),
        version: jarde_reader::classfile::version_capability(
            facts.major_version,
            facts.minor_version,
        ),
        this_class: facts.this_class.raw().clone(),
        access_flags: facts.access_flags,
        facts: Arc::clone(prepared.facts_handle()),
    };
    finish_driver_read(
        run,
        class,
        &record.header,
        decoded,
        request.method.clone(),
        // The prepared input's read is the caller's own: this pass consumed it, it did not perform
        // one, so there is nothing to hand back.
        None,
        budget,
    )
}

/// The termination and diagnostic of a reader that stopped before the end of the body.
///
/// The reason is the reader's own, including its dimension for a budget stop, so the analysis
/// report never invents a second vocabulary for the same stop; the diagnostic carries the
/// reader's stable code and the position it stopped at, and its severity follows the reason
/// (a decode failure is an error, an exhausted budget or a cancellation is a warning).
fn reader_stop(facts: &MethodCodeFacts, budget: &Budget) -> Option<(ExecutionReport, Diagnostic)> {
    let stopped_at = facts.stopped_at.as_ref()?;
    let code = stopped_at_code(stopped_at);
    let position = match stopped_at {
        BytecodeStop::Instructions {
            bci, class_offset, ..
        } => format!("BCI {bci} (class offset {class_offset})"),
        BytecodeStop::ExceptionHandlers {
            ordinal,
            class_offset,
            ..
        } => format!("exception-table record {ordinal} (class offset {class_offset})"),
    };
    let reason = match &facts.execution {
        ExecutionReport::Partial { reason, .. } => reason.clone(),
        ExecutionReport::Cancelled { .. } => TerminationReason::Error {
            code: code.to_string(),
        },
        // A stop the report cannot name is not a stop this function invents a reason for.
        ExecutionReport::Complete { .. } | ExecutionReport::Failed { .. } => return None,
    };
    let severity = match &facts.execution {
        ExecutionReport::Partial { reason, .. } => stop_severity(reason),
        _ => DiagnosticSeverity::Warning,
    };
    Some((
        ExecutionReport::Partial {
            reason,
            usage: budget.usage(),
        },
        Diagnostic {
            code: code.to_string(),
            severity,
            message: format!(
                "the method body stopped before its end at {position}: the analysis covers the \
                 reliable decoded prefix and the coverage plane names the rest"
            ),
            provenance: None,
        },
    ))
}

/// The reader's stable code of one stop.
fn stopped_at_code(stop: &BytecodeStop) -> &str {
    match stop {
        BytecodeStop::ExceptionHandlers { code, .. } | BytecodeStop::Instructions { code, .. } => {
            code
        }
    }
}

/// Severity of a reader stop: a damaged body is an error, an exhausted budget or a cancelled
/// request is a warning that the prefix is still usable.
fn stop_severity(reason: &TerminationReason) -> DiagnosticSeverity {
    match reason {
        TerminationReason::Error { .. } => DiagnosticSeverity::Error,
        TerminationReason::BudgetExceeded { .. } | TerminationReason::Unsupported { .. } => {
            DiagnosticSeverity::Warning
        }
    }
}

/// The failure of the `raw_cfg` pass, mapped to the report's planes.
///
/// A target the reader refuses on a body whose decode stopped early is 1.2's
/// sound-but-incomplete view, not corruption: the unread suffix may contain the instruction
/// start the target needs, so the pass reports a `Partial` stage under its own code instead of
/// calling the method damaged. On a fully decoded body the same error is the structured failure
/// the reader raised.
fn raw_cfg_failure(
    error: &Error,
    decoded: &MethodCodeFacts,
    budget: &Budget,
) -> (ExecutionReport, Diagnostic) {
    let incomplete = !crate::cfg::completeness_of(decoded).is_complete();
    if incomplete && matches!(error, Error::InvalidInput { .. }) {
        return (
            ExecutionReport::Partial {
                reason: TerminationReason::Error {
                    code: IR_RAW_CFG_INCOMPLETE_BODY.to_string(),
                },
                usage: budget.usage(),
            },
            Diagnostic {
                code: IR_RAW_CFG_INCOMPLETE_BODY.to_string(),
                severity: DiagnosticSeverity::Warning,
                message: format!(
                    "the raw CFG was not built: the body decode stopped before its end, so the \
                     branch and handler targets of the unread suffix cannot be validated \
                     ({error})"
                ),
                provenance: None,
            },
        );
    }
    crate::ir::terminal(error, budget.usage())
}

/// The failure of the `canonical_cfg` pass, mapped to the report's planes.
///
/// A bound this pass runs into — the clone ceiling, or an exhausted `Blocks`/`Steps`/`Clones`
/// dimension it declares — is exactly what 3.5 answers with a fallback: the raw bytecode facts
/// and the proven call contexts stay, no canonical fact is published, and the reason is the
/// normalization code of the design rather than a dimension name a reader would have to translate
/// back into "the cloning stopped". The underlying measure is not hidden: the message names the
/// `Error` the budget layer raised, and `usage` carries the counts.
///
/// Cancellation and a structural failure keep the ordinary mapping: neither is a bound of this
/// pass, and `ExecutionReport::Cancelled` must stay a cancellation.
fn canonical_failure(error: &Error, budget: &Budget) -> (ExecutionReport, Diagnostic) {
    if matches!(error, Error::BudgetExceeded { .. }) {
        let code = crate::canonical::IR_LEGACY_NORMALIZATION_UNBOUNDED.to_string();
        return (
            ExecutionReport::Partial {
                reason: TerminationReason::Error { code: code.clone() },
                usage: budget.usage(),
            },
            Diagnostic {
                code,
                severity: DiagnosticSeverity::Warning,
                message: format!(
                    "the legacy normalization stopped at its own bound ({error}): the raw \
                     bytecode facts and the proven call contexts of the decoded prefix are kept, \
                     and no canonical CFG was published"
                ),
                provenance: None,
            },
        );
    }
    crate::ir::terminal(error, budget.usage())
}

/// The stage state one pass ended in, from the terminal outcome of its work, so a stage result
/// and the execution plane can never disagree about the same pass.
fn stage_state(execution: &ExecutionReport) -> StageState {
    match execution {
        ExecutionReport::Complete { .. } => StageState::Completed,
        ExecutionReport::Partial { .. } | ExecutionReport::Cancelled { .. } => StageState::Partial,
        ExecutionReport::Failed { reason, .. } => StageState::Failed {
            code: termination_code(reason),
        },
    }
}

/// Stable code of one termination reason, the code a `Failed` stage states.
fn termination_code(reason: &TerminationReason) -> String {
    match reason {
        TerminationReason::Error { code } | TerminationReason::Unsupported { code } => code.clone(),
        TerminationReason::BudgetExceeded { dimension } => {
            format!(
                "budget_exceeded_{}",
                jarde_reader::artifact::budget_dimension_code(*dimension)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    //! The borrowed member entry ([`analyze_member_ir_in_scope`]) against the legacy ones: the
    //! same run, field by field, and the facts a demand states that a request cannot.

    use super::{
        DriverInput, MemberIrDemand, MethodAnalysisReport, MethodAnalysisRequest, MethodBodyState,
        MethodIrAnalysis, StageState, analyze_member_ir_in_scope, analyze_method_ir,
        analyze_prepared_method_ir,
    };
    use crate::environment::ResolutionEnvironment;
    use crate::ir::AnalysisStage;
    use crate::providers::{HeaderClosure, HeaderDemand};
    use crate::resolver::{HeaderRead, ReadReason};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::{Budget, CountedBudgetDimension, Limits};
    use jarde_reader::classfile::{class_facts, test_class};
    use jarde_reader::model::{
        ClassBytesId, Digest, JvmBytes, PhysicalClassLocation, PhysicalDefinitionId,
        PhysicalMethodId, PhysicalVariant,
    };
    use jarde_reader::prepared::PreparedClass;
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };
    use std::sync::Arc;

    const UNBOUND: &str = "resolution_definition_unbound";

    fn limits() -> Limits {
        Limits {
            input_bytes: 1 << 20,
            archive_entries: 1_000,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 32,
            method_bodies: 8,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 8,
            dependency_depth: 4,
            elapsed_millis: u64::MAX,
        }
    }

    /// One standalone `Test` class declaring `method()V`, and the identity the engine derives.
    struct Class {
        bytes: Vec<u8>,
        snapshot: ArtifactSnapshot,
        definition: PhysicalDefinitionId,
    }

    fn class(major: u16) -> Class {
        let bytes = test_class::single_method(major, 1, 0, &[0xb1]);
        let snapshot = ArtifactSnapshot::open(
            ArtifactInput::bytes(bytes.clone()),
            &mut Budget::new(limits()),
        )
        .expect("the assembled class opens as a standalone CLASS");
        let definition = PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(&bytes).to_hex().to_string()),
                length: bytes.len() as u64,
            },
            variant: PhysicalVariant::Base,
        };
        Class {
            bytes,
            snapshot,
            definition,
        }
    }

    fn domain(
        loader: &str,
        parent: Option<&str>,
        delegation: DelegationPolicy,
        roots: Vec<LoadRoot>,
    ) -> LoadDomain {
        LoadDomain {
            loader: LoaderId(loader.to_string()),
            parent_loader: parent.map(|parent| LoaderId(parent.to_string())),
            delegation,
            roots,
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        }
    }

    fn standalone(snapshot: &ArtifactSnapshot) -> LoadRoot {
        LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }
    }

    fn environment(
        snapshot: &ArtifactSnapshot,
        caller: LoadDomain,
        domains: Vec<LoadDomain>,
    ) -> ResolutionEnvironment {
        ResolutionEnvironment {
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
                load_domain: caller,
            },
            domains,
            providers: Vec::new(),
        }
    }

    fn app_environment(snapshot: &ArtifactSnapshot) -> ResolutionEnvironment {
        let app = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(snapshot)],
        );
        environment(snapshot, app.clone(), vec![app])
    }

    fn method(owner: &PhysicalDefinitionId) -> PhysicalMethodId {
        PhysicalMethodId {
            owner: owner.clone(),
            name: JvmBytes(b"method".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        }
    }

    fn request(class: &Class) -> MethodAnalysisRequest {
        MethodAnalysisRequest {
            environment: app_environment(&class.snapshot),
            method: method(&class.definition),
            stages: AnalysisStage::ALL.to_vec(),
        }
    }

    /// The report as JSON with the wall clock removed: the one field two runs of the same demand
    /// may legitimately differ in.
    fn report_json(analysis: &MethodIrAnalysis) -> serde_json::Value {
        fn strip(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::Object(map) => {
                    map.remove("elapsed_millis");
                    for child in map.values_mut() {
                        strip(child);
                    }
                }
                serde_json::Value::Array(items) => items.iter_mut().for_each(strip),
                _ => {}
            }
        }
        let mut value = serde_json::to_value(analysis.report()).expect("a report serializes");
        strip(&mut value);
        value
    }

    fn stage_state(report: &MethodAnalysisReport, stage: AnalysisStage) -> StageState {
        report
            .stages
            .iter()
            .find(|result| result.stage == stage)
            .expect("the stage is scheduled")
            .state
            .clone()
    }

    fn assert_same_charges(left: &Budget, right: &Budget) {
        for dimension in CountedBudgetDimension::ALL {
            assert_eq!(
                left.usage().counted_usage(dimension),
                right.usage().counted_usage(dimension),
                "{dimension:?} is charged identically"
            );
        }
    }

    #[test]
    fn a_borrowed_demand_over_a_fresh_closure_is_the_legacy_run_field_by_field() {
        let class = class(52);
        let content = std::slice::from_ref(&class.snapshot);
        let request = request(&class);
        let mut legacy_budget = Budget::new(limits());
        let legacy =
            analyze_method_ir(content, &request, &mut legacy_budget).expect("the legacy run");

        let mut budget = Budget::new(limits());
        let mut closure = HeaderClosure::new(content, &request.environment);
        let (problems, identity) =
            crate::environment::validate_environment(content, &request.environment);
        let borrowed = analyze_member_ir_in_scope(
            &mut closure,
            &request.demand(),
            &problems,
            &identity,
            DriverInput::Content,
            &mut budget,
        )
        .expect("the borrowed run");

        assert_eq!(
            report_json(&legacy),
            report_json(&borrowed),
            "one run, whichever entry states it"
        );
        assert_same_charges(&legacy_budget, &budget);
        let report = borrowed.report();
        assert_eq!(
            report.loader,
            LoaderId("app".to_string()),
            "the legacy entry's own loader value: the load domain's loader, bound as the defining one"
        );
        assert_eq!(
            report.reads,
            vec![HeaderRead {
                loader: LoaderId("app".to_string()),
                definition: class.definition.clone(),
                reason: ReadReason::DriverMethodBody,
            }]
        );
        assert_eq!(report.body, MethodBodyState::Present);
        assert_eq!(report.environment_identity, identity);
        assert_eq!(
            stage_state(report, AnalysisStage::Ssa),
            StageState::Completed
        );
        assert!(
            borrowed
                .ir()
                .declaration()
                .is_some_and(|member| member.identity() == &request.method),
            "the payload's declaration is the identity the demand states"
        );
    }

    #[test]
    fn the_reason_a_demand_states_is_the_one_its_read_record_publishes() {
        let class = class(52);
        let content = std::slice::from_ref(&class.snapshot);
        let request = request(&class);
        let mut legacy_budget = Budget::new(limits());
        let _ = analyze_method_ir(content, &request, &mut legacy_budget).expect("the legacy run");

        let mut demand = request.demand();
        demand.reason = ReadReason::CalleeMemberBody;
        let mut budget = Budget::new(limits());
        let mut closure = HeaderClosure::new(content, &request.environment);
        let (problems, identity) =
            crate::environment::validate_environment(content, &request.environment);
        let analysis = analyze_member_ir_in_scope(
            &mut closure,
            &demand,
            &problems,
            &identity,
            DriverInput::Content,
            &mut budget,
        )
        .expect("the borrowed run");
        let report = analysis.report();
        assert_eq!(
            report.reads,
            vec![HeaderRead {
                loader: LoaderId("app".to_string()),
                definition: class.definition.clone(),
                reason: ReadReason::CalleeMemberBody,
            }],
            "the read is recorded under the reason the demand states, as given"
        );
        assert_eq!(
            stage_state(report, AnalysisStage::Ssa),
            StageState::Completed,
            "the reason changes what the record states, not what the run does"
        );
        assert_same_charges(&legacy_budget, &budget);
    }

    #[test]
    fn a_prepared_class_is_consumed_through_its_own_shared_body() {
        let class = class(52);
        let content = std::slice::from_ref(&class.snapshot);
        let request = request(&class);
        let mut legacy_budget = Budget::new(limits());
        let legacy_read =
            crate::providers::read_definition_class(content, &class.definition, &mut legacy_budget)
                .expect("the definition reads");
        let legacy_prepared =
            PreparedClass::prepare(&legacy_read, &mut legacy_budget).expect("the class prepares");
        let legacy =
            analyze_prepared_method_ir(content, &legacy_prepared, &request, &mut legacy_budget)
                .expect("the legacy prepared run");

        let mut budget = Budget::new(limits());
        let read = crate::providers::read_definition_class(content, &class.definition, &mut budget)
            .expect("the definition reads");
        let prepared = PreparedClass::prepare(&read, &mut budget).expect("the class prepares");
        let headers_before = budget.usage().class_headers;
        let mut closure = HeaderClosure::new(content, &request.environment);
        let (problems, identity) =
            crate::environment::validate_environment(content, &request.environment);
        let borrowed = analyze_member_ir_in_scope(
            &mut closure,
            &request.demand(),
            &problems,
            &identity,
            DriverInput::Prepared(&prepared),
            &mut budget,
        )
        .expect("the borrowed prepared run");

        assert_eq!(report_json(&legacy), report_json(&borrowed));
        assert_same_charges(&legacy_budget, &budget);
        assert_eq!(
            budget.usage().class_headers,
            headers_before,
            "the prepared definition is bound, not read again"
        );
        assert_eq!(
            borrowed.report().reads,
            vec![HeaderRead {
                loader: LoaderId("app".to_string()),
                definition: class.definition.clone(),
                reason: ReadReason::DriverMethodBody,
            }],
            "the binding is recorded under the reason the demand states"
        );
        let ordinal = prepared.locate_method(b"method", b"()V")[0];
        let shared = prepared
            .shared_method_code(ordinal, &mut Budget::new(limits()))
            .expect("the body is the class's own shared decode");
        assert!(
            Arc::ptr_eq(
                borrowed
                    .ir()
                    .code_handle()
                    .expect("the body travelled with the payload"),
                &shared
            ),
            "the payload holds the prepared class's complete shared body, not a second decode"
        );
    }

    /// A scope-like closure — the one `HeaderDemandScope` opens, which keeps the bytes of the
    /// headers it parses — after it selected `Test` once.
    fn scope_holding<'a>(
        content: &'a [ArtifactSnapshot],
        environment: &'a ResolutionEnvironment,
        budget: &mut Budget,
    ) -> HeaderClosure<'a> {
        let mut closure = HeaderClosure::new(content, environment).for_header_scope();
        let answer = closure.demand_from_caller(b"Test", HeaderDemand::RequestedDefinition, budget);
        assert!(answer.decision.is_ok(), "the scope selects `Test` once");
        closure
    }

    #[test]
    fn a_header_the_scope_holds_with_its_bytes_is_neither_read_nor_parsed_again() {
        let class = class(52);
        let content = std::slice::from_ref(&class.snapshot);
        let environment = app_environment(&class.snapshot);
        let request = MethodAnalysisRequest {
            environment: environment.clone(),
            method: method(&class.definition),
            stages: AnalysisStage::ALL.to_vec(),
        };
        let mut budget = Budget::new(limits());
        let mut closure = scope_holding(content, &environment, &mut budget);
        assert_eq!(budget.usage().class_headers, 1, "the scope's one read");
        let (facts, bytes) = closure
            .retained_header(&class.definition)
            .expect("the scope kept the header it parsed, with its bytes");

        let (problems, identity) = crate::environment::validate_environment(content, &environment);
        let analysis = analyze_member_ir_in_scope(
            &mut closure,
            &request.demand(),
            &problems,
            &identity,
            DriverInput::KnownHeader {
                facts: &facts,
                bytes: &bytes,
            },
            &mut budget,
        )
        .expect("the run over the held header");
        let report = analysis.report();
        assert_eq!(
            budget.usage().class_headers,
            1,
            "the held header is bound from its own facts: nothing is materialized or parsed again"
        );
        assert_eq!(budget.usage().method_bodies, 1);
        assert_eq!(
            stage_state(report, AnalysisStage::Ssa),
            StageState::Completed
        );
        assert_eq!(report.body, MethodBodyState::Present);
        assert_eq!(report.loader, LoaderId("app".to_string()));
        assert!(
            report.reads.is_empty(),
            "the binding was already read under this `(loader, definition)`: this demand added none"
        );
        assert_eq!(closure.reads().len(), 1, "and the closure agrees");
        assert!(
            std::ptr::eq(
                analysis.ir().constant_pool().as_ptr(),
                facts.constant_pool.as_ptr()
            ),
            "the payload reads the very facts bundle the scope handed over"
        );
        assert_eq!(
            report.environment_identity, identity,
            "the report carries the caller's environment decision"
        );

        // Control: the same demand through the identity read pays the definition's read again.
        let mut control = Budget::new(limits());
        let mut closure = scope_holding(content, &environment, &mut control);
        let analysis = analyze_member_ir_in_scope(
            &mut closure,
            &request.demand(),
            &problems,
            &identity,
            DriverInput::Content,
            &mut control,
        )
        .expect("the identity read runs too");
        assert_eq!(
            stage_state(analysis.report(), AnalysisStage::Ssa),
            StageState::Completed
        );
        assert_eq!(control.usage().class_headers, 2);
    }

    #[test]
    fn a_held_header_the_defining_loader_does_not_select_is_a_refusal_not_an_absence() {
        let real = class(52);
        let shadow = class(51);
        let content = [real.snapshot.clone(), shadow.snapshot.clone()];
        // The `app` loader's first position holds another `Test`: the scope's search selects it.
        let app = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(&shadow.snapshot), standalone(&real.snapshot)],
        );
        let environment = environment(&real.snapshot, app.clone(), vec![app]);
        let mut budget = Budget::new(limits());
        let mut closure = HeaderClosure::new(&content, &environment).for_header_scope();
        let answer =
            closure.demand_from_caller(b"Test", HeaderDemand::RequestedDefinition, &mut budget);
        assert!(
            answer.decision.is_ok(),
            "the shadowing position is selected"
        );
        assert_eq!(budget.usage().class_headers, 1);
        let facts =
            Arc::new(class_facts(&real.bytes, &mut budget).expect("the held header parses"));

        let (problems, identity) = crate::environment::validate_environment(&content, &environment);
        assert!(problems.is_empty());
        let method = method(&real.definition);
        let stages = [AnalysisStage::RawCfg];
        let app_loader = LoaderId("app".to_string());
        let analysis = analyze_member_ir_in_scope(
            &mut closure,
            &MemberIrDemand {
                method: &method,
                stages: &stages,
                defining_loader: &app_loader,
                reason: ReadReason::CalleeMemberBody,
            },
            &problems,
            &identity,
            DriverInput::KnownHeader {
                facts: &facts,
                bytes: &real.bytes,
            },
            &mut budget,
        )
        .expect("a refusal is a report, not an error");
        let report = analysis.report();
        assert_eq!(
            stage_state(report, AnalysisStage::RawFacts),
            StageState::Failed {
                code: UNBOUND.to_string()
            }
        );
        assert_eq!(
            stage_state(report, AnalysisStage::RawCfg),
            StageState::NotPerformed
        );
        assert_eq!(report.body, MethodBodyState::NotInspected);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == UNBOUND)
        );
        assert_eq!(
            report.reads,
            vec![HeaderRead {
                loader: app_loader,
                definition: real.definition.clone(),
                reason: ReadReason::CalleeMemberBody,
            }],
            "the read the refusal was decided on stays recorded under the demand's reason"
        );
        assert_eq!(
            budget.usage().class_headers,
            1,
            "the closure's own decision answered the binding: nothing was read for it"
        );
        assert_eq!(budget.usage().method_bodies, 0);
        assert!(analysis.ir().code().is_none());
    }

    #[test]
    fn the_defining_loader_binds_the_read_and_is_the_reported_loader_not_the_runtime_one() {
        let class = class(52);
        let content = std::slice::from_ref(&class.snapshot);
        let parent = domain(
            "parent",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(&class.snapshot)],
        );
        let child = domain(
            "child",
            Some("parent"),
            DelegationPolicy::ChildFirst,
            Vec::new(),
        );
        let environment = environment(&class.snapshot, child.clone(), vec![child, parent]);
        let method = method(&class.definition);
        let request = MethodAnalysisRequest {
            environment: environment.clone(),
            method: method.clone(),
            stages: vec![AnalysisStage::CanonicalCfg],
        };

        // The legacy entry states one loader only — the runtime load domain's — and binds the
        // definition to it. The child's order selects the class under the parent, so the claim
        // is refused, and the report names the loader the request claimed.
        let legacy = analyze_method_ir(content, &request, &mut Budget::new(limits()))
            .expect("the legacy run is answered");
        assert_eq!(legacy.report().loader, LoaderId("child".to_string()));
        assert_eq!(
            stage_state(legacy.report(), AnalysisStage::RawFacts),
            StageState::Failed {
                code: UNBOUND.to_string()
            }
        );

        // The borrowed demand binds the loader that really defines the class.
        let (problems, identity) = crate::environment::validate_environment(content, &environment);
        assert!(problems.is_empty());
        let parent_loader = LoaderId("parent".to_string());
        let mut budget = Budget::new(limits());
        let mut closure = HeaderClosure::new(content, &environment);
        let analysis = analyze_member_ir_in_scope(
            &mut closure,
            &MemberIrDemand {
                method: &method,
                stages: &request.stages,
                defining_loader: &parent_loader,
                reason: ReadReason::CalleeMemberBody,
            },
            &problems,
            &identity,
            DriverInput::Content,
            &mut budget,
        )
        .expect("the run under the defining loader");
        let report = analysis.report();
        assert_eq!(report.loader, parent_loader.clone());
        assert_eq!(
            report.reads,
            vec![HeaderRead {
                loader: parent_loader,
                definition: class.definition.clone(),
                reason: ReadReason::CalleeMemberBody,
            }]
        );
        assert!(
            report
                .stages
                .iter()
                .all(|stage| stage.state == StageState::Completed),
            "every scheduled phase completed under the loader that defines the class"
        );
        assert_eq!(report.body, MethodBodyState::Present);
        assert_eq!(budget.usage().class_headers, 1);
        assert_eq!(report.environment_identity, identity);
    }

    #[test]
    fn a_rejected_environment_is_the_caller_decision_and_the_legacy_unperformed_run() {
        let class = class(52);
        let content = std::slice::from_ref(&class.snapshot);
        let mut app = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(&class.snapshot)],
        );
        app.module_mode = ModuleMode::ModulePath;
        let environment = environment(&class.snapshot, app.clone(), vec![app]);
        let method = method(&class.definition);
        let request = MethodAnalysisRequest {
            environment,
            method: method.clone(),
            stages: vec![AnalysisStage::RawCfg],
        };
        let legacy = analyze_method_ir(content, &request, &mut Budget::new(limits()))
            .expect("the legacy run is answered");
        let (problems, identity) =
            crate::environment::validate_environment(content, &request.environment);
        assert!(!problems.is_empty(), "the module path is not served");

        let mut budget = Budget::new(limits());
        let mut closure = HeaderClosure::new(content, &request.environment);
        let borrowed = analyze_member_ir_in_scope(
            &mut closure,
            &request.demand(),
            &problems,
            &identity,
            DriverInput::Content,
            &mut budget,
        )
        .expect("the borrowed run is answered");
        assert_eq!(report_json(&legacy), report_json(&borrowed));
        assert_eq!(borrowed.report().environment_problems, problems);
        assert!(
            borrowed.report().reads.is_empty(),
            "a rejected environment starts no read"
        );
        assert!(closure.reads().is_empty());
        assert!(borrowed.ir().code().is_none());
        assert_eq!(budget.usage().class_headers, 0);

        // The demand's own shape refusals stay `Err`, exactly as a request's do.
        let app_loader = LoaderId("app".to_string());
        let error = analyze_member_ir_in_scope(
            &mut closure,
            &MemberIrDemand {
                method: &method,
                stages: &[],
                defining_loader: &app_loader,
                reason: ReadReason::DriverMethodBody,
            },
            &problems,
            &identity,
            DriverInput::Content,
            &mut budget,
        )
        .expect_err("a demand without stages is refused before anything runs");
        assert!(matches!(
            error,
            jarde_reader::error::Error::InvalidInput { ref code, .. } if code == "analysis_no_stages"
        ));
    }
}
