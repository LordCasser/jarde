//! Artifact-level `.java` source tree and machine-readable manifest delivery (roadmap JV-B).
//!
//! This module is a thin, library-first delivery adapter over existing on-demand [`Engine`]
//! operations (`list_class_declarations`, `list_class_candidates`, `class_source`, and
//! `ArtifactSnapshot::read_entry`). It introduces no second scheduler, no second recoverer, and
//! no implicit cache.
//!
//! # Delivery contract vs. semantic equivalence
//!
//! A delivered source tree is a deterministic, auditable set of `.java` files and a machine-readable
//! [`SourceTreeManifest`] for browsing and inspection. Delivery completion (`ExecutionReport::Complete`)
//! means every physical entry in the requested scope was accounted for and written cleanly under
//! the declared budget; it is **not** a claim that the output tree is a rebuildable project,
//! compiles without external dependencies, or is runtime-equivalent to the input bytecode.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use jarde_jvm::ir::Quality;
use jarde_reader::artifact::{ArtifactKind, ArtifactSnapshot};
use jarde_reader::budget::{Budget, CountedBudgetDimension, Limits, UsageSnapshot};
use jarde_reader::error::{Error, Result};
use jarde_reader::ledger::{BulkStopKind, OperationLedger, UsageOwner};
use jarde_reader::model::{
    ByteSpan, Diagnostic, DiagnosticSeverity, Digest, ExecutionReport, JvmString, Location,
    PhysicalClassLocation, PhysicalDefinitionId, PhysicalEntryId, PhysicalVariant, Provenance,
    TerminationReason,
};
use jarde_reader::view::{PhysicalScope, PhysicalView};
use serde::{Deserialize, Serialize};

use crate::class_source::{
    ClassSourceAnonymousInterfaceProjection, ClassSourceMemberFamily, ClassSourceMemberProjection,
    ClassSourceNestedAnnotationFamily, ClassSourceNestedAnnotationProjection,
    ClassSourceNestedEnumFamily, ClassSourceNestedEnumProjection, ClassSourceOutcome,
    ClassSourceReport, ClassSourceRequest, MemberFamilyPhysicalAnchor,
};
use crate::facade::{
    ClassDeclarationItem, ClassNameBinding, ClassRef, Engine, EnvironmentPolicy,
    EnvironmentRequest, OperationOutcome,
};

/// Schema version of [`SourceTreeManifest`].
pub const SOURCE_TREE_MANIFEST_SCHEMA: u32 = 1;

/// What kind of artifact the source tree adapter promises to deliver.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceTreeDeliveryKind {
    /// Deterministic `.java` tree and manifest for browsing and auditing; never claims a
    /// rebuildable project, build script, or runtime equivalence.
    #[default]
    BrowseAuditTree,
}

/// How multiple physical entries mapping to the same relative output path are handled.
///
/// Neither policy ever silently overwrites an earlier file on disk.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceTreePathPolicy {
    /// Physical view default: preserve every distinct physical definition and resource by assigning
    /// deterministic disambiguated paths when two entries collide on the same canonical path.
    #[default]
    DisambiguatePhysical,
    /// Refuse any second or subsequent entry colliding on an already-claimed output path, recording
    /// `SkippedCollision` and a diagnostic without overwriting the first entry.
    RefuseCollision,
}

fn default_source_tree_workers() -> usize {
    1
}

/// One source-tree delivery request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceTreeRequest {
    /// Requested Java source syntax level, independent of the runtime environment.
    pub source_target: crate::SourceTarget,
    /// Explicit environment, physical scope, layout policy, and runtime profile.
    pub environment: EnvironmentRequest,
    /// Explicit opt-in for copying non-class resource entries into `resources/` under the output
    /// directory. Every copied byte is read through `ArtifactSnapshot::read_entry` and charged to
    /// `CountedBudgetDimension::OutputBytes`. Resources are never executed, and no build script is
    /// generated.
    #[serde(default)]
    pub copy_resources: bool,
    /// Policy for colliding output paths across duplicate entries.
    #[serde(default)]
    pub path_policy: SourceTreePathPolicy,
    /// Bounded worker concurrency for recovering independent classes within each nesting wave.
    /// `1` runs sequentially without spawning worker threads; values `> 1` share one
    /// [`OperationLedger`] and optional [`jarde_reader::FactsCache`] so the operation budget is
    /// never multiplied by worker count. `0` is an input error.
    #[serde(default = "default_source_tree_workers")]
    pub workers: usize,
    /// Optional per-class local limits enforced alongside the operation's total `budget`.
    /// When `Some`, a single pathological class exhausting its local limits stops locally without
    /// halting the rest of the artifact, while any global budget exhaustion still halts the run.
    #[serde(default)]
    pub class_limits: Option<Limits>,
    /// Presentation style for emitted `.java` files (`ergonomic` by default, or `canonical` for
    /// exact proof-anchored fully qualified output with hex floats and provenance banners).
    #[serde(default)]
    pub style: crate::EmissionStyle,
}

/// Method-level recovery breakdown for one delivered source unit.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceUnitMethodSummary {
    pub total: u64,
    pub structured: u64,
    pub conservative: u64,
    pub fallback: u64,
    pub no_body: u64,
    pub unspelled: u64,
    pub refused: u64,
    pub has_unrecovered_members: bool,
}

/// Delivery verdict for one physical class definition.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceUnitOutcome {
    /// Written cleanly to `relative_path` under the output directory.
    Written,
    /// Proved nested class folded into its enclosing owner's `.java` source unit; no duplicate
    /// standalone file was written.
    FoldedIntoOwner {
        owner: PhysicalDefinitionId,
        owner_path: String,
    },
    /// Not written because another entry already claimed `colliding_path` under
    /// [`SourceTreePathPolicy::RefuseCollision`].
    SkippedCollision { colliding_path: String },
    /// Refused before any filesystem touch because the derived path was unsafe or non-UTF-8.
    RefusedPath { reason: String },
    /// `Engine::class_source` could not produce a class source text for this definition.
    FailedClassSource { reason: String },
    /// Creating, writing, or flushing the output file failed; any partial file was removed.
    FailedIo { reason: String },
    /// Stopped by budget exhaustion or cancellation before this file could be written.
    Stopped,
    /// Not reached because an earlier stop or I/O failure terminated delivery.
    Unprocessed,
}

/// One physical class definition recorded in [`SourceTreeManifest`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceTreeUnit {
    pub definition: PhysicalDefinitionId,
    pub declared_class: JvmString,
    pub name_binding: ClassNameBinding,
    pub relative_path: Option<String>,
    pub bytes_written: u64,
    pub text_digest: Option<Digest>,
    pub collision_disambiguated: bool,
    pub folded_definitions: Vec<PhysicalDefinitionId>,
    pub omitted_or_hidden_members: u64,
    pub method_summary: SourceUnitMethodSummary,
    pub class_execution: Option<ExecutionReport>,
    pub outcome: SourceUnitOutcome,
}

/// Delivery verdict for one non-class resource entry in scope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResourceDeliveryOutcome {
    /// Copied to `relative_path` under the output directory and flushed.
    Copied,
    /// Not copied because `copy_resources` was `false`; zero resource bytes were read.
    Omitted,
    /// Not copied because another entry already claimed `colliding_path` under
    /// [`SourceTreePathPolicy::RefuseCollision`].
    SkippedCollision { colliding_path: String },
    /// Refused before any filesystem touch because the resource path was unsafe or non-UTF-8.
    RefusedPath { reason: String },
    /// Reading the resource entry from the snapshot failed.
    FailedRead { reason: String },
    /// Creating, writing, or flushing the output file failed; any partial file was removed.
    FailedIo { reason: String },
    /// Stopped by budget exhaustion or cancellation before this resource could be copied.
    Stopped,
    /// Not reached because an earlier stop or I/O failure terminated delivery.
    Unprocessed,
}

/// One non-class resource entry recorded in [`SourceTreeManifest`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceTreeResource {
    pub entry: PhysicalEntryId,
    pub relative_path: Option<String>,
    pub bytes_written: u64,
    pub content_digest: Option<Digest>,
    pub collision_disambiguated: bool,
    pub outcome: ResourceDeliveryOutcome,
}

/// Machine-readable manifest for one [`Engine::export_source_tree`] run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceTreeManifest {
    pub schema: u32,
    pub delivery_kind: SourceTreeDeliveryKind,
    pub source_target: crate::SourceTarget,
    pub environment: EnvironmentRequest,
    pub copy_resources: bool,
    pub path_policy: SourceTreePathPolicy,
    pub view: PhysicalView,
    pub units: Vec<SourceTreeUnit>,
    pub unconfirmed_classes: Vec<PhysicalClassLocation>,
    pub resources: Vec<SourceTreeResource>,
    pub limits: Limits,
    pub usage: UsageSnapshot,
    pub execution: ExecutionReport,
    pub diagnostics: Vec<Diagnostic>,
}

impl Engine {
    /// Export a deterministic `.java` source tree for every physical class in the request's scope
    /// into `output_dir`, optionally copying non-class resources, and return a machine-readable
    /// [`SourceTreeManifest`].
    ///
    /// Every file is written with `create_new(true)` so pre-existing files are never silently
    /// overwritten. Any cancellation, budget exhaustion, path refusal, collision refusal, class
    /// read failure, or I/O error is recorded honestly and keeps `manifest.execution` non-`Complete`.
    pub fn export_source_tree(
        &self,
        content: &[ArtifactSnapshot],
        request: &SourceTreeRequest,
        output_dir: &Path,
        budget: &mut Budget,
    ) -> Result<SourceTreeManifest> {
        if request.workers == 0 {
            return Err(Error::invalid_input(
                "source_tree_invalid_workers",
                "source-tree workers must be at least 1",
            ));
        }
        let limits = budget.limits().clone();
        let snapshot = content
            .iter()
            .find(|candidate| candidate.id() == &request.environment.snapshot)
            .ok_or_else(|| {
                Error::invalid_input(
                    "source_tree_unknown_snapshot",
                    "the source-tree request references a snapshot that was not provided",
                )
            })?;

        let view = PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: request.environment.scope.clone(),
        };
        let mut diagnostics = Vec::new();
        let mut execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };

        // Pre-flight poll: respect pre-cancellation before touching disk or reading entries.
        if let Err(error) = budget.poll() {
            diagnostics.push(error_diagnostic(&error, None));
            return Ok(SourceTreeManifest {
                schema: SOURCE_TREE_MANIFEST_SCHEMA,
                delivery_kind: SourceTreeDeliveryKind::BrowseAuditTree,
                source_target: request.source_target,
                environment: request.environment.clone(),
                copy_resources: request.copy_resources,
                path_policy: request.path_policy,
                view,
                units: Vec::new(),
                unconfirmed_classes: Vec::new(),
                resources: Vec::new(),
                limits,
                usage: budget.usage(),
                execution: execution_for_error(&error, budget),
                diagnostics,
            });
        }

        // Validate/create output_dir cleanly.
        if let Err(io_err) = fs::create_dir_all(output_dir) {
            let reason = format!(
                "create output directory `{}`: {io_err}",
                output_dir.display()
            );
            diagnostics.push(diagnostic(
                "source_tree_output_dir",
                DiagnosticSeverity::Error,
                reason,
                None,
            ));
            return Ok(SourceTreeManifest {
                schema: SOURCE_TREE_MANIFEST_SCHEMA,
                delivery_kind: SourceTreeDeliveryKind::BrowseAuditTree,
                source_target: request.source_target,
                environment: request.environment.clone(),
                copy_resources: request.copy_resources,
                path_policy: request.path_policy,
                view,
                units: Vec::new(),
                unconfirmed_classes: Vec::new(),
                resources: Vec::new(),
                limits,
                usage: budget.usage(),
                execution: ExecutionReport::Failed {
                    usage: budget.usage(),
                    reason: TerminationReason::Error {
                        code: "source_tree_output_dir".to_owned(),
                    },
                },
                diagnostics,
            });
        }

        // 1. Single-pass scope inventory: enumerate once, partition all class candidates and
        //    non-class resources before reading `.class` headers, confirm declarations, and build
        //    the read-only `ExactCensusIndex` for Stage-2 folding censuses.
        let inventory =
            self.collect_source_tree_inventory(snapshot, &request.environment.scope, budget)?;
        merge_execution(&mut execution, &inventory.execution);
        diagnostics.extend(inventory.diagnostics);
        let unconfirmed_classes = inventory.unconfirmed_classes;
        let resource_ids = inventory.resource_ids;
        let resource_entries = inventory.resource_entries;
        let census_index = inventory.census_index;

        // Order class declarations deterministically so outer classes precede `$` nested classes
        // within the same container and physical variant.
        let mut ordered_classes = inventory.declarations;
        ordered_classes.sort_by_key(class_delivery_order_key);

        // Pre-index top-level simple class names per package only when the snapshot forms a closed
        // single-ZIP `PlainJar` `SnapshotAll` scope with a complete class inventory; otherwise pass
        // `None` so ergonomic formatting conservatively skips external import shortening.
        let closed_same_pkg_scope = request.style == crate::EmissionStyle::Ergonomic
            && content.len() == 1
            && snapshot.kind() == ArtifactKind::Zip
            && request.environment.scope == PhysicalScope::SnapshotAll
            && matches!(request.environment.policy, EnvironmentPolicy::PlainJar)
            && matches!(inventory.execution, ExecutionReport::Complete { .. })
            && unconfirmed_classes.is_empty();
        let mut package_simple_names: HashMap<String, BTreeSet<String>> = HashMap::new();
        if closed_same_pkg_scope {
            for item in &ordered_classes {
                if let Ok(internal) = std::str::from_utf8(&item.declaration.this_class.raw().0) {
                    let (pkg, simple) = match internal.rsplit_once('/') {
                        Some((p, s)) => (p.replace('/', "."), s),
                        None => (String::new(), internal),
                    };
                    if !simple.contains('$') {
                        package_simple_names
                            .entry(pkg)
                            .or_default()
                            .insert(simple.to_owned());
                    }
                }
            }
        }
        let empty_package_types = BTreeSet::new();

        let mut claimed_paths: BTreeSet<String> = BTreeSet::new();
        let mut folded_into: HashMap<PhysicalDefinitionId, (PhysicalDefinitionId, String)> =
            HashMap::new();
        let mut units = Vec::with_capacity(ordered_classes.len());
        let mut halted = execution_stopped(&execution);
        let mut saw_non_complete_unit = !unconfirmed_classes.is_empty();

        // 2. Recover and deliver each physical class unit in deterministic nesting-depth waves.
        //
        // Within a single `(container, variant, dollar_depth)` wave, no class can fold a sibling
        // at the same depth (folding strictly targets deeper `$` children). Recovering each wave
        // in bounded chunks of `request.workers` threads while committing outputs sequentially in
        // `ordered_classes` order preserves identical fold suppression, path collision resolution,
        // manifest ordering, and shared `OperationLedger` budget accounting.
        //
        // When we construct an internal ledger for parallel waves, we run the wave loop against a
        // local coordinator budget attached to that ledger and reconcile the ledger's cumulative
        // usage back onto `budget` afterwards so no latched internal ledger leaks onto the caller's
        // subsequent charges (e.g. CLI document funding).
        let needs_ledger = request.workers > 1 || request.class_limits.is_some();
        let owns_ledger = needs_ledger && budget.ledger().is_none();
        let mut shared_ledger = if needs_ledger {
            Some(match budget.ledger() {
                Some(existing) => existing.clone(),
                None => OperationLedger::new_isolated(budget),
            })
        } else {
            None
        };
        let per_class_limits = request
            .class_limits
            .clone()
            .unwrap_or_else(|| limits.clone());
        let store = crate::OperationStore::of(budget);
        let mut owned_coord_budget = if owns_ledger {
            let ledger = shared_ledger.as_ref().expect("owns_ledger implies Some");
            let mut coord = store.attached_to(Budget::with_cancellation_token(
                limits.clone(),
                budget.cancellation_token(),
            ));
            coord.with_ledger(ledger.clone(), UsageOwner::Discovery);
            Some(coord)
        } else {
            None
        };
        let active_budget: &mut Budget = owned_coord_budget.as_mut().unwrap_or(budget);

        let chunk_size = if request.workers <= 1 {
            1
        } else {
            request.workers.saturating_mul(8).min(256)
        };

        let mut wave_start = 0usize;
        while wave_start < ordered_classes.len() {
            let wave_key = class_wave_key(&ordered_classes[wave_start]);
            let mut wave_end = wave_start + 1;
            while wave_end < ordered_classes.len()
                && class_wave_key(&ordered_classes[wave_end]) == wave_key
            {
                wave_end += 1;
            }

            let mut cursor = wave_start;
            while cursor < wave_end {
                let chunk_end = (cursor + chunk_size).min(wave_end);
                let mut ready: Vec<PreparedClassDelivery> = Vec::with_capacity(chunk_end - cursor);
                let mut pre_units: Vec<Option<SourceTreeUnit>> =
                    (cursor..chunk_end).map(|_| None).collect();

                for (offset, item) in ordered_classes[cursor..chunk_end].iter().enumerate() {
                    // A successful owner write already delivered this child, even if later work halted.
                    if let Some((owner, owner_path)) = folded_into.remove(&item.definition) {
                        pre_units[offset] = Some(SourceTreeUnit {
                            definition: item.definition.clone(),
                            declared_class: item.declaration.this_class.clone(),
                            name_binding: item.binding.clone(),
                            relative_path: Some(owner_path.clone()),
                            bytes_written: 0,
                            text_digest: None,
                            collision_disambiguated: false,
                            folded_definitions: Vec::new(),
                            omitted_or_hidden_members: 0,
                            method_summary: SourceUnitMethodSummary::default(),
                            class_execution: None,
                            outcome: SourceUnitOutcome::FoldedIntoOwner { owner, owner_path },
                        });
                        continue;
                    }

                    if halted {
                        saw_non_complete_unit = true;
                        pre_units[offset] =
                            Some(unprocessed_unit(item, SourceUnitOutcome::Unprocessed));
                        continue;
                    }

                    let class_prov = class_provenance(&item.definition);
                    if let Err(error) = active_budget.poll() {
                        halted = true;
                        saw_non_complete_unit = true;
                        let reconciled = reconcile_stop_execution(
                            execution_for_error(&error, active_budget),
                            active_budget,
                            shared_ledger.as_ref(),
                        );
                        merge_execution(&mut execution, &reconciled);
                        diagnostics.push(reconciled_stop_diagnostic(
                            &reconciled,
                            &error,
                            Some(class_prov),
                        ));
                        pre_units[offset] =
                            Some(unprocessed_unit(item, SourceUnitOutcome::Stopped));
                        continue;
                    }

                    let class_req = ClassSourceRequest {
                        source_target: request.source_target,
                        class: ClassRef::Definition {
                            definition: item.definition.clone(),
                        },
                        environment: request.environment.clone(),
                    };
                    ready.push(PreparedClassDelivery {
                        offset,
                        item: item.clone(),
                        class_prov,
                        class_req,
                    });
                }

                // Execute ready tasks (sequential fast path when 1 task or 1 worker; bounded
                // work-stealing scoped threads via the single bulk scheduler sharing one
                // `OperationLedger` and caller-attached `OperationStore` otherwise).
                let outcomes: Vec<std::result::Result<WaveTaskOutcome, ()>> = if ready.len() <= 1
                    || request.workers <= 1
                {
                    let mut seq = Vec::with_capacity(ready.len());
                    for task in &ready {
                        let res = if let Some(ledger) = shared_ledger.as_ref() {
                            if active_budget.cancellation_token().is_cancelled()
                                || ledger.is_stopped()
                            {
                                WaveTaskOutcome::SkippedAfterGlobalStop
                            } else {
                                let mut class_budget =
                                    store.attached_to(Budget::with_cancellation_token(
                                        per_class_limits.clone(),
                                        active_budget.cancellation_token(),
                                    ));
                                class_budget.with_ledger(ledger.clone(), UsageOwner::Methods);
                                WaveTaskOutcome::Completed(Box::new(self.class_source_for_tree(
                                    content,
                                    &task.class_req,
                                    Some(&census_index),
                                    &mut class_budget,
                                )))
                            }
                        } else {
                            WaveTaskOutcome::Completed(Box::new(self.class_source_for_tree(
                                content,
                                &task.class_req,
                                Some(&census_index),
                                active_budget,
                            )))
                        };
                        seq.push(Ok(res));
                    }
                    seq
                } else {
                    let ledger = shared_ledger.as_ref().expect("checked above");
                    let cancel = active_budget.cancellation_token();
                    crate::bulk::run_scoped_wave_bounded(&ready, request.workers, |task| {
                        if cancel.is_cancelled() || ledger.is_stopped() {
                            return WaveTaskOutcome::SkippedAfterGlobalStop;
                        }
                        let mut worker_budget = store.attached_to(Budget::with_cancellation_token(
                            per_class_limits.clone(),
                            cancel.clone(),
                        ));
                        worker_budget.with_ledger(ledger.clone(), UsageOwner::Methods);
                        WaveTaskOutcome::Completed(Box::new(self.class_source_for_tree(
                            content,
                            &task.class_req,
                            Some(&census_index),
                            &mut worker_budget,
                        )))
                    })
                };

                // Commit ready task results in strict deterministic chunk order:
                // 1. If already halted, emit `Unprocessed` with zero path/collision diagnostics.
                // 2. Otherwise evaluate path safety and collision claiming BEFORE matching
                //    `WaveTaskOutcome`, preserving exact `RefusedPath`/`SkippedCollision`
                //    precedence even if speculative recovery stopped locally.
                // 3. Otherwise commit the `WaveTaskOutcome`, reconciling global ledger stop
                //    reasons so `BudgetExceeded` is never masked as `Cancelled`.
                for (task, outcome) in ready.into_iter().zip(outcomes) {
                    let offset = task.offset;
                    if halted {
                        saw_non_complete_unit = true;
                        pre_units[offset] =
                            Some(unprocessed_unit(&task.item, SourceUnitOutcome::Unprocessed));
                        continue;
                    }

                    let canonical_rel = match derive_class_relative_path(
                        &task.item.definition,
                        &task.item.declaration.this_class,
                    ) {
                        Ok(path) => path,
                        Err(reason) => {
                            saw_non_complete_unit = true;
                            diagnostics.push(diagnostic(
                                "source_tree_unsafe_path",
                                DiagnosticSeverity::Error,
                                reason.clone(),
                                Some(task.class_prov),
                            ));
                            pre_units[offset] = Some(unprocessed_unit(
                                &task.item,
                                SourceUnitOutcome::RefusedPath { reason },
                            ));
                            continue;
                        }
                    };

                    let (resolved_rel, disambiguated) = match claim_output_path(
                        &canonical_rel,
                        &task.item.definition,
                        request.path_policy,
                        &mut claimed_paths,
                    ) {
                        Ok(claimed) => claimed,
                        Err(colliding_path) => {
                            saw_non_complete_unit = true;
                            diagnostics.push(diagnostic(
                                "source_tree_path_collision",
                                DiagnosticSeverity::Error,
                                format!("refused colliding source path `{colliding_path}`"),
                                Some(task.class_prov),
                            ));
                            pre_units[offset] = Some(unprocessed_unit(
                                &task.item,
                                SourceUnitOutcome::SkippedCollision { colliding_path },
                            ));
                            continue;
                        }
                    };
                    if disambiguated {
                        diagnostics.push(diagnostic(
                            "source_tree_duplicate_path",
                            DiagnosticSeverity::Warning,
                            format!(
                                "disambiguated colliding source path `{canonical_rel}` to `{resolved_rel}`"
                            ),
                            Some(task.class_prov.clone()),
                        ));
                    }

                    let unit = match outcome {
                        Err(()) => {
                            halted = true;
                            saw_non_complete_unit = true;
                            let reason =
                                "source-tree worker panicked during class recovery".to_owned();
                            diagnostics.push(diagnostic(
                                "source_tree_worker_panic",
                                DiagnosticSeverity::Error,
                                reason.clone(),
                                Some(task.class_prov),
                            ));
                            merge_execution(
                                &mut execution,
                                &ExecutionReport::Failed {
                                    usage: current_usage(active_budget, shared_ledger.as_ref()),
                                    reason: TerminationReason::Error {
                                        code: "source_tree_worker_panic".to_owned(),
                                    },
                                },
                            );
                            unprocessed_unit(
                                &task.item,
                                SourceUnitOutcome::FailedClassSource { reason },
                            )
                        }
                        Ok(WaveTaskOutcome::SkippedAfterGlobalStop) => {
                            halted = true;
                            saw_non_complete_unit = true;
                            let stop_exec =
                                execution_for_ledger_stop(active_budget, shared_ledger.as_ref());
                            merge_execution(&mut execution, &stop_exec);
                            diagnostics
                                .push(ledger_stop_diagnostic(&stop_exec, Some(task.class_prov)));
                            unprocessed_unit(&task.item, SourceUnitOutcome::Stopped)
                        }
                        Ok(WaveTaskOutcome::Completed(class_result)) => {
                            let same_pkg = if closed_same_pkg_scope {
                                let pkg_key =
                                    std::str::from_utf8(&task.item.declaration.this_class.raw().0)
                                        .ok()
                                        .and_then(|internal| internal.rsplit_once('/'))
                                        .map(|(p, _)| p.replace('/', "."))
                                        .unwrap_or_default();
                                Some(
                                    package_simple_names
                                        .get(&pkg_key)
                                        .unwrap_or(&empty_package_types),
                                )
                            } else {
                                None
                            };
                            commit_class_source_result(
                                task,
                                resolved_rel,
                                disambiguated,
                                *class_result,
                                request.style,
                                same_pkg,
                                output_dir,
                                active_budget,
                                shared_ledger.as_ref(),
                                &mut halted,
                                &mut saw_non_complete_unit,
                                &mut execution,
                                &mut diagnostics,
                                &mut folded_into,
                            )
                        }
                    };
                    pre_units[offset] = Some(unit);
                }

                for unit in pre_units {
                    units.push(unit.expect("every slot in chunk populated"));
                }
                cursor = chunk_end;
            }
            wave_start = wave_end;
        }
        drop(owned_coord_budget);
        if owns_ledger && let Some(ledger) = shared_ledger.take() {
            budget.sync_from_ledger(&ledger);
        }

        // 3. Account for every non-class resource entry in scope.
        let mut resources = Vec::with_capacity(resource_ids.len());
        for entry_id in resource_ids {
            let res_prov = entry_provenance(&entry_id);
            if !request.copy_resources {
                resources.push(SourceTreeResource {
                    entry: entry_id,
                    relative_path: None,
                    bytes_written: 0,
                    content_digest: None,
                    collision_disambiguated: false,
                    outcome: ResourceDeliveryOutcome::Omitted,
                });
                continue;
            }
            if halted {
                saw_non_complete_unit = true;
                resources.push(SourceTreeResource {
                    entry: entry_id,
                    relative_path: None,
                    bytes_written: 0,
                    content_digest: None,
                    collision_disambiguated: false,
                    outcome: ResourceDeliveryOutcome::Unprocessed,
                });
                continue;
            }
            if let Err(error) = budget.poll() {
                halted = true;
                saw_non_complete_unit = true;
                merge_execution(&mut execution, &execution_for_error(&error, budget));
                diagnostics.push(error_diagnostic(&error, Some(res_prov)));
                resources.push(SourceTreeResource {
                    entry: entry_id,
                    relative_path: None,
                    bytes_written: 0,
                    content_digest: None,
                    collision_disambiguated: false,
                    outcome: ResourceDeliveryOutcome::Stopped,
                });
                continue;
            }

            let canonical_rel = match derive_resource_relative_path(&entry_id) {
                Ok(path) => path,
                Err(reason) => {
                    saw_non_complete_unit = true;
                    diagnostics.push(diagnostic(
                        "source_tree_unsafe_path",
                        DiagnosticSeverity::Error,
                        reason.clone(),
                        Some(res_prov),
                    ));
                    resources.push(SourceTreeResource {
                        entry: entry_id,
                        relative_path: None,
                        bytes_written: 0,
                        content_digest: None,
                        collision_disambiguated: false,
                        outcome: ResourceDeliveryOutcome::RefusedPath { reason },
                    });
                    continue;
                }
            };

            let (resolved_rel, disambiguated) = match claim_resource_path(
                &canonical_rel,
                entry_id.ordinal,
                request.path_policy,
                &mut claimed_paths,
            ) {
                Ok(claimed) => claimed,
                Err(colliding_path) => {
                    saw_non_complete_unit = true;
                    diagnostics.push(diagnostic(
                        "source_tree_path_collision",
                        DiagnosticSeverity::Error,
                        format!("refused colliding resource path `{colliding_path}`"),
                        Some(res_prov),
                    ));
                    resources.push(SourceTreeResource {
                        entry: entry_id,
                        relative_path: None,
                        bytes_written: 0,
                        content_digest: None,
                        collision_disambiguated: false,
                        outcome: ResourceDeliveryOutcome::SkippedCollision { colliding_path },
                    });
                    continue;
                }
            };

            let Some(physical_entry) = resource_entries.get(&entry_id) else {
                saw_non_complete_unit = true;
                let reason = "resource entry not found in artifact tree".to_owned();
                diagnostics.push(diagnostic(
                    "source_tree_missing_resource",
                    DiagnosticSeverity::Error,
                    reason.clone(),
                    Some(res_prov),
                ));
                resources.push(SourceTreeResource {
                    entry: entry_id,
                    relative_path: Some(resolved_rel),
                    bytes_written: 0,
                    content_digest: None,
                    collision_disambiguated: disambiguated,
                    outcome: ResourceDeliveryOutcome::FailedRead { reason },
                });
                continue;
            };

            let materialized = match snapshot.read_entry(physical_entry, budget) {
                Ok(entry) => entry,
                Err(error) => {
                    saw_non_complete_unit = true;
                    if is_stop_error(&error) {
                        halted = true;
                        merge_execution(&mut execution, &execution_for_error(&error, budget));
                        diagnostics.push(error_diagnostic(&error, Some(res_prov)));
                        resources.push(SourceTreeResource {
                            entry: entry_id,
                            relative_path: Some(resolved_rel),
                            bytes_written: 0,
                            content_digest: None,
                            collision_disambiguated: disambiguated,
                            outcome: ResourceDeliveryOutcome::Stopped,
                        });
                    } else {
                        let reason = error.to_string();
                        diagnostics.push(error_diagnostic(&error, Some(res_prov)));
                        resources.push(SourceTreeResource {
                            entry: entry_id,
                            relative_path: Some(resolved_rel),
                            bytes_written: 0,
                            content_digest: None,
                            collision_disambiguated: disambiguated,
                            outcome: ResourceDeliveryOutcome::FailedRead { reason },
                        });
                    }
                    continue;
                }
            };

            if let Err(error) = charge_output_bytes(budget, materialized.bytes.len()) {
                halted = true;
                saw_non_complete_unit = true;
                merge_execution(&mut execution, &execution_for_error(&error, budget));
                diagnostics.push(error_diagnostic(&error, Some(res_prov)));
                resources.push(SourceTreeResource {
                    entry: entry_id,
                    relative_path: Some(resolved_rel),
                    bytes_written: 0,
                    content_digest: None,
                    collision_disambiguated: disambiguated,
                    outcome: ResourceDeliveryOutcome::Stopped,
                });
                continue;
            }

            match write_new_file(output_dir, &resolved_rel, &materialized.bytes) {
                Ok(digest) => {
                    resources.push(SourceTreeResource {
                        entry: entry_id,
                        relative_path: Some(resolved_rel),
                        bytes_written: materialized.bytes.len() as u64,
                        content_digest: Some(digest),
                        collision_disambiguated: disambiguated,
                        outcome: ResourceDeliveryOutcome::Copied,
                    });
                }
                Err(reason) => {
                    halted = true;
                    saw_non_complete_unit = true;
                    diagnostics.push(diagnostic(
                        "source_tree_io_error",
                        DiagnosticSeverity::Error,
                        reason.clone(),
                        Some(res_prov),
                    ));
                    merge_execution(
                        &mut execution,
                        &ExecutionReport::Failed {
                            usage: budget.usage(),
                            reason: TerminationReason::Error {
                                code: "source_tree_io_error".to_owned(),
                            },
                        },
                    );
                    resources.push(SourceTreeResource {
                        entry: entry_id,
                        relative_path: Some(resolved_rel),
                        bytes_written: 0,
                        content_digest: None,
                        collision_disambiguated: disambiguated,
                        outcome: ResourceDeliveryOutcome::FailedIo { reason },
                    });
                }
            }
        }

        // Never publish `Complete` if any unit/resource was refused, unconfirmed, or failed.
        let final_usage = current_usage(budget, shared_ledger.as_ref());
        if saw_non_complete_unit && matches!(execution, ExecutionReport::Complete { .. }) {
            execution = ExecutionReport::Partial {
                usage: final_usage.clone(),
                reason: TerminationReason::Unsupported {
                    code: "source_tree_incomplete_delivery".to_owned(),
                },
            };
        }

        let execution = with_usage(execution, final_usage.clone());
        Ok(SourceTreeManifest {
            schema: SOURCE_TREE_MANIFEST_SCHEMA,
            delivery_kind: SourceTreeDeliveryKind::BrowseAuditTree,
            source_target: request.source_target,
            environment: request.environment.clone(),
            copy_resources: request.copy_resources,
            path_policy: request.path_policy,
            view,
            units,
            unconfirmed_classes,
            resources,
            limits,
            usage: final_usage,
            execution,
            diagnostics,
        })
    }
}

enum WaveTaskOutcome {
    Completed(Box<Result<OperationOutcome<ClassSourceReport>>>),
    SkippedAfterGlobalStop,
}

struct PreparedClassDelivery {
    offset: usize,
    item: ClassDeclarationItem,
    class_prov: Provenance,
    class_req: ClassSourceRequest,
}

fn current_usage(budget: &Budget, ledger: Option<&OperationLedger>) -> UsageSnapshot {
    ledger.map_or_else(|| budget.usage(), OperationLedger::usage)
}

fn execution_for_ledger_stop(
    budget: &Budget,
    shared_ledger: Option<&OperationLedger>,
) -> ExecutionReport {
    let usage = current_usage(budget, shared_ledger);
    match shared_ledger.and_then(OperationLedger::stop_reason) {
        Some(stop) => match stop.kind {
            BulkStopKind::Budget => match stop.dimension {
                Some(dimension) => ExecutionReport::Partial {
                    usage,
                    reason: TerminationReason::BudgetExceeded { dimension },
                },
                None => ExecutionReport::Cancelled { usage },
            },
            BulkStopKind::Cancelled | BulkStopKind::Sink => ExecutionReport::Cancelled { usage },
            BulkStopKind::Infrastructure => ExecutionReport::Failed {
                usage,
                reason: TerminationReason::Error {
                    code: "source_tree_worker_stopped".to_owned(),
                },
            },
        },
        None => ExecutionReport::Cancelled { usage },
    }
}

fn reconcile_stop_execution(
    raw: ExecutionReport,
    budget: &Budget,
    shared_ledger: Option<&OperationLedger>,
) -> ExecutionReport {
    if matches!(raw, ExecutionReport::Cancelled { .. })
        && let Some(stop) = shared_ledger.and_then(OperationLedger::stop_reason)
        && stop.kind == BulkStopKind::Budget
        && let Some(dimension) = stop.dimension
    {
        return ExecutionReport::Partial {
            usage: current_usage(budget, shared_ledger),
            reason: TerminationReason::BudgetExceeded { dimension },
        };
    }
    raw
}

fn ledger_stop_diagnostic(
    execution: &ExecutionReport,
    provenance: Option<Provenance>,
) -> Diagnostic {
    match execution {
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded { dimension },
            ..
        } => diagnostic(
            "budget_exceeded",
            DiagnosticSeverity::Error,
            format!("operation stopped after global budget exhaustion ({dimension:?})"),
            provenance,
        ),
        ExecutionReport::Cancelled { .. } => diagnostic(
            "cancelled",
            DiagnosticSeverity::Error,
            "operation cancelled".to_owned(),
            provenance,
        ),
        _ => diagnostic(
            "source_tree_worker_stopped",
            DiagnosticSeverity::Error,
            "operation stopped after global termination".to_owned(),
            provenance,
        ),
    }
}

fn reconciled_stop_diagnostic(
    reconciled: &ExecutionReport,
    error: &Error,
    provenance: Option<Provenance>,
) -> Diagnostic {
    if matches!(error, Error::Cancelled { .. })
        && matches!(
            reconciled,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded { .. },
                ..
            }
        )
    {
        return ledger_stop_diagnostic(reconciled, provenance);
    }
    error_diagnostic(error, provenance)
}

#[allow(clippy::too_many_arguments)]
fn commit_class_source_result(
    task: PreparedClassDelivery,
    resolved_rel: String,
    disambiguated: bool,
    class_result: Result<OperationOutcome<ClassSourceReport>>,
    style: crate::EmissionStyle,
    same_package_types: Option<&BTreeSet<String>>,
    output_dir: &Path,
    budget: &mut Budget,
    shared_ledger: Option<&OperationLedger>,
    halted: &mut bool,
    saw_non_complete_unit: &mut bool,
    execution: &mut ExecutionReport,
    diagnostics: &mut Vec<Diagnostic>,
    folded_into: &mut HashMap<PhysicalDefinitionId, (PhysicalDefinitionId, String)>,
) -> SourceTreeUnit {
    let PreparedClassDelivery {
        item, class_prov, ..
    } = task;
    let global_stopped = |ledger: Option<&OperationLedger>| -> bool {
        ledger.is_none_or(|l| l.stop_reason().is_some())
    };
    let report = match class_result {
        Ok(OperationOutcome::Performed(report)) => report,
        Ok(OperationOutcome::Incomplete(selection)) => {
            if global_stopped(shared_ledger) {
                *halted = true;
            }
            *saw_non_complete_unit = true;
            let reconciled = reconcile_stop_execution(selection.execution, budget, shared_ledger);
            merge_execution(execution, &reconciled);
            diagnostics.extend(selection.diagnostics);
            return unprocessed_unit(&item, SourceUnitOutcome::Stopped);
        }
        Ok(OperationOutcome::Ambiguous(_)) => {
            *saw_non_complete_unit = true;
            let reason =
                "definition-addressed class_source returned unexpected ambiguity".to_owned();
            diagnostics.push(diagnostic(
                "source_tree_ambiguous_definition",
                DiagnosticSeverity::Error,
                reason.clone(),
                Some(class_prov),
            ));
            return unprocessed_unit(&item, SourceUnitOutcome::FailedClassSource { reason });
        }
        Err(error) => {
            *saw_non_complete_unit = true;
            if is_stop_error(&error) {
                if global_stopped(shared_ledger) {
                    *halted = true;
                }
                let reconciled = reconcile_stop_execution(
                    execution_for_error(&error, budget),
                    budget,
                    shared_ledger,
                );
                merge_execution(execution, &reconciled);
                diagnostics.push(reconciled_stop_diagnostic(
                    &reconciled,
                    &error,
                    Some(class_prov),
                ));
                return unprocessed_unit(&item, SourceUnitOutcome::Stopped);
            }
            let reason = error.to_string();
            diagnostics.push(error_diagnostic(&error, Some(class_prov)));
            return unprocessed_unit(&item, SourceUnitOutcome::FailedClassSource { reason });
        }
    };

    let class_complete = matches!(report.execution, ExecutionReport::Complete { .. });
    if !class_complete {
        *saw_non_complete_unit = true;
        let reconciled = reconcile_stop_execution(report.execution.clone(), budget, shared_ledger);
        merge_execution(execution, &reconciled);
        if execution_halts_run(&reconciled) && global_stopped(shared_ledger) {
            *halted = true;
        }
    }
    diagnostics.extend(report.diagnostics.iter().cloned());

    let method_summary = summarize_methods(&report);
    let omitted_or_hidden_members = count_omitted_or_hidden_members(&report);
    let folded_definitions = collect_folded_definitions(&report);

    if report.text.is_empty() && !class_complete {
        return SourceTreeUnit {
            definition: item.definition,
            declared_class: item.declaration.this_class,
            name_binding: item.binding,
            relative_path: None,
            bytes_written: 0,
            text_digest: None,
            collision_disambiguated: disambiguated,
            folded_definitions,
            omitted_or_hidden_members,
            method_summary,
            class_execution: Some(report.execution),
            outcome: SourceUnitOutcome::Stopped,
        };
    }

    let rendered = match style {
        crate::EmissionStyle::Canonical => report.text,
        crate::EmissionStyle::Ergonomic => {
            crate::format_ergonomic_source_with_import_scope(&report.text, same_package_types)
        }
    };
    let bytes = rendered.as_bytes();
    if let Err(error) = charge_output_bytes(budget, bytes.len()) {
        *halted = true;
        *saw_non_complete_unit = true;
        let reconciled =
            reconcile_stop_execution(execution_for_error(&error, budget), budget, shared_ledger);
        merge_execution(execution, &reconciled);
        diagnostics.push(reconciled_stop_diagnostic(
            &reconciled,
            &error,
            Some(class_prov),
        ));
        return SourceTreeUnit {
            definition: item.definition,
            declared_class: item.declaration.this_class,
            name_binding: item.binding,
            relative_path: Some(resolved_rel),
            bytes_written: 0,
            text_digest: None,
            collision_disambiguated: disambiguated,
            folded_definitions,
            omitted_or_hidden_members,
            method_summary,
            class_execution: Some(report.execution),
            outcome: SourceUnitOutcome::Stopped,
        };
    }

    match write_new_file(output_dir, &resolved_rel, bytes) {
        Ok(digest) => {
            for folded in &folded_definitions {
                folded_into
                    .entry(folded.clone())
                    .or_insert_with(|| (item.definition.clone(), resolved_rel.clone()));
            }
            SourceTreeUnit {
                definition: item.definition,
                declared_class: item.declaration.this_class,
                name_binding: item.binding,
                relative_path: Some(resolved_rel),
                bytes_written: bytes.len() as u64,
                text_digest: Some(digest),
                collision_disambiguated: disambiguated,
                folded_definitions,
                omitted_or_hidden_members,
                method_summary,
                class_execution: Some(report.execution),
                outcome: SourceUnitOutcome::Written,
            }
        }
        Err(reason) => {
            *halted = true;
            *saw_non_complete_unit = true;
            diagnostics.push(diagnostic(
                "source_tree_io_error",
                DiagnosticSeverity::Error,
                reason.clone(),
                Some(class_prov),
            ));
            merge_execution(
                execution,
                &ExecutionReport::Failed {
                    usage: current_usage(budget, shared_ledger),
                    reason: TerminationReason::Error {
                        code: "source_tree_io_error".to_owned(),
                    },
                },
            );
            SourceTreeUnit {
                definition: item.definition,
                declared_class: item.declaration.this_class,
                name_binding: item.binding,
                relative_path: Some(resolved_rel),
                bytes_written: 0,
                text_digest: None,
                collision_disambiguated: disambiguated,
                folded_definitions,
                omitted_or_hidden_members,
                method_summary,
                class_execution: Some(report.execution),
                outcome: SourceUnitOutcome::FailedIo { reason },
            }
        }
    }
}

fn class_wave_key(item: &ClassDeclarationItem) -> (Vec<u64>, u8, u16, usize) {
    let (steps, variant_rank, variant_ver, dollar_depth, _) = class_delivery_order_key(item);
    (steps, variant_rank, variant_ver, dollar_depth)
}

fn class_delivery_order_key(item: &ClassDeclarationItem) -> (Vec<u64>, u8, u16, usize, u64) {
    let (steps, ordinal) = match &item.definition.location {
        PhysicalClassLocation::StandaloneRoot { .. } => (Vec::new(), 0),
        PhysicalClassLocation::ArchiveEntry { entry } => (
            entry
                .origin
                .steps
                .iter()
                .map(|step| step.via_ordinal)
                .collect(),
            entry.ordinal,
        ),
    };
    let (variant_rank, variant_ver) = match &item.definition.variant {
        PhysicalVariant::Base => (0u8, 0u16),
        PhysicalVariant::MultiRelease { version } => (1u8, *version),
        PhysicalVariant::Other { .. } => (2u8, 0u16),
    };
    let simple = item
        .declaration
        .this_class
        .raw()
        .0
        .rsplit(|b| *b == b'/')
        .next()
        .unwrap_or(&[]);
    let dollar_depth = simple.iter().filter(|&&b| b == b'$').count();
    (steps, variant_rank, variant_ver, dollar_depth, ordinal)
}

fn unprocessed_unit(item: &ClassDeclarationItem, outcome: SourceUnitOutcome) -> SourceTreeUnit {
    SourceTreeUnit {
        definition: item.definition.clone(),
        declared_class: item.declaration.this_class.clone(),
        name_binding: item.binding.clone(),
        relative_path: None,
        bytes_written: 0,
        text_digest: None,
        collision_disambiguated: false,
        folded_definitions: Vec::new(),
        omitted_or_hidden_members: 0,
        method_summary: SourceUnitMethodSummary::default(),
        class_execution: None,
        outcome,
    }
}

fn summarize_methods(report: &ClassSourceReport) -> SourceUnitMethodSummary {
    let mut summary = SourceUnitMethodSummary {
        total: report.methods.len() as u64,
        ..SourceUnitMethodSummary::default()
    };
    for method in &report.methods {
        match &method.outcome {
            ClassSourceOutcome::Recovered { report: body, .. } => match body.quality {
                Quality::Structured => summary.structured += 1,
                Quality::Conservative => summary.conservative += 1,
                Quality::Fallback => {
                    summary.fallback += 1;
                    summary.has_unrecovered_members = true;
                }
            },
            ClassSourceOutcome::NoBody => summary.no_body += 1,
            ClassSourceOutcome::Unspelled => {
                summary.unspelled += 1;
                summary.has_unrecovered_members = true;
            }
            ClassSourceOutcome::Refused { .. } => {
                summary.refused += 1;
                summary.has_unrecovered_members = true;
            }
        }
    }
    summary
}

fn count_omitted_or_hidden_members(report: &ClassSourceReport) -> u64 {
    let mut hidden = 0u64;
    for method in &report.methods {
        if method.markers.iter().any(|marker| {
            marker.contains("omitted")
                || marker.contains("bridge")
                || marker.contains("projected")
                || marker.contains("hidden")
        }) {
            hidden += 1;
        }
    }
    hidden
}

fn push_folded_enum_subclasses(
    folded: &mut Vec<PhysicalDefinitionId>,
    root_class: &PhysicalDefinitionId,
    report: &ClassSourceReport,
) {
    if let Some(enum_projection) = &report.projection_inputs.enum_projection {
        for subclass in &enum_projection.folded_subclasses {
            if subclass != root_class && !folded.contains(subclass) {
                folded.push(subclass.clone());
            }
        }
    }
}

fn push_folded_enum_switch_helpers(
    folded: &mut Vec<PhysicalDefinitionId>,
    root_class: &PhysicalDefinitionId,
    report: &ClassSourceReport,
) {
    for helper in &report.projection_inputs.folded_enum_switch_helpers {
        if helper != root_class && !folded.contains(helper) {
            folded.push(helper.clone());
        }
    }
}

fn push_folded_report_definitions(
    folded: &mut Vec<PhysicalDefinitionId>,
    root_class: &PhysicalDefinitionId,
    report: &ClassSourceReport,
) {
    push_folded_enum_subclasses(folded, root_class, report);
    push_folded_enum_switch_helpers(folded, root_class, report);
    match &report.member_family {
        ClassSourceMemberFamily::Prepared {
            child,
            projection: ClassSourceMemberProjection::Projected { .. },
            ..
        } => {
            if child.class != *root_class && !folded.contains(&child.class) {
                folded.push(child.class.clone());
            }
            push_folded_report_definitions(folded, root_class, child);
        }
        ClassSourceMemberFamily::PreparedPair {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } => {
            for member in members.iter() {
                if member.child.class != *root_class && !folded.contains(&member.child.class) {
                    folded.push(member.child.class.clone());
                }
                push_folded_report_definitions(folded, root_class, &member.child);
            }
        }
        ClassSourceMemberFamily::PreparedStatic {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        }
        | ClassSourceMemberFamily::PreparedFold {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } => {
            for member in members {
                if member.child.class != *root_class && !folded.contains(&member.child.class) {
                    folded.push(member.child.class.clone());
                }
                push_folded_report_definitions(folded, root_class, &member.child);
            }
        }
        _ => {}
    }
    if let ClassSourceNestedEnumFamily::Prepared {
        child,
        projection: ClassSourceNestedEnumProjection::Projected { derived, .. },
        ..
    } = &report.nested_enum_family
    {
        if child.class != *root_class && !folded.contains(&child.class) {
            folded.push(child.class.clone());
        }
        push_folded_report_definitions(folded, root_class, child);
        for projection in derived {
            for anchor in &projection.anchors {
                if let MemberFamilyPhysicalAnchor::ClassDefinition { definition } = anchor
                    && definition != root_class
                    && !folded.contains(definition)
                {
                    folded.push(definition.clone());
                }
            }
        }
    }
    if let ClassSourceNestedAnnotationFamily::Prepared {
        child,
        projection: ClassSourceNestedAnnotationProjection::Projected { .. },
        ..
    } = &report.nested_annotation_family
    {
        if child.class != *root_class && !folded.contains(&child.class) {
            folded.push(child.class.clone());
        }
        push_folded_report_definitions(folded, root_class, child);
    }
    if let ClassSourceAnonymousInterfaceProjection::Projected { derived } =
        &report.anonymous_interface_projection
    {
        for projection in derived {
            for anchor in &projection.anchors {
                if let MemberFamilyPhysicalAnchor::ClassDefinition { definition } = anchor
                    && definition != root_class
                    && !folded.contains(definition)
                {
                    folded.push(definition.clone());
                }
            }
        }
    }
}

fn collect_folded_definitions(report: &ClassSourceReport) -> Vec<PhysicalDefinitionId> {
    let mut folded = Vec::new();
    push_folded_report_definitions(&mut folded, &report.class, report);
    folded
}

fn derive_class_relative_path(
    definition: &PhysicalDefinitionId,
    declared_class: &JvmString,
) -> std::result::Result<String, String> {
    let raw = String::from_utf16(declared_class.utf16())
        .map_err(|_| "declared class name contains unpaired UTF-16 surrogate".to_owned())?;
    let mut segments = vec!["sources".to_owned()];
    append_origin_layer_segments(&mut segments, definition.location.entry());
    match &definition.variant {
        PhysicalVariant::Base => {}
        PhysicalVariant::MultiRelease { version } => {
            segments.push(format!("__mr_versions_{version}"));
        }
        PhysicalVariant::Other { label } => {
            validate_segment(label)?;
            segments.push(format!("__variant_{label}"));
        }
    }

    let class_segments: Vec<&str> = raw.split('/').collect();
    if class_segments.is_empty() {
        return Err("declared class name is empty".to_owned());
    }
    for (idx, seg) in class_segments.iter().enumerate() {
        validate_segment(seg)?;
        if idx + 1 == class_segments.len() {
            segments.push(format!("{seg}.java"));
        } else {
            segments.push((*seg).to_owned());
        }
    }
    Ok(segments.join("/"))
}

fn derive_resource_relative_path(entry: &PhysicalEntryId) -> std::result::Result<String, String> {
    let raw = std::str::from_utf8(&entry.raw_name.0)
        .map_err(|_| "resource entry name is not valid UTF-8".to_owned())?;
    if raw.is_empty() || raw.starts_with('/') || raw.ends_with('/') {
        return Err(format!("unsafe resource entry path `{raw}`"));
    }
    let mut segments = vec!["resources".to_owned()];
    append_origin_layer_segments(&mut segments, Some(entry));
    for seg in raw.split('/') {
        validate_segment(seg)?;
        segments.push(seg.to_owned());
    }
    Ok(segments.join("/"))
}

fn append_origin_layer_segments(segments: &mut Vec<String>, entry: Option<&PhysicalEntryId>) {
    let Some(entry) = entry else {
        return;
    };
    if entry.origin.steps.is_empty() {
        return;
    }
    segments.push("__nested".to_owned());
    for step in &entry.origin.steps {
        let label = sanitize_step_label(&step.via_raw_name.0, step.via_ordinal);
        segments.push(label);
    }
}

fn sanitize_step_label(raw_name: &[u8], ordinal: u64) -> String {
    let mut cleaned = String::new();
    for &b in raw_name {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') {
            cleaned.push(b as char);
        } else {
            cleaned.push('_');
        }
    }
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        format!("nested_{ordinal}")
    } else {
        format!("{ordinal}_{trimmed}")
    }
}

fn validate_segment(seg: &str) -> std::result::Result<(), String> {
    if seg.is_empty() || seg == "." || seg == ".." {
        return Err(format!("unsafe path segment `{seg}`"));
    }
    if seg
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || matches!(b, b'/' | b'\\' | b':' | b'\0'))
    {
        return Err(format!("forbidden character in path segment `{seg}`"));
    }
    Ok(())
}

fn claim_output_path(
    canonical: &str,
    definition: &PhysicalDefinitionId,
    policy: SourceTreePathPolicy,
    claimed: &mut BTreeSet<String>,
) -> std::result::Result<(String, bool), String> {
    if claimed.insert(canonical.to_owned()) {
        return Ok((canonical.to_owned(), false));
    }
    match policy {
        SourceTreePathPolicy::RefuseCollision => Err(canonical.to_owned()),
        SourceTreePathPolicy::DisambiguatePhysical => {
            let ordinal = definition.location.entry().map_or(0, |e| e.ordinal);
            let rest = canonical.strip_prefix("sources/").unwrap_or(canonical);
            let mut attempt = 0u64;
            loop {
                let candidate = if attempt == 0 {
                    format!("sources/__duplicate_{ordinal}/{rest}")
                } else {
                    format!("sources/__duplicate_{ordinal}_{attempt}/{rest}")
                };
                if claimed.insert(candidate.clone()) {
                    return Ok((candidate, true));
                }
                attempt += 1;
            }
        }
    }
}

fn claim_resource_path(
    canonical: &str,
    ordinal: u64,
    policy: SourceTreePathPolicy,
    claimed: &mut BTreeSet<String>,
) -> std::result::Result<(String, bool), String> {
    if claimed.insert(canonical.to_owned()) {
        return Ok((canonical.to_owned(), false));
    }
    match policy {
        SourceTreePathPolicy::RefuseCollision => Err(canonical.to_owned()),
        SourceTreePathPolicy::DisambiguatePhysical => {
            let rest = canonical.strip_prefix("resources/").unwrap_or(canonical);
            let mut attempt = 0u64;
            loop {
                let candidate = if attempt == 0 {
                    format!("resources/__duplicate_{ordinal}/{rest}")
                } else {
                    format!("resources/__duplicate_{ordinal}_{attempt}/{rest}")
                };
                if claimed.insert(candidate.clone()) {
                    return Ok((candidate, true));
                }
                attempt += 1;
            }
        }
    }
}

fn write_new_file(
    output_dir: &Path,
    relative_path: &str,
    bytes: &[u8],
) -> std::result::Result<Digest, String> {
    let mut full_path = PathBuf::from(output_dir);
    for seg in relative_path.split('/') {
        validate_segment(seg)?;
        full_path.push(seg);
    }
    if let Some(parent) = full_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("create parent `{}`: {err}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&full_path)
        .map_err(|err| format!("create `{}`: {err}", full_path.display()))?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = fs::remove_file(&full_path);
        return Err(format!("write/flush `{}`: {err}", full_path.display()));
    }
    Ok(Digest::of_bytes(bytes))
}

fn charge_output_bytes(budget: &mut Budget, len: usize) -> Result<()> {
    budget.poll()?;
    if len > 0 {
        budget.charge(
            CountedBudgetDimension::OutputBytes,
            u64::try_from(len).unwrap_or(u64::MAX),
        )?;
    }
    Ok(())
}

fn is_stop_error(error: &Error) -> bool {
    matches!(
        error,
        Error::Cancelled { .. } | Error::BudgetExceeded { .. }
    )
}

fn execution_stopped(execution: &ExecutionReport) -> bool {
    !matches!(execution, ExecutionReport::Complete { .. })
}

fn execution_halts_run(execution: &ExecutionReport) -> bool {
    matches!(
        execution,
        ExecutionReport::Cancelled { .. }
            | ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded { .. },
                ..
            }
    )
}

fn execution_for_error(error: &Error, budget: &Budget) -> ExecutionReport {
    let usage = budget.usage();
    match error {
        Error::Cancelled { .. } => ExecutionReport::Cancelled { usage },
        Error::BudgetExceeded { dimension, .. } => ExecutionReport::Partial {
            usage,
            reason: TerminationReason::BudgetExceeded {
                dimension: *dimension,
            },
        },
        Error::Unsupported { code, .. } => ExecutionReport::Partial {
            usage,
            reason: TerminationReason::Unsupported { code: code.clone() },
        },
        Error::InvalidInput { code, .. } => ExecutionReport::Failed {
            usage,
            reason: TerminationReason::Error { code: code.clone() },
        },
        Error::Io { operation, .. } => ExecutionReport::Failed {
            usage,
            reason: TerminationReason::Error {
                code: format!("io_{operation}"),
            },
        },
    }
}

fn merge_execution(target: &mut ExecutionReport, next: &ExecutionReport) {
    if matches!(target, ExecutionReport::Complete { .. })
        && !matches!(next, ExecutionReport::Complete { .. })
    {
        *target = next.clone();
    }
}

fn with_usage(execution: ExecutionReport, usage: UsageSnapshot) -> ExecutionReport {
    match execution {
        ExecutionReport::Complete { .. } => ExecutionReport::Complete { usage },
        ExecutionReport::Partial { reason, .. } => ExecutionReport::Partial { usage, reason },
        ExecutionReport::Cancelled { .. } => ExecutionReport::Cancelled { usage },
        ExecutionReport::Failed { reason, .. } => ExecutionReport::Failed { usage, reason },
    }
}

fn class_provenance(definition: &PhysicalDefinitionId) -> Provenance {
    Provenance {
        location: Location::ClassOffset {
            definition: definition.clone(),
            offset: 0,
        },
    }
}

fn entry_provenance(entry: &PhysicalEntryId) -> Provenance {
    Provenance {
        location: Location::Entry {
            id: entry.clone(),
            span: ByteSpan::new(0, 0),
        },
    }
}

fn diagnostic(
    code: &str,
    severity: DiagnosticSeverity,
    message: String,
    provenance: Option<Provenance>,
) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        severity,
        message,
        provenance,
    }
}

fn error_diagnostic(error: &Error, provenance: Option<Provenance>) -> Diagnostic {
    let code = match error {
        Error::Cancelled { .. } => "cancelled".to_owned(),
        Error::BudgetExceeded { .. } => "budget_exceeded".to_owned(),
        Error::Unsupported { code, .. } | Error::InvalidInput { code, .. } => code.clone(),
        Error::Io { operation, .. } => format!("io_{operation}"),
    };
    Diagnostic {
        code,
        severity: DiagnosticSeverity::Error,
        message: error.to_string(),
        provenance,
    }
}
