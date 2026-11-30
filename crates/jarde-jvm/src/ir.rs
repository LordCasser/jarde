//! P2 method-analysis requests and reports, with the phase and product state of one method.
//!
//! The schema is fixed by the design's public skeleton section. Two things are kept apart
//! on purpose: the requested phase set (what the caller asked for, normalized to the fixed
//! phase order and deduplicated) and the scheduled phase list (which also carries the
//! prerequisites of the requested phases), plus the product planes `representation`,
//! `quality`, `syntax_status`, `compile_status`, `semantic_validation` and `verification`.
//! No plane is derived from another: a stage this build does not implement does not make the
//! bytecode representation incomplete, and a complete bytecode range does not make an IR
//! stage performed. The one plane the run's own stage results decide is `semantic_validation`,
//! which the phase that checks the local invariants raises and nothing else does — while
//! `verification` stays `NotPerformed` however far the pipeline runs.
//!
//! Every plane's vocabulary was widened in P3 1.1 to the values the recovery layer states, so
//! that a P3 result can be written down without inventing a type: each enum below names its P2
//! baseline variant and the layer that owns the rest. Nothing else moved — this pipeline still
//! assembles the baseline variant of all six planes, and no variant the recovery layer owns has
//! a producer in this build.
//!
//! This module owns the request shape ([`validate_request`]) and the report assembly
//! ([`analysis_report`], from an [`AnalysisRun`]); the code that drives the stages themselves
//! is the engine's, because it needs the reader, the providers and the raw CFG builder, which
//! this module does not depend on. 3.3 is the first slice whose runs are real: the engine
//! locates and decodes the driver method's body and builds its raw CFG, and 3.4 adds the
//! `jsr`/`ret` call contexts over that graph — keeping the raw facts and reporting a dialect
//! violation or an unestablished call graph instead of publishing contexts it cannot justify.
//! 3.5 consumes exactly those contexts to publish the canonical CFG, which is also what fixed
//! the quality plane's rule: the run decides it, and only a published canonical artifact makes
//! it `Conservative` ([`Quality`]). The report states which stages completed, which stopped and
//! what was read on the way.

use crate::environment::{
    EnvironmentIdentity, EnvironmentProblem, ResolutionEnvironment, environment_diagnostics,
    require_content_snapshot, unavailable_diagnostic,
};
use crate::resolver::{HeaderRead, ReadReason};
use jarde_reader::artifact::ArtifactSnapshot;
use jarde_reader::budget::{Budget, UsageSnapshot};
use jarde_reader::classfile::VerificationStatus;
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    Coverage, Diagnostic, DiagnosticSeverity, ExecutionReport, OriginSet, PhysicalMethodId,
    TerminationReason,
};
use jarde_reader::view::LoaderId;
use serde::{Deserialize, Serialize};

/// Capability code of a method-analysis request that may not run at all.
///
/// Since 3.3 the entry point really runs the phases this build implements, so this code no
/// longer describes the entry point itself: it is what a request gets when the environment
/// validator rejected its environment, where no phase and no read may start (invariants 1
/// and 2). A request whose environment is legal but whose pipeline stops reports the stop
/// instead, and a phase this build does not implement (`ir_pass_not_implemented`) is that
/// phase's own failure.
pub(crate) const METHOD_ANALYSIS_NOT_IMPLEMENTED: &str = "method_analysis_not_implemented";

/// Fixed phase order of the P2 IR pipeline; declaration order is the phase order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisStage {
    RawFacts,
    RawCfg,
    LegacyNormalization,
    CanonicalCfg,
    Frame,
    Ssa,
}

impl AnalysisStage {
    /// Every phase in the fixed order.
    ///
    /// Ordering helpers iterate this list, so a new phase is added in one place, in phase
    /// order. The schedule of a request — the requested phases plus their prerequisites — is
    /// the prefix rule of the crate-private pass table (`crate::passes::PASSES`), which is
    /// declared in this same order and is what the engine runs.
    pub const ALL: [Self; 6] = [
        Self::RawFacts,
        Self::RawCfg,
        Self::LegacyNormalization,
        Self::CanonicalCfg,
        Self::Frame,
        Self::Ssa,
    ];
}

/// State of one phase of one request.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StageState {
    NotRequested,
    NotPerformed,
    Completed,
    Partial,
    Failed { code: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageResult {
    pub stage: AnalysisStage,
    pub state: StageState,
}

/// Representation a report describes: what the output *is*, never how strong it is.
///
/// `Bytecode` is the P2 baseline and the only variant this pipeline publishes — a report
/// assembled here describes the bytecode it analyzed.
///
/// `Java` and `Mixed` are the recovery layer's (P3 1.3): `Java` when the produced presentation
/// is Java text throughout, `Mixed` when Java regions and bytecode fallbacks stand side by side
/// in one result. `Mixed` is a representation and MUST NOT be read as a quality ([`Quality`]).
/// P2 produces neither variant.
///
/// `Structured` is deliberately not a variant of this plane: the output contract puts it on
/// [`Quality`], and the representation plane says nothing about how much of the input was
/// recovered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Representation {
    Bytecode,
    Java,
    Mixed,
}

/// Strength of what was produced.
///
/// `Conservative` keeps low-level structures that are still faithful; `Fallback`
/// publishes the bytecode baseline with its failure reasons. This is a
/// property of a *produced* artifact and nothing else:
///
/// - the artifact of the method-IR pipeline is the canonical CFG, so since 3.5 a run
///   that published one is `Conservative` — including the canonical graph of a
///   reliable decoded prefix — and every run that stopped before it, or never
///   scheduled it, is `Fallback`;
/// - when `analysis = NotPerformed` there is no artifact at all, so `Fallback` merely
///   means "not `Conservative`" and MUST NOT be read as evidence that a real fallback
///   recovery happened, or that a body was read, decoded or degraded;
/// - neither variant says anything about coverage, termination or verification.
///
/// `Structured` is the recovery layer's value (P3 1.3) for a produced Java presentation whose
/// structure was recovered under satisfied pattern preconditions; the output contract keeps it
/// on this plane while [`Representation`] states what the presentation is made of. P2 never
/// produces it: the artifact of this pipeline is the canonical CFG, so a run of this build
/// keeps choosing between `Conservative` and `Fallback` above. It says that the presentation is
/// structured and nothing else — not that the Java compiles ([`CompileStatus`]), not that it is
/// equivalent to the input ([`SemanticValidation`]), and not that it was run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Conservative,
    Fallback,
    Structured,
}

/// The syntax plane of the produced presentation: whether it is Java, and whether that Java was
/// checked.
///
/// `NotJava` is the P2 baseline and the only variant this pipeline publishes — a report
/// assembled here describes a bytecode analysis, so it states no Java syntax at all. The
/// recovery layer (P3 1.3) states `NotJava` in a second case too: a readable result that holds a
/// name or control structure Java cannot express is not claimed as Java syntax, whatever its
/// [`Representation`] says.
///
/// `Checked` and `Unchecked` are the recovery layer's (P3 1.3) — P2 produces neither: `Checked`
/// is Java text that really passed the syntax check the run declares, and `Unchecked` is Java
/// text published without one. Neither variant says that the text compiles
/// ([`CompileStatus`]), that it is equivalent to the input ([`SemanticValidation`]), or that it
/// was ever run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyntaxStatus {
    NotJava,
    Checked,
    Unchecked,
}

/// Whether the produced presentation was actually recompiled in a declared environment.
///
/// `NotAttempted` is the P2 baseline and the only variant this pipeline publishes, and it is
/// also what the recovery layer states whenever no compilation ran: publishing Java text does
/// not by itself mean the text can be recompiled at all. `Compiles` and `Failed` belong to the
/// recovery layer's controlled recompilation (P3 3.3): the run really compiled the produced text
/// in the environment it declares, and either that compilation accepted it or it did not.
/// `Failed` is only for a compilation that really ran and failed.
///
/// Either variant is evidence about the sample, compiler and profile it ran under, never a
/// general claim that the input is Java 8 recompilable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompileStatus {
    NotAttempted,
    Compiles,
    Failed,
}

/// Strongest semantic evidence that applies to this report.
///
/// The variants are evidence about *this build's own artifacts*, never about the artifact the
/// request named: a report that states [`SemanticValidation::LocalInvariants`] still says
/// nothing about whether the bytecode is legal — that is the verifier's question, which
/// [`VerificationStatus`] answers — and nothing about the Java a decompiler would print.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemanticValidation {
    /// The local invariants this build is able to check **did** pass over the IR the run
    /// published: exactly one definition per value, def-use agreement in both directions, one
    /// phi input per logical predecessor, and one value behind the two slots of a category-2
    /// pair.
    ///
    /// The evidence is the `ssa` phase's own: those checks are what that phase runs, and a body
    /// that contradicts one of them is answered with `Inconsistent` (`ir_ssa_inconsistent`), so
    /// a phase that reached `Completed` passed them. Nothing else raises this variant — not a
    /// produced canonical CFG, not a complete coverage plane, and not 5.3's fixture
    /// differential evidence, which is per-sample and cannot speak for an ordinary production
    /// request.
    LocalInvariants,
    /// A fixture differential (5.3) compared this report's artifact with an oracle. That is
    /// per-sample evidence and is not claimed by a production request; the recovery layer's
    /// controlled recompile and behavior comparison (P3 3.3) is the same evidence class, and it
    /// labels the sample, compiler and profile it ran on just the same.
    FixtureDifferential,
    /// No semantic evidence applies: the run stopped before the `ssa` phase completed, never
    /// scheduled it, or was refused before it read anything.
    Unproven,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoBodyKind {
    Abstract,
    Native,
}

/// Whether the method body was located and read, and why not when it has none.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MethodBodyState {
    /// No body was located or read, so the report states no body fact at all.
    ///
    /// This is also the state when a budget stop, cancellation or an unrequested body
    /// phase ends the request before the `Code` attribute was read: it does NOT mean that
    /// the method has no body, and it is not a `DeclaredWithoutBody` finding.
    NotInspected,
    Present,
    /// The payload field name is the line-format name: the internal tag and the payload
    /// field must not both be `kind` (invariant 7).
    DeclaredWithoutBody {
        no_body_kind: NoBodyKind,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodAnalysisRequest {
    pub environment: ResolutionEnvironment,
    pub method: PhysicalMethodId,
    /// Requested set; the engine normalizes it to the fixed phase order, deduplicates it
    /// and expands the prerequisites of the requested phases.
    pub stages: Vec<AnalysisStage>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodAnalysisReport {
    pub environment_identity: EnvironmentIdentity,
    pub environment_problems: Vec<EnvironmentProblem>,
    pub method: PhysicalMethodId,
    pub loader: LoaderId,
    /// Body fact of this report. Nothing read is `NotInspected`, never `Present`; see
    /// [`MethodBodyState`].
    pub body: MethodBodyState,
    pub representation: Representation,
    /// Quality of the produced artifact. When `analysis = NotPerformed` no artifact was
    /// produced, so `Fallback` here only means "not `Conservative`" and never that a
    /// fallback recovery really happened; see [`Quality`].
    pub quality: Quality,
    pub syntax_status: SyntaxStatus,
    pub compile_status: CompileStatus,
    /// The strongest semantic evidence this run itself produced, decided by the run's own
    /// stage results — see [`SemanticValidation`] for what `LocalInvariants` does and does not
    /// mean.
    pub semantic_validation: SemanticValidation,
    pub verification: VerificationStatus,
    /// Requested phases after normalization, in phase order.
    pub requested_stages: Vec<AnalysisStage>,
    /// Phases this request scheduled, including the prerequisites of the requested ones,
    /// in phase order.
    pub stages: Vec<StageResult>,
    pub origin: OriginSet,
    /// Every class header this request read, in read order, at most once per
    /// `(definition, loader)`; empty when the request read nothing.
    ///
    /// A method-analysis request reads the driver method's own class definition by identity,
    /// recorded under [`crate::resolver::ReadReason::DriverMethodBody`] — the one reason that
    /// may name a body read, and the one that lets `reads` differ from the header-only
    /// closure. A demand stated through a closure a wider request shares (`MemberIrDemand`)
    /// publishes the records that demand added to it, under the reason it stated. A refused
    /// charge and a rejected environment record nothing, so an empty list is also what a run
    /// that never reached its first read reports.
    pub reads: Vec<HeaderRead>,
    pub coverage: Coverage,
    pub execution: ExecutionReport,
    pub diagnostics: Vec<Diagnostic>,
}

/// One member IR demand as the driver and the report read it: borrowed.
///
/// [`MethodAnalysisRequest`] is the owned public form, environment included. A consumer that
/// already runs under one environment — a request-scoped header closure that holds it, with the
/// environment decision the consumer reached once — states one member's demand through this value
/// instead of cloning that environment into a request: the member and the stages are borrowed, and
/// the two facts a legacy request leaves to its entry are stated outright. `defining_loader` is
/// the loader that defines the member's class: the one the driver read is bound to and the anchor
/// of the frames' named references. `reason` is why that class is read, and the read record
/// publishes it as given.
///
/// Nothing is validated here; [`validate_stages`] and the engine's driver read one value.
pub(crate) struct MemberIrDemand<'a> {
    pub(crate) method: &'a PhysicalMethodId,
    pub(crate) stages: &'a [AnalysisStage],
    pub(crate) defining_loader: &'a LoaderId,
    pub(crate) reason: ReadReason,
}

impl MethodAnalysisRequest {
    /// The demand of the legacy entries: the request's own member and stages, bound to the
    /// runtime load domain's loader as the defining loader and read for the driver method's body.
    /// Those are the only loader and the only reason a request states; a demand-driven consumer
    /// names both itself.
    pub(crate) fn demand(&self) -> MemberIrDemand<'_> {
        MemberIrDemand {
            method: &self.method,
            stages: &self.stages,
            defining_loader: &self.environment.runtime.load_domain.loader,
            reason: ReadReason::DriverMethodBody,
        }
    }
}

impl MemberIrDemand<'_> {
    /// Requested stages in fixed phase order, without duplicates.
    fn normalized_stages(&self) -> Vec<AnalysisStage> {
        AnalysisStage::ALL
            .into_iter()
            .filter(|stage| self.stages.contains(stage))
            .collect()
    }
}

/// Request-level checks of a method-analysis request: shape only, no artifact access.
pub(crate) fn validate_request(
    content: &[ArtifactSnapshot],
    request: &MethodAnalysisRequest,
) -> Result<()> {
    require_content_snapshot(content, &request.environment.runtime.physical.snapshot)?;
    validate_stages(&request.stages)
}

/// The stages one demand states: at least one, or there is nothing to run.
///
/// The one shape check a demand states on its own, shared by the legacy request and by a
/// borrowed demand: the environment a demand runs under is the caller's — a request has it
/// checked against its content, a scope checked it once when it opened.
pub(crate) fn validate_stages(stages: &[AnalysisStage]) -> Result<()> {
    if stages.is_empty() {
        return Err(Error::invalid_input(
            "analysis_no_stages",
            "a method-analysis request must ask for at least one stage",
        ));
    }
    Ok(())
}

/// One method-analysis run: what the scheduled passes reached, and what they read and
/// produced on the way.
///
/// The passes themselves are driven by the engine (they need the reader, the providers and the
/// raw CFG builder); this is the outcome a report is assembled from, so the report layer keeps
/// owning the schema and the engine keeps owning the pipeline. Nothing here is derived from
/// another field: a run that read no body states `NotInspected`, a run that covered a prefix
/// states `Partial`, and a run that stopped states why.
pub(crate) struct AnalysisRun {
    pub(crate) body: MethodBodyState,
    pub(crate) stages: Vec<StageResult>,
    pub(crate) reads: Vec<HeaderRead>,
    pub(crate) coverage: Coverage,
    /// Quality of the artifact this run produced, decided by the run: a run that published a
    /// canonical CFG is `Conservative`, and a run that stopped before the pass, or never
    /// scheduled it, is `Fallback`. The report does not re-derive it.
    pub(crate) quality: Quality,
    pub(crate) execution: ExecutionReport,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl AnalysisRun {
    /// A run that performs nothing: every scheduled stage stays `NotPerformed`, the body was
    /// never located, and the capability is reported as unavailable under `code`.
    ///
    /// This is the honest state of a request whose environment the validator rejected
    /// (invariant 2: a rejected environment never yields a result and never starts a read).
    pub(crate) fn not_performed(scheduled: &[AnalysisStage], code: &str, budget: &Budget) -> Self {
        Self {
            body: MethodBodyState::NotInspected,
            stages: scheduled
                .iter()
                .map(|stage| StageResult {
                    stage: *stage,
                    state: StageState::NotPerformed,
                })
                .collect(),
            reads: Vec::new(),
            coverage: Coverage::not_requested(),
            quality: Quality::Fallback,
            execution: ExecutionReport::Failed {
                reason: TerminationReason::Unsupported {
                    code: code.to_string(),
                },
                usage: budget.usage(),
            },
            diagnostics: vec![unavailable_diagnostic(code, "method IR analysis")],
        }
    }
}

/// Terminal mapping of a refusal, under the same contract the physical reports use: a budget
/// stop is a partial execution that names its dimension, a cancellation is a cancellation, and
/// a structural failure keeps the reader's own code.
pub(crate) fn terminal(error: &Error, usage: UsageSnapshot) -> (ExecutionReport, Diagnostic) {
    let diagnostic = |code: String, severity: DiagnosticSeverity| Diagnostic {
        code,
        severity,
        message: error.to_string(),
        provenance: None,
    };
    match error {
        Error::Cancelled { .. } => (
            ExecutionReport::Cancelled { usage },
            diagnostic("cancelled".to_string(), DiagnosticSeverity::Warning),
        ),
        Error::BudgetExceeded { dimension, .. } => (
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: *dimension,
                },
                usage,
            },
            diagnostic(
                format!(
                    "budget_exceeded_{}",
                    jarde_reader::artifact::budget_dimension_code(*dimension)
                ),
                DiagnosticSeverity::Warning,
            ),
        ),
        Error::InvalidInput { code, .. }
        | Error::Io {
            operation: code, ..
        } => (
            ExecutionReport::Failed {
                reason: TerminationReason::Error { code: code.clone() },
                usage,
            },
            diagnostic(code.clone(), DiagnosticSeverity::Error),
        ),
        Error::Unsupported { code, .. } => (
            ExecutionReport::Failed {
                reason: TerminationReason::Unsupported { code: code.clone() },
                usage,
            },
            diagnostic(code.clone(), DiagnosticSeverity::Error),
        ),
    }
}

/// Report of one method-analysis request: the environment facts, the run's own planes and the
/// product planes of this slice.
///
/// The environment problems and their diagnostics come first, then the run's diagnostics, which
/// is the order 1.1 fixed for a rejected environment and keeps every problem visible next to
/// the capability it prevented. The product planes are assembled at the P2 baseline value —
/// `Representation::Bytecode`, `SyntaxStatus::NotJava`, `CompileStatus::NotAttempted` and
/// `VerificationStatus::NotPerformed` — while their vocabularies also carry the recovery layer's
/// values since P3 1.1; nothing in this crate produces those, and no plane is derived from
/// another. The quality plane is the run's own — see [`Quality`] for the
/// rule 3.5 fixed — and `semantic_validation` is the run's evidence too, which is why only the
/// phase that checks it can raise it ([`SemanticValidation`]); `origin` stays empty because the
/// IR payloads are crate-private in P2 (invariant 11): the report anchors the request by
/// `method`, and 5.1 is where a published IR count would have to add its own field first.
///
/// The tables themselves leave the run beside this report, read-only, through
/// [`crate::engine::analyze_method_ir`] and [`crate::method_ir`] (P3 1.1) — never through a field
/// of this summary, and never by re-deriving one from it.
pub(crate) fn analysis_report(
    demand: &MemberIrDemand<'_>,
    problems: Vec<EnvironmentProblem>,
    environment_identity: EnvironmentIdentity,
    run: AnalysisRun,
) -> MethodAnalysisReport {
    let mut diagnostics = environment_diagnostics(&problems);
    diagnostics.extend(run.diagnostics);
    let semantic_validation = local_invariant_evidence(&run.stages);
    MethodAnalysisReport {
        environment_identity,
        environment_problems: problems,
        method: demand.method.clone(),
        // The loader the driver read is bound to: the one that defines the member's class when
        // the run performed its read. A legacy request states its caller domain and binds that
        // loader (`MethodAnalysisRequest::demand`); a demand-driven consumer names the defining
        // loader itself. A refused binding reports this same loader as the one that refused.
        loader: demand.defining_loader.clone(),
        body: run.body,
        representation: Representation::Bytecode,
        quality: run.quality,
        syntax_status: SyntaxStatus::NotJava,
        compile_status: CompileStatus::NotAttempted,
        semantic_validation,
        verification: VerificationStatus::NotPerformed,
        requested_stages: demand.normalized_stages(),
        stages: run.stages,
        origin: OriginSet::default(),
        reads: run.reads,
        coverage: run.coverage,
        execution: run.execution,
        diagnostics,
    }
}

/// The semantic evidence the stages of this run carry, and nothing else.
///
/// Local invariants are checked inside the `ssa` phase: a body that contradicts them is answered
/// with `Inconsistent`, so the phase reports `Partial` under its own code and the run behind it
/// is a stop, not a completion. A phase that reached `Completed` is therefore exactly the
/// evidence that those checks passed — and no other stage state is evidence of anything: a
/// scheduled-but-unreached phase, a phase this build stopped inside, and a phase the request
/// never scheduled all leave the plane `Unproven`, like a refused environment that ran nothing.
///
/// Nothing here re-derives a stage state from another plane, and nothing here reads the caller's
/// request: what a request asked for does not decide what it proved.
fn local_invariant_evidence(stages: &[StageResult]) -> SemanticValidation {
    let checked = stages
        .iter()
        .any(|stage| stage.stage == AnalysisStage::Ssa && stage.state == StageState::Completed);
    if checked {
        SemanticValidation::LocalInvariants
    } else {
        SemanticValidation::Unproven
    }
}
