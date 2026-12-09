//! Explicit three-stage composite query, declaration/dispatch resolution, and on-demand source
//! delivery pipeline (S6 / `A6.1`–`A6.3`).
//!
//! # Stage separation & non-overreach
//!
//! 1. **Stage 1 (Structural selection)** — delegates to [`jarde_query::query::execute`] without
//!    altering standalone `Engine::query` semantics or boundaries. When Stages 2 and 3 are
//!    `None`, zero resolver, `MethodIr`, `Region`, or AST work runs and `SourceTarget` is neither
//!    required nor consulted.
//! 2. **Stage 2 (Optional declaration resolution & bounded dispatch)** — connects structural
//!    candidates to [`jarde_jvm::resolve_symbol`] under the caller's explicit
//!    [`EnvironmentRequest`]. `Unknown` (`UnresolvedDependency`, `Ambiguous`, `UnsupportedPolicy`)
//!    and `OpenWorld` dispatch boundaries are preserved explicitly and never converted into
//!    `NoMatch`.
//! 3. **Stage 3 (Optional on-demand source delivery)** — decodes and recovers ONLY matched
//!    members/classes (and their `ReadReason`-justified dependencies) through the unified
//!    [`crate::fact_port::FactPortImpl`] (`HeaderDemandScope`) while reusing same-request
//!    [`PreparedClassRead`] materializations. Raw physical `XrefItem` records remain intact even
//!    when class-level projection hides synthetic members.

use std::collections::HashMap;

use jarde_java::{RECOVERY_SEMANTICS, RecoveryEvidenceRequest, SourceTarget};
use jarde_jvm::environment::{
    CallerContext, EnvironmentIdentity, ResolutionEnvironment, validate_environment,
};
use jarde_jvm::ir::MethodAnalysisRequest;
use jarde_jvm::resolver::{
    DispatchScope, ReferenceUse, ResolutionReport, ResolutionRequest, ResolutionState,
};
use jarde_jvm::semantics::RESOLUTION_SEMANTICS;
use jarde_query::query::{
    QUERY_ENGINE_SCHEMA, QueryAnalysis, QueryCoverage, QueryCursor, QueryReport, QueryRequest,
    XrefItem, XrefOperation, XrefTarget,
};
use jarde_reader::artifact::ArtifactSnapshot;
use jarde_reader::budget::{Budget, Limits, UsageSnapshot};
use jarde_reader::error::{Error, Result};
use jarde_reader::ledger::{OperationLedger, UsageOwner};
use jarde_reader::model::{
    Coverage, CoverageDimension, CoverageState, Diagnostic, DiagnosticSeverity, Digest,
    ExecutionReport, Location, PhysicalDefinitionId, PhysicalMethodId, SymbolRef,
    TerminationReason,
};
use jarde_reader::prepared::{PreparedClass, PreparedClassRead};
use serde::{Deserialize, Serialize};

use crate::class_source::{ClassSourceReport, ClassSourceRequest};
use crate::facade::{
    ClassRef, Engine, EnvironmentRequest, MethodOperation, MethodRecoveryInput, OperationOutcome,
    RecoveredMethod, merge_execution, recovery_presented, stop_execution,
};
use crate::fact_port::FactPortImpl;

/// Version of the composite query pipeline schema bound into every [`CompositeQueryCursor`].
pub const COMPOSITE_QUERY_SCHEMA: u16 = 1;

/// Explicit Stage 2 declaration resolution and optional bounded dispatch configuration.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeResolutionStage {
    /// Optional bounded known-candidate dispatch scope evaluated when a member resolves.
    pub dispatch: Option<DispatchScope>,
    /// Optional per-stage resource ceiling (intersected inside the caller's global `Budget`).
    pub limits: Option<Limits>,
}

/// Which physical unit Stage 3 delivers Java source for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompositeSourceMode {
    /// Recover one method body per matched item (via `analyze_prepared_method_ir` + `FactPortImpl`).
    Method,
    /// Recover the whole owning class unit with class-level projection and `ClassSourceMap`.
    ClassSource,
}

/// Whether Stage 3 targets the matched site's enclosing member/class or Stage 2's resolved target.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompositeRecoveryTarget {
    /// Recover the enclosing method (or enclosing class in `ClassSource` mode) containing the xref.
    #[default]
    Enclosing,
    /// Recover the declaration resolved in Stage 2 (method or owning class).
    ResolvedTarget,
}

/// Lexical/projection policy bound into [`CompositeQueryCursor`] for Stage 3 source delivery.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompositeProjectionPolicy {
    /// Standard Java source recovery & class-level projection for the declared `SourceTarget`.
    #[default]
    Standard,
    /// Explicitly distinct projection policy tag for cursor-binding verification and callers that
    /// declare non-default lexical/projection preferences.
    PreserveExplicitCasts,
}

/// Explicit Stage 3 on-demand source delivery configuration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeRecoveryStage {
    pub mode: CompositeSourceMode,
    #[serde(default)]
    pub target: CompositeRecoveryTarget,
    /// Required only when Stage 3 is requested; never consulted for Stage 1 or Stage 1+2 queries.
    pub source_target: SourceTarget,
    #[serde(default)]
    pub projection_policy: CompositeProjectionPolicy,
    #[serde(default)]
    pub evidence: RecoveryEvidenceRequest,
    /// Optional per-stage resource ceiling (intersected inside the caller's global `Budget`).
    pub limits: Option<Limits>,
}

/// Explicit typed composite request connecting structural query, resolution, and source delivery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeQueryRequest {
    /// Stage 1 structural predicate (`query.cursor` must be `None`; use `CompositeQueryRequest::cursor`).
    pub query: QueryRequest,
    /// Optional per-stage resource ceiling for Stage 1.
    pub stage1_limits: Option<Limits>,
    /// Explicit execution environment; required when `resolution` or `recovery` is requested.
    pub environment: Option<EnvironmentRequest>,
    /// Optional Stage 2 declaration resolution & bounded dispatch stage.
    pub resolution: Option<CompositeResolutionStage>,
    /// Optional Stage 3 on-demand source delivery stage.
    pub recovery: Option<CompositeRecoveryStage>,
    /// Continuation cursor from a previous page of the exact same stage plan.
    pub cursor: Option<CompositeQueryCursor>,
}

impl CompositeQueryRequest {
    /// Creates a Stage-1-only structural composite request (Stage 2 and Stage 3 `NotRequested`).
    pub fn structural(query: QueryRequest) -> Self {
        Self {
            query,
            stage1_limits: None,
            environment: None,
            resolution: None,
            recovery: None,
            cursor: None,
        }
    }

    /// Attaches Stage 2 declaration resolution (and optional bounded dispatch) under `environment`.
    pub fn with_resolution(
        mut self,
        environment: EnvironmentRequest,
        stage: CompositeResolutionStage,
    ) -> Self {
        self.environment = Some(environment);
        self.resolution = Some(stage);
        self
    }

    /// Attaches Stage 3 on-demand source delivery under `environment`.
    pub fn with_recovery(
        mut self,
        environment: EnvironmentRequest,
        stage: CompositeRecoveryStage,
    ) -> Self {
        self.environment = Some(environment);
        self.recovery = Some(stage);
        self
    }

    /// Continues from a previous page's cursor (page size and budget remain execution parameters).
    pub fn with_cursor(mut self, cursor: CompositeQueryCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }
}

/// Public continuation cursor binding the complete composite stage plan, environment identity,
/// source target, projection policy, and semantic versions.
///
/// `query.max_items` (`page_size`) and budget limits are execution parameters and may vary across
/// pages without invalidating the cursor. Changing any bound identity dimension rejects the cursor
/// with `query_cursor_mismatch` before any scan, resolution, or recovery work starts.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeQueryCursor {
    pub composite_schema: u16,
    pub engine_schema: u16,
    pub resolution_semantics: u16,
    pub recovery_semantics: Option<u16>,
    pub stage1_cursor: QueryCursor,
    pub plan_digest: Digest,
}

/// Pagination metadata for one composite query page.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeQueryPage {
    pub has_more: bool,
    pub returned_items: u64,
    pub cursor: Option<CompositeQueryCursor>,
}

/// Whether an optional stage ran or was explicitly not requested.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompositeStageStatus<T> {
    NotRequested,
    Executed { report: T },
}

/// Stage 1 structural selection summary, preserving its own coverage and execution plane.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeStage1Report {
    pub analysis: QueryAnalysis,
    pub coverage: QueryCoverage,
    pub execution: ExecutionReport,
    pub usage: UsageSnapshot,
}

/// Stage 2 declaration resolution & bounded dispatch summary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeStage2Report {
    pub environment_identity: EnvironmentIdentity,
    pub resolution_semantics: u16,
    pub coverage: Coverage,
    pub execution: ExecutionReport,
    pub usage: UsageSnapshot,
    pub resolved_count: u64,
    pub unknown_count: u64,
    pub open_world_count: u64,
    pub not_applicable_count: u64,
    pub skipped_count: u64,
}

/// Stage 3 on-demand source delivery summary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeStage3Report {
    pub mode: CompositeSourceMode,
    pub target: CompositeRecoveryTarget,
    pub source_target: SourceTarget,
    pub projection_policy: CompositeProjectionPolicy,
    pub recovery_semantics: u16,
    pub coverage: Coverage,
    pub execution: ExecutionReport,
    pub usage: UsageSnapshot,
    pub recovered_count: u64,
    pub not_applicable_count: u64,
    pub skipped_count: u64,
}

/// Per-item Stage 2 resolution disposition, keeping `Unknown` and `Skipped` distinct from `NoMatch`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompositeItemResolution {
    NotRequested,
    Resolved {
        report: Box<ResolutionReport>,
        dispatch_open_world: bool,
    },
    /// Unresolved dependency, ambiguous declaration, unsupported policy, or non-resolved state.
    Unknown {
        reason: String,
        report: Box<ResolutionReport>,
    },
    NotApplicable {
        reason: String,
    },
    Skipped {
        reason: String,
    },
}

/// Per-item Stage 3 source delivery disposition.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CompositeItemRecovery {
    NotRequested,
    Method {
        target: PhysicalMethodId,
        recovered: Box<RecoveredMethod>,
    },
    Class {
        target: PhysicalDefinitionId,
        outcome: Box<OperationOutcome<ClassSourceReport>>,
    },
    NotApplicable {
        reason: String,
    },
    Skipped {
        reason: String,
    },
}

/// One composite result item carrying raw physical xref, Stage 2 resolution, and Stage 3 recovery
/// side-by-side so projection never erases physical facts.
#[derive(Clone, Debug, Serialize)]
pub struct CompositeQueryItem {
    pub item: XrefItem,
    pub resolution: CompositeItemResolution,
    pub recovery: CompositeItemRecovery,
}

/// Complete report for one composite query page.
#[derive(Clone, Debug, Serialize)]
pub struct CompositeQueryReport {
    pub composite_schema: u16,
    pub stage1: CompositeStage1Report,
    pub stage2: CompositeStageStatus<CompositeStage2Report>,
    pub stage3: CompositeStageStatus<CompositeStage3Report>,
    pub items: Vec<CompositeQueryItem>,
    pub page: CompositeQueryPage,
    pub execution: ExecutionReport,
    pub diagnostics: Vec<Diagnostic>,
}

impl CompositeQueryReport {
    /// Total cumulative resource usage across all stages of this composite operation.
    pub fn usage(&self) -> &UsageSnapshot {
        match &self.execution {
            ExecutionReport::Complete { usage }
            | ExecutionReport::Partial { usage, .. }
            | ExecutionReport::Cancelled { usage }
            | ExecutionReport::Failed { usage, .. } => usage,
        }
    }
}

/// Deterministic canonical encoder for [`CompositeQueryCursor::plan_digest`].
///
/// Uses `Debug` over complete structural plan tuples ONLY via explicit length-delimited tagged
/// fields derived directly from canonical values (zero reliance on `serde_json` in the root
/// production dependency graph, zero lossy normalization of raw `JvmBytes`/`ArchiveNameBytes`).
fn push_len_bytes(out: &mut Vec<u8>, tag: &[u8], data: &[u8]) {
    out.extend_from_slice(&(tag.len() as u64).to_le_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(data);
}

fn push_debug_field(out: &mut Vec<u8>, tag: &[u8], value: &impl std::fmt::Debug) {
    let rendered = format!("{value:?}");
    push_len_bytes(out, tag, rendered.as_bytes());
}

fn compute_plan_digest(
    request: &CompositeQueryRequest,
    environment_identity: Option<&EnvironmentIdentity>,
) -> Digest {
    let mut buf = Vec::with_capacity(512);
    push_len_bytes(
        &mut buf,
        b"composite_schema",
        &COMPOSITE_QUERY_SCHEMA.to_le_bytes(),
    );
    push_len_bytes(
        &mut buf,
        b"engine_schema",
        &QUERY_ENGINE_SCHEMA.to_le_bytes(),
    );
    push_len_bytes(
        &mut buf,
        b"resolution_semantics",
        &RESOLUTION_SEMANTICS.to_le_bytes(),
    );
    let recovery_semantics = request.recovery.as_ref().map(|_| RECOVERY_SEMANTICS);
    push_debug_field(&mut buf, b"recovery_semantics", &recovery_semantics);

    // Stage 1 identity (explicitly excludes execution knobs `max_items` and `cursor`).
    push_debug_field(&mut buf, b"s1_relation", &request.query.relation);
    push_debug_field(&mut buf, b"s1_target", &request.query.target);
    push_debug_field(&mut buf, b"s1_physical", &request.query.physical);
    push_debug_field(&mut buf, b"s1_consumers", &request.query.consumers);

    // Stage 2 identity: full `EnvironmentIdentity` (runtime profile, ALL participating domains
    // in order including parent loaders, ordered roots, raw prefixes, delegation, module mode,
    // ALL header providers, ALL content snapshots) + optional `DispatchScope`.
    match &request.resolution {
        None => push_len_bytes(&mut buf, b"s2", b"none"),
        Some(stage) => {
            push_len_bytes(&mut buf, b"s2", b"some");
            push_debug_field(&mut buf, b"s2_dispatch", &stage.dispatch);
            let env = environment_identity.expect("validated environment present for Stage 2");
            push_debug_field(&mut buf, b"s2_env_runtime", &env.runtime);
            push_debug_field(&mut buf, b"s2_env_domains", &env.domains);
            push_debug_field(&mut buf, b"s2_env_providers", &env.providers);
            push_debug_field(&mut buf, b"s2_env_content", &env.content);
        }
    }

    // Stage 3 identity: mode, target selector, `SourceTarget`, projection policy, evidence policy,
    // `RECOVERY_SEMANTICS`, and full `EnvironmentIdentity`.
    match &request.recovery {
        None => push_len_bytes(&mut buf, b"s3", b"none"),
        Some(stage) => {
            push_len_bytes(&mut buf, b"s3", b"some");
            push_debug_field(&mut buf, b"s3_mode", &stage.mode);
            push_debug_field(&mut buf, b"s3_target", &stage.target);
            push_debug_field(&mut buf, b"s3_source_target", &stage.source_target);
            push_debug_field(&mut buf, b"s3_projection_policy", &stage.projection_policy);
            push_debug_field(&mut buf, b"s3_evidence", &stage.evidence);
            let env = environment_identity.expect("validated environment present for Stage 3");
            push_debug_field(&mut buf, b"s3_env_runtime", &env.runtime);
            push_debug_field(&mut buf, b"s3_env_domains", &env.domains);
            push_debug_field(&mut buf, b"s3_env_providers", &env.providers);
            push_debug_field(&mut buf, b"s3_env_content", &env.content);
        }
    }

    Digest::of_bytes(&buf)
}

fn validate_cursor(
    cursor: &CompositeQueryCursor,
    expected_recovery_semantics: Option<u16>,
    expected_plan_digest: &Digest,
) -> Result<()> {
    if cursor.composite_schema != COMPOSITE_QUERY_SCHEMA
        || cursor.engine_schema != QUERY_ENGINE_SCHEMA
        || cursor.resolution_semantics != RESOLUTION_SEMANTICS
        || cursor.recovery_semantics != expected_recovery_semantics
        || cursor.plan_digest != *expected_plan_digest
    {
        return Err(Error::invalid_input(
            "query_cursor_mismatch",
            "the composite cursor does not match the declared stage plan, environment identity, \
             source target, projection policy, or semantic versions",
        ));
    }
    Ok(())
}

fn stage_budget(
    global: &Budget,
    ledger: &OperationLedger,
    store: &crate::OperationStore,
    stage_limits: Option<&Limits>,
    owner: UsageOwner,
) -> Budget {
    let limits = stage_limits
        .cloned()
        .unwrap_or_else(|| global.limits().clone());
    let mut child = store.attached_to(Budget::with_cancellation_token(
        limits,
        global.cancellation_token(),
    ));
    child.with_ledger(ledger.clone(), owner);
    child
}

fn reference_use_for_item(item: &XrefItem) -> Option<(SymbolRef, ReferenceUse)> {
    let XrefTarget::Symbol { value } = &item.target else {
        return None;
    };
    let use_kind = match value {
        SymbolRef::Class { .. } => ReferenceUse::ClassReference,
        SymbolRef::Field { .. } => match item.operation {
            XrefOperation::PutField | XrefOperation::PutStatic => ReferenceUse::FieldWrite,
            _ => ReferenceUse::FieldRead,
        },
        SymbolRef::Method { .. } => match item.operation {
            XrefOperation::InvokeStatic => ReferenceUse::InvokeStatic,
            XrefOperation::InvokeSpecial => ReferenceUse::InvokeSpecial,
            XrefOperation::InvokeInterface => ReferenceUse::InvokeInterface,
            XrefOperation::InvokeDynamic => ReferenceUse::InvokeDynamic,
            _ => ReferenceUse::InvokeVirtual,
        },
    };
    Some((value.clone(), use_kind))
}

fn enclosing_method_of(item: &XrefItem) -> Option<PhysicalMethodId> {
    match &item.source.location {
        Location::Code { method, .. } => Some(method.clone()),
        _ => None,
    }
}

fn enclosing_definition_of(item: &XrefItem) -> Option<PhysicalDefinitionId> {
    match &item.source.location {
        Location::Code { method, .. } => Some(method.owner.clone()),
        Location::ClassOffset { definition, .. }
        | Location::Attribute {
            owner: definition, ..
        } => Some(definition.clone()),
        Location::Container { .. } | Location::Entry { .. } | Location::Resource { .. } => None,
    }
}

fn resolved_method_of(resolution: &CompositeItemResolution) -> Option<PhysicalMethodId> {
    let CompositeItemResolution::Resolved { report, .. } = resolution else {
        return None;
    };
    let resolved = report.resolved.as_ref()?;
    let SymbolRef::Method {
        name, descriptor, ..
    } = &resolved.member
    else {
        return None;
    };
    Some(PhysicalMethodId {
        owner: resolved.definition.clone(),
        name: name.clone(),
        descriptor: descriptor.clone(),
    })
}

fn resolved_definition_of(resolution: &CompositeItemResolution) -> Option<PhysicalDefinitionId> {
    let CompositeItemResolution::Resolved { report, .. } = resolution else {
        return None;
    };
    report.resolved.as_ref().map(|r| r.definition.clone())
}

fn execution_stopped(execution: &ExecutionReport) -> bool {
    !matches!(execution, ExecutionReport::Complete { .. })
}

fn outcome_execution(outcome: &OperationOutcome<ClassSourceReport>) -> &ExecutionReport {
    match outcome {
        OperationOutcome::Performed(report) => &report.execution,
        OperationOutcome::Ambiguous(candidates) | OperationOutcome::Incomplete(candidates) => {
            &candidates.execution
        }
    }
}

fn stop_reason_label(execution: &ExecutionReport) -> String {
    match execution {
        ExecutionReport::Complete { .. } => "complete".to_owned(),
        ExecutionReport::Cancelled { .. } => "cancelled".to_owned(),
        ExecutionReport::Partial { reason, .. } | ExecutionReport::Failed { reason, .. } => {
            match reason {
                TerminationReason::BudgetExceeded { dimension } => {
                    format!("budget_exceeded:{dimension:?}")
                }
                TerminationReason::Error { code } => format!("error:{code}"),
                TerminationReason::Unsupported { code } => format!("unsupported:{code}"),
            }
        }
    }
}

fn error_stop_label(error: &Error) -> String {
    match error {
        Error::Cancelled { .. } => "cancelled".to_owned(),
        Error::BudgetExceeded { dimension, .. } => format!("budget_exceeded:{dimension:?}"),
        _ => format!("error:{}", crate::facade::error_code(error)),
    }
}

fn coverage_dimension(state: CoverageState) -> CoverageDimension {
    CoverageDimension {
        state,
        scanned: Vec::new(),
        skipped: Vec::new(),
        uninterpreted_extensions: Vec::new(),
    }
}

fn snapshot_for_definition<'a>(
    content: &'a [ArtifactSnapshot],
    definition: &PhysicalDefinitionId,
) -> Option<&'a ArtifactSnapshot> {
    content
        .iter()
        .find(|snapshot| snapshot.id() == definition.snapshot())
}

fn prepare_definition_read(
    content: &[ArtifactSnapshot],
    definition: &PhysicalDefinitionId,
    reads: &mut HashMap<PhysicalDefinitionId, PreparedClassRead>,
    budget: &mut Budget,
) -> Result<()> {
    if reads.contains_key(definition) {
        budget.poll()?;
        return Ok(());
    }
    let Some(snapshot) = snapshot_for_definition(content, definition) else {
        return Err(crate::facade::snapshot_not_provided(definition.snapshot()));
    };
    let read = match definition.location.entry() {
        Some(entry) => snapshot.prepared_class(entry, budget)?,
        None => snapshot.prepared_root_class(budget)?,
    };
    reads.insert(definition.clone(), read);
    Ok(())
}

impl Engine {
    /// Executes an explicit three-stage composite request connecting physical structural
    /// screening (Stage 1), optional declaration/bounded-dispatch resolution (Stage 2), and
    /// optional on-demand Java source delivery (Stage 3).
    ///
    /// Standalone [`Engine::query`] remains unchanged and never starts resolution or recovery.
    pub fn composite_query(
        &self,
        content: &[ArtifactSnapshot],
        request: &CompositeQueryRequest,
        budget: &mut Budget,
    ) -> Result<CompositeQueryReport> {
        execute_composite_query(self, content, request, budget)
    }
}

/// Executes an explicit three-stage composite query request.
pub fn execute_composite_query(
    engine: &Engine,
    content: &[ArtifactSnapshot],
    request: &CompositeQueryRequest,
    budget: &mut Budget,
) -> Result<CompositeQueryReport> {
    if request.query.cursor.is_some() {
        return Err(Error::invalid_input(
            "composite_nested_cursor_disallowed",
            "pass continuation cursors through `CompositeQueryRequest::cursor`, not `query.cursor`",
        ));
    }

    let snapshot_id = &request.query.physical.snapshot;
    let Some(snapshot) = content
        .iter()
        .find(|candidate| candidate.id() == snapshot_id)
    else {
        return Err(crate::facade::snapshot_not_provided(snapshot_id));
    };

    let needs_env = request.resolution.is_some() || request.recovery.is_some();
    if needs_env && request.environment.is_none() {
        return Err(Error::invalid_input(
            "composite_environment_required",
            "Stage 2 resolution and Stage 3 source recovery require an explicit `environment`",
        ));
    }
    if let Some(recovery) = &request.recovery
        && recovery.target == CompositeRecoveryTarget::ResolvedTarget
        && request.resolution.is_none()
    {
        return Err(Error::invalid_input(
            "composite_resolved_target_requires_resolution",
            "`CompositeRecoveryTarget::ResolvedTarget` requires Stage 2 `resolution` to be enabled",
        ));
    }

    // Build and validate environment identity (zero bytes read) BEFORE validating the cursor,
    // so parent roots, raw prefixes, delegation, provider bindings, and snapshots are bound into
    // `plan_digest` before any work starts.
    let built_env: Option<(ResolutionEnvironment, EnvironmentIdentity)> =
        if let Some(env_req) = &request.environment {
            let env = env_req.build(content)?;
            let (_problems, identity) = validate_environment(content, &env);
            Some((env, identity))
        } else {
            None
        };
    let env_identity = built_env.as_ref().map(|(_, id)| id);
    let expected_recovery_semantics = request.recovery.as_ref().map(|_| RECOVERY_SEMANTICS);
    let plan_digest = compute_plan_digest(request, env_identity);

    if let Some(cursor) = &request.cursor {
        validate_cursor(cursor, expected_recovery_semantics, &plan_digest)?;
    }

    // Establish one shared global ledger so every stage enforces both its own cap and the
    // caller's global limits, cancellation token, and optional FactsCache.
    let store = crate::OperationStore::of(budget);
    let ledger = match budget.ledger() {
        Some(existing) => existing.clone(),
        None => {
            let created = OperationLedger::new(budget);
            budget.with_ledger(created.clone(), UsageOwner::Discovery);
            created
        }
    };

    // --- Stage 1: Structural query (delegated directly to jarde-query) ---
    let mut stage1_query = request.query.clone();
    stage1_query.cursor = request.cursor.as_ref().map(|c| c.stage1_cursor.clone());
    let mut stage1_budget = stage_budget(
        budget,
        &ledger,
        &store,
        request.stage1_limits.as_ref(),
        UsageOwner::Discovery,
    );
    let stage1_raw: QueryReport =
        jarde_query::query::execute(snapshot, &stage1_query, &mut stage1_budget)?;
    let stage1_usage = stage1_budget.usage();
    let stage1_report = CompositeStage1Report {
        analysis: stage1_raw.analysis.clone(),
        coverage: stage1_raw.coverage.clone(),
        execution: stage1_raw.execution.clone(),
        usage: stage1_usage,
    };

    let mut diagnostics = stage1_raw.diagnostics;
    let mut aggregate_execution = stage1_raw.execution.clone();

    let mut items: Vec<CompositeQueryItem> = stage1_raw
        .items
        .into_iter()
        .map(|item| CompositeQueryItem {
            item,
            resolution: CompositeItemResolution::NotRequested,
            recovery: CompositeItemRecovery::NotRequested,
        })
        .collect();

    let mut global_stopped = execution_stopped(&aggregate_execution)
        || budget.cancellation_token().is_cancelled()
        || ledger.stop_reason().is_some();

    // --- Stage 2: Optional declaration resolution & bounded dispatch ---
    let stage2_status = if let Some(stage2_cfg) = &request.resolution {
        let (env, identity) = built_env
            .as_ref()
            .expect("environment validated above for Stage 2");
        let mut stage2_budget = stage_budget(
            budget,
            &ledger,
            &store,
            stage2_cfg.limits.as_ref(),
            UsageOwner::Discovery,
        );
        let mut stage2_execution = ExecutionReport::Complete {
            usage: stage2_budget.usage(),
        };
        let mut resolved_count = 0_u64;
        let mut unknown_count = 0_u64;
        let mut open_world_count = 0_u64;
        let mut not_applicable_count = 0_u64;
        let mut skipped_count = 0_u64;
        let mut stage2_stopped_reason: Option<String> = if global_stopped {
            Some(stop_reason_label(&aggregate_execution))
        } else {
            None
        };

        for entry in &mut items {
            if let Some(reason) = &stage2_stopped_reason {
                entry.resolution = CompositeItemResolution::Skipped {
                    reason: reason.clone(),
                };
                skipped_count = skipped_count.saturating_add(1);
                continue;
            }
            if let Err(err) = stage2_budget.poll() {
                let stop_exec = stop_execution(&err, &stage2_budget);
                let label = error_stop_label(&err);
                merge_execution(&mut stage2_execution, stop_exec.clone());
                merge_execution(&mut aggregate_execution, stop_exec);
                global_stopped = true;
                stage2_stopped_reason = Some(label.clone());
                entry.resolution = CompositeItemResolution::Skipped { reason: label };
                skipped_count = skipped_count.saturating_add(1);
                continue;
            }
            let Some((symbol, use_kind)) = reference_use_for_item(&entry.item) else {
                entry.resolution = CompositeItemResolution::NotApplicable {
                    reason: "literal_target_has_no_symbol_declaration".to_owned(),
                };
                not_applicable_count = not_applicable_count.saturating_add(1);
                continue;
            };
            let caller = CallerContext {
                loader: env.runtime.load_domain.loader.clone(),
                enclosing: enclosing_method_of(&entry.item),
            };
            let dispatch = if matches!(symbol, SymbolRef::Method { .. }) {
                stage2_cfg.dispatch.clone()
            } else {
                None
            };
            let res_req = ResolutionRequest {
                environment: env.clone(),
                target: symbol,
                use_kind,
                caller,
                dispatch,
            };
            match jarde_jvm::resolve_symbol(content, &res_req, &mut stage2_budget) {
                Ok(report) => {
                    let stopped = execution_stopped(&report.execution);
                    if stopped {
                        merge_execution(&mut stage2_execution, report.execution.clone());
                        merge_execution(&mut aggregate_execution, report.execution.clone());
                        global_stopped = true;
                        stage2_stopped_reason = Some(stop_reason_label(&report.execution));
                    }
                    let dispatch_open_world =
                        report.dispatch.as_ref().is_some_and(|d| d.open_world);
                    if dispatch_open_world {
                        open_world_count = open_world_count.saturating_add(1);
                    }
                    match report.state {
                        Some(ResolutionState::Resolved) => {
                            resolved_count = resolved_count.saturating_add(1);
                            entry.resolution = CompositeItemResolution::Resolved {
                                report: Box::new(report),
                                dispatch_open_world,
                            };
                        }
                        Some(state) => {
                            unknown_count = unknown_count.saturating_add(1);
                            entry.resolution = CompositeItemResolution::Unknown {
                                reason: format!("{state:?}"),
                                report: Box::new(report),
                            };
                        }
                        None => {
                            unknown_count = unknown_count.saturating_add(1);
                            let reason = if stopped {
                                stop_reason_label(&report.execution)
                            } else {
                                "resolution_not_performed".to_owned()
                            };
                            entry.resolution = CompositeItemResolution::Unknown {
                                reason,
                                report: Box::new(report),
                            };
                        }
                    }
                }
                Err(err) => {
                    let stop_exec = stop_execution(&err, &stage2_budget);
                    let label = error_stop_label(&err);
                    merge_execution(&mut stage2_execution, stop_exec.clone());
                    merge_execution(&mut aggregate_execution, stop_exec);
                    global_stopped = true;
                    stage2_stopped_reason = Some(label.clone());
                    entry.resolution = CompositeItemResolution::Skipped { reason: label };
                    skipped_count = skipped_count.saturating_add(1);
                }
            }
        }

        let stage2_usage = stage2_budget.usage();
        let stage2_exec =
            jarde_reader::accounting::with_usage(stage2_execution, stage2_usage.clone());
        let runtime_state = if skipped_count > 0
            || execution_stopped(&stage2_exec)
            || unknown_count > 0
            || open_world_count > 0
        {
            CoverageState::Partial
        } else {
            CoverageState::CompleteWithinSchema
        };
        let stage2_coverage = Coverage {
            artifact_structural: stage1_report
                .coverage
                .dimensions
                .artifact_structural
                .clone(),
            runtime_resolution: coverage_dimension(runtime_state),
            dynamic_analysis: CoverageDimension::not_requested(),
        };
        CompositeStageStatus::Executed {
            report: CompositeStage2Report {
                environment_identity: identity.clone(),
                resolution_semantics: RESOLUTION_SEMANTICS,
                coverage: stage2_coverage,
                execution: stage2_exec,
                usage: stage2_usage,
                resolved_count,
                unknown_count,
                open_world_count,
                not_applicable_count,
                skipped_count,
            },
        }
    } else {
        CompositeStageStatus::NotRequested
    };

    // --- Stage 3: Optional on-demand source delivery (reuses PreparedClass + FactPortImpl) ---
    let stage3_status = if let Some(stage3_cfg) = &request.recovery {
        let (env, _) = built_env
            .as_ref()
            .expect("environment validated above for Stage 3");
        let env_req = request
            .environment
            .as_ref()
            .expect("environment request present for Stage 3");
        let mut stage3_budget = stage_budget(
            budget,
            &ledger,
            &store,
            stage3_cfg.limits.as_ref(),
            UsageOwner::Methods,
        );
        let mut stage3_execution = ExecutionReport::Complete {
            usage: stage3_budget.usage(),
        };
        let mut recovered_count = 0_u64;
        let mut not_applicable_count = 0_u64;
        let mut skipped_count = 0_u64;
        let mut stage3_stopped_reason: Option<String> = if global_stopped {
            Some(stop_reason_label(&aggregate_execution))
        } else {
            None
        };

        // Request-local reuse caches:
        // - `prepared_reads` materializes each owner class at most once per request.
        // - `fact_port` keeps one `HeaderDemandScope` across all matched items in the request.
        // - `class_source_cache` avoids rebuilding the same class unit twice in one page.
        let mut prepared_reads: HashMap<PhysicalDefinitionId, PreparedClassRead> = HashMap::new();
        let mut class_source_cache: HashMap<
            PhysicalDefinitionId,
            OperationOutcome<ClassSourceReport>,
        > = HashMap::new();
        let mut fact_port =
            if stage3_stopped_reason.is_none() && stage3_cfg.mode == CompositeSourceMode::Method {
                match FactPortImpl::open(content, env, None, None) {
                    Ok(port) => Some(port),
                    Err(err) => {
                        let stop_exec = stop_execution(&err, &stage3_budget);
                        let label = error_stop_label(&err);
                        merge_execution(&mut stage3_execution, stop_exec.clone());
                        merge_execution(&mut aggregate_execution, stop_exec);
                        global_stopped = true;
                        stage3_stopped_reason = Some(label);
                        None
                    }
                }
            } else {
                None
            };

        for entry in &mut items {
            if let Some(reason) = &stage3_stopped_reason {
                entry.recovery = CompositeItemRecovery::Skipped {
                    reason: reason.clone(),
                };
                skipped_count = skipped_count.saturating_add(1);
                continue;
            }
            if let Err(err) = stage3_budget.poll() {
                let stop_exec = stop_execution(&err, &stage3_budget);
                let label = error_stop_label(&err);
                merge_execution(&mut stage3_execution, stop_exec.clone());
                merge_execution(&mut aggregate_execution, stop_exec);
                global_stopped = true;
                stage3_stopped_reason = Some(label.clone());
                entry.recovery = CompositeItemRecovery::Skipped { reason: label };
                skipped_count = skipped_count.saturating_add(1);
                continue;
            }

            match stage3_cfg.mode {
                CompositeSourceMode::Method => {
                    let target_method = match stage3_cfg.target {
                        CompositeRecoveryTarget::Enclosing => enclosing_method_of(&entry.item),
                        CompositeRecoveryTarget::ResolvedTarget => {
                            resolved_method_of(&entry.resolution)
                        }
                    };
                    let Some(method_id) = target_method else {
                        entry.recovery = CompositeItemRecovery::NotApplicable {
                            reason: "matched_item_has_no_physical_method_target".to_owned(),
                        };
                        not_applicable_count = not_applicable_count.saturating_add(1);
                        continue;
                    };
                    if let Err(err) = prepare_definition_read(
                        content,
                        &method_id.owner,
                        &mut prepared_reads,
                        &mut stage3_budget,
                    ) {
                        let stop_exec = stop_execution(&err, &stage3_budget);
                        let label = error_stop_label(&err);
                        merge_execution(&mut stage3_execution, stop_exec.clone());
                        merge_execution(&mut aggregate_execution, stop_exec);
                        global_stopped = true;
                        stage3_stopped_reason = Some(label.clone());
                        entry.recovery = CompositeItemRecovery::Skipped { reason: label };
                        skipped_count = skipped_count.saturating_add(1);
                        continue;
                    }
                    let read = prepared_reads
                        .get(&method_id.owner)
                        .expect("prepared read cached above");
                    crate::d0_counts::class_prepared();
                    let prepared = match PreparedClass::prepare(read, &mut stage3_budget) {
                        Ok(prepared) => prepared,
                        Err(err) => {
                            let stop_exec = stop_execution(&err, &stage3_budget);
                            let label = error_stop_label(&err);
                            merge_execution(&mut stage3_execution, stop_exec.clone());
                            merge_execution(&mut aggregate_execution, stop_exec);
                            global_stopped = true;
                            stage3_stopped_reason = Some(label.clone());
                            entry.recovery = CompositeItemRecovery::Skipped { reason: label };
                            skipped_count = skipped_count.saturating_add(1);
                            continue;
                        }
                    };
                    let method_req = MethodAnalysisRequest {
                        environment: env.clone(),
                        method: method_id.clone(),
                        stages: MethodOperation::Recovery.stages().to_vec(),
                    };
                    let analyzed = match jarde_jvm::analyze_prepared_method_ir(
                        content,
                        &prepared,
                        &method_req,
                        &mut stage3_budget,
                    ) {
                        Ok(analyzed) => analyzed,
                        Err(err) => {
                            let stop_exec = stop_execution(&err, &stage3_budget);
                            let label = error_stop_label(&err);
                            merge_execution(&mut stage3_execution, stop_exec.clone());
                            merge_execution(&mut aggregate_execution, stop_exec);
                            global_stopped = true;
                            stage3_stopped_reason = Some(label.clone());
                            entry.recovery = CompositeItemRecovery::Skipped { reason: label };
                            skipped_count = skipped_count.saturating_add(1);
                            continue;
                        }
                    };
                    if analyzed.ir().code().is_some() {
                        crate::d0_counts::body_decoded();
                    } else if execution_stopped(&analyzed.report().execution) {
                        let stop_exec = analyzed.report().execution.clone();
                        let label = stop_reason_label(&stop_exec);
                        merge_execution(&mut stage3_execution, stop_exec.clone());
                        merge_execution(&mut aggregate_execution, stop_exec);
                        global_stopped = true;
                        stage3_stopped_reason = Some(label.clone());
                        entry.recovery = CompositeItemRecovery::Skipped { reason: label };
                        skipped_count = skipped_count.saturating_add(1);
                        continue;
                    }
                    match recovery_presented(
                        MethodRecoveryInput {
                            content,
                            source_target: stage3_cfg.source_target,
                            request: &method_req,
                            evidence: &stage3_cfg.evidence,
                        },
                        analyzed,
                        Some(&prepared),
                        &mut stage3_budget,
                        fact_port.as_mut(),
                    ) {
                        Ok(recovered) => {
                            let stopped = execution_stopped(&recovered.analysis().execution)
                                || execution_stopped(&recovered.recovery().execution);
                            if stopped {
                                merge_execution(
                                    &mut stage3_execution,
                                    recovered.analysis().execution.clone(),
                                );
                                merge_execution(
                                    &mut stage3_execution,
                                    recovered.recovery().execution.clone(),
                                );
                                merge_execution(
                                    &mut aggregate_execution,
                                    recovered.analysis().execution.clone(),
                                );
                                merge_execution(
                                    &mut aggregate_execution,
                                    recovered.recovery().execution.clone(),
                                );
                                global_stopped = true;
                                stage3_stopped_reason = Some(stop_reason_label(&stage3_execution));
                            }
                            recovered_count = recovered_count.saturating_add(1);
                            entry.recovery = CompositeItemRecovery::Method {
                                target: method_id,
                                recovered: Box::new(recovered),
                            };
                        }
                        Err(err) => {
                            let stop_exec = stop_execution(&err, &stage3_budget);
                            let label = error_stop_label(&err);
                            merge_execution(&mut stage3_execution, stop_exec.clone());
                            merge_execution(&mut aggregate_execution, stop_exec);
                            global_stopped = true;
                            stage3_stopped_reason = Some(label.clone());
                            entry.recovery = CompositeItemRecovery::Skipped { reason: label };
                            skipped_count = skipped_count.saturating_add(1);
                        }
                    }
                }
                CompositeSourceMode::ClassSource => {
                    let target_def = match stage3_cfg.target {
                        CompositeRecoveryTarget::Enclosing => enclosing_definition_of(&entry.item),
                        CompositeRecoveryTarget::ResolvedTarget => {
                            resolved_definition_of(&entry.resolution)
                        }
                    };
                    let Some(definition) = target_def else {
                        entry.recovery = CompositeItemRecovery::NotApplicable {
                            reason: "matched_item_has_no_physical_class_target".to_owned(),
                        };
                        not_applicable_count = not_applicable_count.saturating_add(1);
                        continue;
                    };
                    if let Some(cached) = class_source_cache.get(&definition) {
                        recovered_count = recovered_count.saturating_add(1);
                        entry.recovery = CompositeItemRecovery::Class {
                            target: definition,
                            outcome: Box::new(cached.clone()),
                        };
                        continue;
                    }
                    let class_req = ClassSourceRequest {
                        environment: env_req.clone(),
                        class: ClassRef::Definition {
                            definition: definition.clone(),
                        },
                        source_target: stage3_cfg.source_target,
                    };
                    match engine.class_source_with_evidence(
                        content,
                        &class_req,
                        &stage3_cfg.evidence,
                        &mut stage3_budget,
                    ) {
                        Ok(outcome) => {
                            let exec = outcome_execution(&outcome).clone();
                            let stopped = execution_stopped(&exec);
                            if stopped {
                                merge_execution(&mut stage3_execution, exec.clone());
                                merge_execution(&mut aggregate_execution, exec.clone());
                                global_stopped = true;
                                stage3_stopped_reason = Some(stop_reason_label(&exec));
                            } else {
                                class_source_cache.insert(definition.clone(), outcome.clone());
                            }
                            recovered_count = recovered_count.saturating_add(1);
                            entry.recovery = CompositeItemRecovery::Class {
                                target: definition,
                                outcome: Box::new(outcome),
                            };
                        }
                        Err(err) => {
                            let stop_exec = stop_execution(&err, &stage3_budget);
                            let label = error_stop_label(&err);
                            merge_execution(&mut stage3_execution, stop_exec.clone());
                            merge_execution(&mut aggregate_execution, stop_exec);
                            global_stopped = true;
                            stage3_stopped_reason = Some(label.clone());
                            entry.recovery = CompositeItemRecovery::Skipped { reason: label };
                            skipped_count = skipped_count.saturating_add(1);
                        }
                    }
                }
            }
        }

        let stage3_usage = stage3_budget.usage();
        let stage3_exec =
            jarde_reader::accounting::with_usage(stage3_execution, stage3_usage.clone());
        let stage3_state = if skipped_count > 0 || execution_stopped(&stage3_exec) {
            CoverageState::Partial
        } else {
            CoverageState::CompleteWithinSchema
        };
        let stage3_coverage = Coverage {
            artifact_structural: stage1_report
                .coverage
                .dimensions
                .artifact_structural
                .clone(),
            runtime_resolution: coverage_dimension(stage3_state),
            dynamic_analysis: CoverageDimension::not_requested(),
        };
        CompositeStageStatus::Executed {
            report: CompositeStage3Report {
                mode: stage3_cfg.mode,
                target: stage3_cfg.target,
                source_target: stage3_cfg.source_target,
                projection_policy: stage3_cfg.projection_policy,
                recovery_semantics: RECOVERY_SEMANTICS,
                coverage: stage3_coverage,
                execution: stage3_exec,
                usage: stage3_usage,
                recovered_count,
                not_applicable_count,
                skipped_count,
            },
        }
    } else {
        CompositeStageStatus::NotRequested
    };

    // Only issue a continuation cursor when Stage 1 issued one AND Stage 2/3 did not stop
    // mid-page leaving skipped items behind the Stage 1 boundary.
    let mid_page_stopped = items.iter().any(|entry| {
        matches!(entry.resolution, CompositeItemResolution::Skipped { .. })
            || matches!(entry.recovery, CompositeItemRecovery::Skipped { .. })
    });
    let next_cursor = if mid_page_stopped {
        None
    } else {
        stage1_raw
            .page
            .cursor
            .map(|stage1_cursor| CompositeQueryCursor {
                composite_schema: COMPOSITE_QUERY_SCHEMA,
                engine_schema: QUERY_ENGINE_SCHEMA,
                resolution_semantics: RESOLUTION_SEMANTICS,
                recovery_semantics: expected_recovery_semantics,
                stage1_cursor,
                plan_digest: plan_digest.clone(),
            })
    };
    let has_more = stage1_raw.page.has_more || mid_page_stopped;
    let total_usage = ledger.usage();
    let final_execution = jarde_reader::accounting::with_usage(aggregate_execution, total_usage);
    if global_stopped && matches!(final_execution, ExecutionReport::Complete { .. }) {
        diagnostics.push(Diagnostic {
            code: "composite_stop_observed".to_owned(),
            severity: DiagnosticSeverity::Warning,
            message: "composite pipeline observed a stop before completing all requested stages"
                .to_owned(),
            provenance: None,
        });
    }

    Ok(CompositeQueryReport {
        composite_schema: COMPOSITE_QUERY_SCHEMA,
        stage1: stage1_report,
        stage2: stage2_status,
        stage3: stage3_status,
        page: CompositeQueryPage {
            has_more,
            returned_items: items.len() as u64,
            cursor: next_cursor,
        },
        items,
        execution: final_execution,
        diagnostics,
    })
}
