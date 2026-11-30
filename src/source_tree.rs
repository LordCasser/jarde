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
use jarde_reader::artifact::{ArtifactKind, ArtifactSnapshot, PhysicalEntry};
use jarde_reader::budget::{Budget, CountedBudgetDimension, Limits, UsageSnapshot};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ByteSpan, Diagnostic, DiagnosticSeverity, Digest, ExecutionReport, JvmString, Location,
    PhysicalClassLocation, PhysicalDefinitionId, PhysicalEntryId, PhysicalVariant, Provenance,
    TerminationReason,
};
use jarde_reader::view::PhysicalView;
use serde::{Deserialize, Serialize};

use crate::class_source::{
    ClassSourceAnonymousInterfaceProjection, ClassSourceMemberFamily, ClassSourceMemberProjection,
    ClassSourceNestedAnnotationFamily, ClassSourceNestedAnnotationProjection,
    ClassSourceNestedEnumFamily, ClassSourceNestedEnumProjection, ClassSourceOutcome,
    ClassSourceReport, ClassSourceRequest, MemberFamilyPhysicalAnchor,
};
use crate::facade::{
    ClassDeclarationItem, ClassNameBinding, ClassRef, Engine, EnvironmentRequest, OperationOutcome,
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

        // 1. Enumerate physical class declarations and non-class resources in the requested scope.
        let declarations =
            self.list_class_declarations(snapshot, &request.environment.scope, budget)?;
        merge_execution(&mut execution, &declarations.execution);
        diagnostics.extend(declarations.diagnostics.iter().cloned());
        let unconfirmed_classes = declarations.unconfirmed;

        let candidate_listing =
            self.list_class_candidates(snapshot, &request.environment.scope, budget)?;
        merge_execution(&mut execution, &candidate_listing.execution);
        diagnostics.extend(candidate_listing.diagnostics.iter().cloned());
        let resource_ids: Vec<PhysicalEntryId> = candidate_listing.resources().cloned().collect();

        // When resource copying is requested for an archive snapshot, collect exact `PhysicalEntry`
        // records via `enumerate_artifact_tree` so `snapshot.read_entry` can verify and read them.
        let mut resource_entries: HashMap<PhysicalEntryId, PhysicalEntry> = HashMap::new();
        if request.copy_resources
            && !resource_ids.is_empty()
            && snapshot.kind() != ArtifactKind::StandaloneClass
            && !execution_stopped(&execution)
        {
            match self.enumerate_artifact_tree(snapshot, budget) {
                Ok(tree) => {
                    merge_execution(&mut execution, &tree.execution);
                    diagnostics.extend(tree.diagnostics.iter().cloned());
                    for container in tree.containers {
                        for entry in container.entries {
                            resource_entries.insert(entry.id.clone(), entry);
                        }
                    }
                }
                Err(error) => {
                    merge_execution(&mut execution, &execution_for_error(&error, budget));
                    diagnostics.push(error_diagnostic(&error, None));
                }
            }
        }

        // Order class declarations deterministically so outer classes precede `$` nested classes
        // within the same container and physical variant.
        let mut ordered_classes = declarations.items;
        ordered_classes.sort_by_key(class_delivery_order_key);

        let mut claimed_paths: BTreeSet<String> = BTreeSet::new();
        let mut folded_into: HashMap<PhysicalDefinitionId, (PhysicalDefinitionId, String)> =
            HashMap::new();
        let mut units = Vec::with_capacity(ordered_classes.len());
        let mut halted = execution_stopped(&execution);
        let mut saw_non_complete_unit = !unconfirmed_classes.is_empty();

        // 2. Recover and deliver each physical class unit.
        for item in ordered_classes {
            let class_prov = class_provenance(&item.definition);
            if halted {
                saw_non_complete_unit = true;
                units.push(unprocessed_unit(&item, SourceUnitOutcome::Unprocessed));
                continue;
            }
            if let Err(error) = budget.poll() {
                halted = true;
                saw_non_complete_unit = true;
                merge_execution(&mut execution, &execution_for_error(&error, budget));
                diagnostics.push(error_diagnostic(&error, Some(class_prov)));
                units.push(unprocessed_unit(&item, SourceUnitOutcome::Stopped));
                continue;
            }

            if let Some((owner, owner_path)) = folded_into.get(&item.definition).cloned() {
                units.push(SourceTreeUnit {
                    definition: item.definition,
                    declared_class: item.declaration.this_class,
                    name_binding: item.binding,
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

            // Validate and derive target relative path before doing recovery work so unsafe paths
            // fail fast without touching disk.
            let canonical_rel =
                match derive_class_relative_path(&item.definition, &item.declaration.this_class) {
                    Ok(path) => path,
                    Err(reason) => {
                        saw_non_complete_unit = true;
                        diagnostics.push(diagnostic(
                            "source_tree_unsafe_path",
                            DiagnosticSeverity::Error,
                            reason.clone(),
                            Some(class_prov),
                        ));
                        units.push(unprocessed_unit(
                            &item,
                            SourceUnitOutcome::RefusedPath { reason },
                        ));
                        continue;
                    }
                };

            let (resolved_rel, disambiguated) = match claim_output_path(
                &canonical_rel,
                &item.definition,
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
                        Some(class_prov),
                    ));
                    units.push(unprocessed_unit(
                        &item,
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
                    Some(class_prov.clone()),
                ));
            }

            let class_req = ClassSourceRequest {
                source_target: request.source_target,
                class: ClassRef::Definition {
                    definition: item.definition.clone(),
                },
                environment: request.environment.clone(),
            };
            let report = match self.class_source(content, &class_req, budget) {
                Ok(OperationOutcome::Performed(report)) => report,
                Ok(OperationOutcome::Incomplete(selection)) => {
                    halted = true;
                    saw_non_complete_unit = true;
                    merge_execution(&mut execution, &selection.execution);
                    diagnostics.extend(selection.diagnostics);
                    units.push(unprocessed_unit(&item, SourceUnitOutcome::Stopped));
                    continue;
                }
                Ok(OperationOutcome::Ambiguous(_)) => {
                    saw_non_complete_unit = true;
                    let reason = "definition-addressed class_source returned unexpected ambiguity"
                        .to_owned();
                    diagnostics.push(diagnostic(
                        "source_tree_ambiguous_definition",
                        DiagnosticSeverity::Error,
                        reason.clone(),
                        Some(class_prov),
                    ));
                    units.push(unprocessed_unit(
                        &item,
                        SourceUnitOutcome::FailedClassSource { reason },
                    ));
                    continue;
                }
                Err(error) => {
                    saw_non_complete_unit = true;
                    if is_stop_error(&error) {
                        halted = true;
                        merge_execution(&mut execution, &execution_for_error(&error, budget));
                        diagnostics.push(error_diagnostic(&error, Some(class_prov)));
                        units.push(unprocessed_unit(&item, SourceUnitOutcome::Stopped));
                    } else {
                        let reason = error.to_string();
                        diagnostics.push(error_diagnostic(&error, Some(class_prov)));
                        units.push(unprocessed_unit(
                            &item,
                            SourceUnitOutcome::FailedClassSource { reason },
                        ));
                    }
                    continue;
                }
            };

            let class_complete = matches!(report.execution, ExecutionReport::Complete { .. });
            if !class_complete {
                saw_non_complete_unit = true;
                merge_execution(&mut execution, &report.execution);
                if execution_halts_run(&report.execution) {
                    halted = true;
                }
            }
            diagnostics.extend(report.diagnostics.iter().cloned());

            let method_summary = summarize_methods(&report);
            let omitted_or_hidden_members = count_omitted_or_hidden_members(&report);
            let folded_definitions = collect_folded_definitions(&report);

            if report.text.is_empty() && !class_complete {
                units.push(SourceTreeUnit {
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
                });
                continue;
            }

            let bytes = report.text.as_bytes();
            if let Err(error) = charge_output_bytes(budget, bytes.len()) {
                halted = true;
                saw_non_complete_unit = true;
                merge_execution(&mut execution, &execution_for_error(&error, budget));
                diagnostics.push(error_diagnostic(&error, Some(class_prov)));
                units.push(SourceTreeUnit {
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
                });
                continue;
            }

            match write_new_file(output_dir, &resolved_rel, bytes) {
                Ok(digest) => {
                    for folded in &folded_definitions {
                        folded_into
                            .entry(folded.clone())
                            .or_insert_with(|| (item.definition.clone(), resolved_rel.clone()));
                    }
                    units.push(SourceTreeUnit {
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
                    });
                }
                Err(reason) => {
                    halted = true;
                    saw_non_complete_unit = true;
                    diagnostics.push(diagnostic(
                        "source_tree_io_error",
                        DiagnosticSeverity::Error,
                        reason.clone(),
                        Some(class_prov),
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
                    units.push(SourceTreeUnit {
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
                    });
                }
            }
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
        if saw_non_complete_unit && matches!(execution, ExecutionReport::Complete { .. }) {
            execution = ExecutionReport::Partial {
                usage: budget.usage(),
                reason: TerminationReason::Unsupported {
                    code: "source_tree_incomplete_delivery".to_owned(),
                },
            };
        }

        let final_usage = budget.usage();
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

fn class_delivery_order_key(item: &ClassDeclarationItem) -> (Vec<u64>, u8, u16, bool, u64) {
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
    let is_nested_dollar = simple.contains(&b'$');
    (steps, variant_rank, variant_ver, is_nested_dollar, ordinal)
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

fn collect_folded_definitions(report: &ClassSourceReport) -> Vec<PhysicalDefinitionId> {
    let mut folded = Vec::new();
    match &report.member_family {
        ClassSourceMemberFamily::Prepared {
            child,
            projection: ClassSourceMemberProjection::Projected { .. },
            ..
        } => folded.push(child.class.clone()),
        ClassSourceMemberFamily::PreparedPair {
            members,
            projection: ClassSourceMemberProjection::Projected { .. },
        } => {
            for member in members {
                folded.push(member.child.class.clone());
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
                folded.push(member.child.class.clone());
            }
        }
        _ => {}
    }
    if let ClassSourceNestedEnumFamily::Prepared {
        child,
        projection: ClassSourceNestedEnumProjection::Projected { .. },
        ..
    } = &report.nested_enum_family
    {
        folded.push(child.class.clone());
    }
    if let ClassSourceNestedAnnotationFamily::Prepared {
        child,
        projection: ClassSourceNestedAnnotationProjection::Projected { .. },
        ..
    } = &report.nested_annotation_family
    {
        folded.push(child.class.clone());
    }
    if let ClassSourceAnonymousInterfaceProjection::Projected { derived } =
        &report.anonymous_interface_projection
    {
        for projection in derived {
            for anchor in &projection.anchors {
                if let MemberFamilyPhysicalAnchor::ClassDefinition { definition } = anchor
                    && definition != &report.class
                    && !folded.contains(definition)
                {
                    folded.push(definition.clone());
                }
            }
        }
    }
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
