//! Class-level modification plan committer, ledger wrappers, and class-source report finalizer.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut, Range};

use jarde_reader::accounting::with_usage;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::error::Error;
use jarde_reader::model::{
    Diagnostic, DiagnosticSeverity, ExecutionReport, PhysicalDefinitionId, PhysicalMemberId,
    PhysicalMethodId, Provenance, TerminationReason,
};

use crate::class_unit::plan::{
    CandidatePlan, ClassModificationPlan, CommitFailure, CommittedCandidate, CompositionContract,
    Conflict, Declaration, Edit, EffectKind, EffectRequirement, HiddenRendering, LocalSourceEdit,
    OriginSeed, PairedSpan, Placement, ProjectionKind, RelatedUses, Slot, UseDisposition, UseScope,
    UseSite,
};
use crate::class_unit::source_model::{
    ClassSourceEnumProjectionTexts, ClassSourceField, ClassSourceInitializerProof,
    ClassSourceMethod, ClassSourceOutcome, ClassSourceReport, MemberFamilyDerivedKind,
    MemberFamilyDerivedProjection, MemberFamilyPhysicalAnchor, replayed_method_declaration_ranges,
};
use crate::class_unit::{
    ClassSourceMap, definition_provenance, merge_execution, source_stop_code, stop_diagnostic,
    stop_execution,
};
use crate::evidence::{EvidenceState, RecoveryEvidenceKind, RecoveryEvidenceRequest};
use crate::report::{ClassSourceEnumSwitchFieldUse, RecoveryContent};
use crate::source_map::{ClassSourceMapGap, ClassSourceMapGapKind, ClassSourceMapState};

/// The first-pass commit boundaries that an observer can intercept with a competing claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstPassBoundary {
    GenericCallComponent,
    EnumSwitch,
    ArrayConstructorHelper,
    LambdaCompanion,
    Bridge,
    StaticInitializer,
    InstanceArrayInitializer,
    EnumConstants,
    AssertStatement,
    DeclaredGenericTypes,
    PackageInfo,
    RecordDeclaration,
    SealedDeclaration,
}

/// Optional observer hooks invoked at first-pass, post-assembly, and root-plan completion seams.
///
/// Default implementations are no-ops so production builds carry zero test globals inside
/// `jarde-java`.
pub trait PlanCommitObserver {
    fn before_first_pass(
        &mut self,
        _boundary: FirstPassBoundary,
        _definition: &PhysicalDefinitionId,
        _plan: &mut ClassModificationPlan,
        _candidate: &CandidatePlan<()>,
    ) {
    }

    fn before_post_assembly(
        &mut self,
        _channel: ProjectionKind,
        _plan: &mut ClassModificationPlan,
        _candidate: &CandidatePlan<()>,
    ) {
    }

    fn on_record_root_plan(&mut self, _plan: ClassModificationPlan) {}

    fn on_integer_constant_group_boundary(
        &mut self,
        _report: &ClassSourceReport,
        _budget: &mut Budget,
    ) {
    }
}

/// Default no-op [`PlanCommitObserver`].
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPlanCommitObserver;

impl PlanCommitObserver for NoopPlanCommitObserver {}

/// One array or lambda group held until the late revalidation point. The staged vectors stay
/// populated so later channels see the same texts; validation either commits the candidate or
/// drops the whole group.
pub(crate) struct FirstPassHelperDraft {
    pub(crate) boundary: FirstPassBoundary,
    pub(crate) helper_indices: Vec<u64>,
    pub(crate) _member_indices: Vec<u64>,
    pub(crate) candidate: CandidatePlan<()>,
}

/// Request-local wrapper around [`ClassModificationPlan`] during first-pass preparation so
/// rejected candidates record their [`Conflict`] without blocking independent sibling passes;
/// the preparation boundary then flushes diagnostics and marks `Partial` (`independent_commit_kept`)
/// when earlier commits survived.
pub struct FirstPassLedger {
    pub plan: ClassModificationPlan,
    pub conflicts: Vec<Conflict>,
}

impl FirstPassLedger {
    pub fn new() -> Self {
        Self {
            plan: ClassModificationPlan::new(),
            conflicts: Vec::new(),
        }
    }

    pub fn into_parts(self) -> (ClassModificationPlan, Vec<Conflict>) {
        (self.plan, self.conflicts)
    }
}

impl Default for FirstPassLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for FirstPassLedger {
    type Target = ClassModificationPlan;

    fn deref(&self) -> &ClassModificationPlan {
        &self.plan
    }
}

impl DerefMut for FirstPassLedger {
    fn deref_mut(&mut self) -> &mut ClassModificationPlan {
        &mut self.plan
    }
}

/// The root ledger held across post-assembly commits and passed to
/// [`PlanCommitObserver::on_record_root_plan`] when the class-source run finishes.
pub struct RootClassPlan {
    pub plan: ClassModificationPlan,
}

impl RootClassPlan {
    pub fn new(plan: ClassModificationPlan) -> Self {
        Self { plan }
    }

    pub fn into_plan(self) -> ClassModificationPlan {
        self.plan
    }
}

impl Deref for RootClassPlan {
    type Target = ClassModificationPlan;

    fn deref(&self) -> &ClassModificationPlan {
        &self.plan
    }
}

impl DerefMut for RootClassPlan {
    fn deref_mut(&mut self) -> &mut ClassModificationPlan {
        &mut self.plan
    }
}

pub fn commit_first_pass<O: PlanCommitObserver + ?Sized>(
    ledger: &mut FirstPassLedger,
    boundary: FirstPassBoundary,
    definition: &PhysicalDefinitionId,
    candidate: CandidatePlan<()>,
    observer: &mut O,
) -> bool {
    observer.before_first_pass(boundary, definition, &mut ledger.plan, &candidate);
    match ledger.plan.commit(candidate) {
        Ok(_) => true,
        Err(conflict) => {
            ledger.conflicts.push(conflict);
            false
        }
    }
}

pub fn bind_report_class_map(report: &mut ClassSourceReport, plan: &ClassModificationPlan) {
    let records = plan
        .live_derived()
        .iter()
        .map(|(_, projection)| projection.clone())
        .collect();
    let metadata = plan.live_metadata().to_vec();
    report.class_map = ClassSourceMap::bind_full(
        &report.text,
        report.class_map.state().clone(),
        records,
        metadata,
        Vec::new(),
    )
    .unwrap_or_else(|| ClassSourceMap::bind(&report.text, Vec::new()).unwrap_or_default());
}

pub fn collect_class_source_map_gaps(
    report: &ClassSourceReport,
    record_regenerated: &[u64],
) -> (Vec<ClassSourceMapGap>, Option<String>) {
    let mut gaps = Vec::new();
    let mut incomplete_reason: Option<String> = None;

    if let Some(decl) = &report.declaration {
        if let Some(stop) = &decl.item.member_table {
            gaps.push(ClassSourceMapGap {
                kind: ClassSourceMapGapKind::MemberTableTruncated,
                range: None,
                anchor: Some(MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: report.class.clone(),
                }),
                reason: format!(
                    "member table stopped at {:?}[{}] ({})",
                    stop.phase, stop.index, stop.code
                ),
            });
            incomplete_reason.get_or_insert_with(|| stop.code.clone());
        } else if report
            .coverage
            .artifact_structural
            .skipped
            .iter()
            .any(|range| range.label == "class_source_bodies")
        {
            let reason = source_stop_code(&report.execution)
                .unwrap_or_else(|| "member_walk_truncated".to_owned());
            gaps.push(ClassSourceMapGap {
                kind: ClassSourceMapGapKind::MemberTableTruncated,
                range: None,
                anchor: Some(MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: report.class.clone(),
                }),
                reason: format!(
                    "member walk stopped before covering all declared bodies ({reason})"
                ),
            });
            incomplete_reason.get_or_insert(reason);
        }
    }

    for field in &report.fields {
        if field.declaration.is_none() {
            gaps.push(ClassSourceMapGap {
                kind: ClassSourceMapGapKind::UnspelledDeclaration,
                range: None,
                anchor: Some(MemberFamilyPhysicalAnchor::Field {
                    field: field.item.identity.clone(),
                    index: field.item.index,
                }),
                reason: "field descriptor could not be spelled as a Java declaration".to_owned(),
            });
        }
    }

    for method in &report.methods {
        // A method a committed record header regenerates has no source of its own to be a gap in.
        if record_regenerated.contains(&method.item.index) {
            continue;
        }
        let anchor = Some(MemberFamilyPhysicalAnchor::MethodSignature {
            method: method.item.identity.clone(),
        });
        match &method.outcome {
            ClassSourceOutcome::NoBody => {}
            ClassSourceOutcome::Unspelled => {
                gaps.push(ClassSourceMapGap {
                    kind: ClassSourceMapGapKind::UnspelledDeclaration,
                    range: None,
                    anchor,
                    reason: "method descriptor could not be spelled as a Java declaration"
                        .to_owned(),
                });
            }
            ClassSourceOutcome::Refused { execution, .. } => {
                let code =
                    source_stop_code(execution).unwrap_or_else(|| "method_refused".to_owned());
                gaps.push(ClassSourceMapGap {
                    kind: ClassSourceMapGapKind::MethodNotProduced,
                    range: None,
                    anchor,
                    reason: format!("method body recovery refused ({code})"),
                });
                incomplete_reason.get_or_insert(code);
            }
            ClassSourceOutcome::Recovered {
                report: method_report,
                ..
            } => {
                if method_report.content == RecoveryContent::NotProduced {
                    let code = source_stop_code(&method_report.execution)
                        .unwrap_or_else(|| "method_not_produced".to_owned());
                    gaps.push(ClassSourceMapGap {
                        kind: ClassSourceMapGapKind::MethodNotProduced,
                        range: None,
                        anchor: anchor.clone(),
                        reason: format!("method body not produced ({code})"),
                    });
                    incomplete_reason.get_or_insert(code);
                } else {
                    if !method_report.fallbacks.is_empty() {
                        gaps.push(ClassSourceMapGap {
                            kind: ClassSourceMapGapKind::MethodFallback,
                            range: None,
                            anchor: anchor.clone(),
                            reason: format!(
                                "method body retains {} fallback region(s)",
                                method_report.fallbacks.len()
                            ),
                        });
                    }
                    if let Some(cat) = method_report.evidence.categories().iter().find(|cat| {
                        cat.kind == RecoveryEvidenceKind::SourceMap
                            && matches!(
                                cat.state,
                                EvidenceState::Partial { .. } | EvidenceState::NotPerformed
                            )
                    }) {
                        let reason = format!("method source map stopped ({:?})", cat.state);
                        gaps.push(ClassSourceMapGap {
                            kind: ClassSourceMapGapKind::MethodSourceMapStopped,
                            range: None,
                            anchor,
                            reason: reason.clone(),
                        });
                        incomplete_reason.get_or_insert(reason);
                    } else if method_report.content == RecoveryContent::ContainsStatements
                        && !method_report.text.is_empty()
                        && let Some(projected) = report
                            .projection_inputs
                            .member_texts
                            .iter()
                            .find(|entry| entry.member == method.item.index)
                        && let Some(gap) = report.class_map.projected_method_body_gap(
                            &report.text,
                            &method.item.identity,
                            &projected.text,
                        )
                    {
                        gaps.push(gap);
                        incomplete_reason
                            .get_or_insert_with(|| "projected_method_body_unmapped".to_owned());
                    }
                }
            }
        }
    }

    (gaps, incomplete_reason)
}

pub fn finish_class_source_report(
    mut report: ClassSourceReport,
    evidence: &RecoveryEvidenceRequest,
    record_regenerated: &[u64],
    budget: &mut Budget,
) -> ClassSourceReport {
    if !evidence.requests(RecoveryEvidenceKind::SourceMap) {
        let essential: Vec<_> = report
            .class_map
            .records()
            .iter()
            .filter(|record| record.kind != MemberFamilyDerivedKind::MethodBodyOrigin)
            .cloned()
            .collect();
        report.class_map = ClassSourceMap::bind(&report.text, essential)
            .unwrap_or_else(|| ClassSourceMap::bind(&report.text, Vec::new()).unwrap_or_default());
    } else if report.text.is_empty()
        || !matches!(report.execution, ExecutionReport::Complete { .. })
    {
        let reason = source_stop_code(&report.execution)
            .unwrap_or_else(|| "class_text_not_produced".to_owned());
        let essential: Vec<_> = report
            .class_map
            .records()
            .iter()
            .filter(|record| record.kind != MemberFamilyDerivedKind::MethodBodyOrigin)
            .cloned()
            .collect();
        let omitted_records = report
            .class_map
            .records()
            .len()
            .saturating_sub(essential.len())
            .saturating_add(report.class_map.metadata().len()) as u64;
        let (gaps, _) = collect_class_source_map_gaps(&report, record_regenerated);
        report.class_map = ClassSourceMap::bind_full(
            &report.text,
            ClassSourceMapState::Partial {
                reason,
                omitted_records,
            },
            if report.text.is_empty() {
                Vec::new()
            } else {
                essential
            },
            Vec::new(),
            if report.text.is_empty() {
                Vec::new()
            } else {
                gaps
            },
        )
        .unwrap_or_default();
    } else {
        let mut essential = Vec::new();
        let mut optional = Vec::new();
        for record in report.class_map.records() {
            if record.kind == MemberFamilyDerivedKind::MethodBodyOrigin {
                optional.push(record.clone());
            } else {
                essential.push(record.clone());
            }
        }
        let metadata = report.class_map.metadata().to_vec();
        let (gaps, base_incomplete_reason) =
            collect_class_source_map_gaps(&report, record_regenerated);
        let materialized = ClassSourceMap::materialize_with_budget(
            &report.text,
            essential,
            optional,
            metadata,
            gaps,
            base_incomplete_reason,
            budget,
        );
        report.class_map = materialized.map;
        if let Some(error) = materialized.stopped {
            merge_execution(&mut report.execution, stop_execution(&error, budget));
            report.diagnostics.push(stop_diagnostic(
                &error,
                Some(definition_provenance(&report.class)),
            ));
        }
    }
    report.usage = budget.usage();
    report.execution = with_usage(report.execution, budget.usage());
    report
}

#[allow(clippy::result_large_err)]
pub fn commit_post<O: PlanCommitObserver + ?Sized>(
    plan: &mut ClassModificationPlan,
    candidate: CandidatePlan<()>,
    observer: &mut O,
) -> std::result::Result<CommittedCandidate<()>, Conflict> {
    observer.before_post_assembly(candidate.channel, plan, &candidate);
    plan.commit(candidate)
}

pub fn projection_conflict_reason(conflict: &Conflict) -> String {
    format!("projection refused by the class modification plan: {conflict:?}")
}

/// Record a post-assembly `ClassModificationPlan` refusal consistently: publish a warning
/// diagnostic naming the conflict, and when earlier independent commits stayed on a still-complete
/// class, mark the execution `Partial` (`independent_commit_kept`) per D7 / 6.6.
pub fn record_post_commit_conflict(
    plan: &ClassModificationPlan,
    report: &mut ClassSourceReport,
    conflict: &Conflict,
    budget: &Budget,
) {
    report.diagnostics.push(Diagnostic {
        code: "class_projection_conflict".to_owned(),
        severity: DiagnosticSeverity::Warning,
        message: projection_conflict_reason(conflict),
        provenance: Some(definition_provenance(&report.class)),
    });
    if !plan.committed().is_empty() && matches!(report.execution, ExecutionReport::Complete { .. })
    {
        report.execution = ExecutionReport::Partial {
            reason: TerminationReason::Unsupported {
                code: "independent_commit_kept".to_owned(),
            },
            usage: budget.usage(),
        };
    }
}

pub fn derived_origin_seeds<'a>(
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

pub fn child_hidden(plan: &ClassModificationPlan, child: &PhysicalDefinitionId) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt.hidden_targets.iter().any(
            |(target, _)| matches!(target, Declaration::Child(definition) if definition == child),
        )
    })
}

pub fn method_table_index(report: &ClassSourceReport, method: &PhysicalMethodId) -> u64 {
    report
        .methods
        .iter()
        .find(|item| item.item.identity == *method)
        .map(|item| item.item.index)
        .unwrap_or(0)
}

/// Hides a capture field or a bridge the projected text actually omitted, and only when this
/// ledger does not already own that declaration. Assert-switch fields stay on their first-pass hide.
pub fn push_projection_hides<'a>(
    plan: &ClassModificationPlan,
    report: &ClassSourceReport,
    derived: impl IntoIterator<Item = &'a MemberFamilyDerivedProjection>,
    edits: &mut Vec<Edit<()>>,
) {
    let mut fields = Vec::new();
    let mut methods = Vec::new();
    for projection in derived {
        let hide_field = matches!(projection.kind, MemberFamilyDerivedKind::HiddenCaptureField);
        let hide_method = matches!(
            projection.kind,
            MemberFamilyDerivedKind::HiddenOuterSuperBridge
                | MemberFamilyDerivedKind::HiddenAccessBridge
        );
        if !hide_field && !hide_method {
            continue;
        }
        for anchor in &projection.anchors {
            match anchor {
                MemberFamilyPhysicalAnchor::Field { field, index }
                    if hide_field && field_unclaimed(plan, field) && !fields.contains(field) =>
                {
                    fields.push(field.clone());
                    edits.push(Edit::Hide {
                        target: Declaration::Field {
                            id: field.clone(),
                            index: *index,
                        },
                        rendering: HiddenRendering::Omitted,
                        origins: vec![field_anchor(field, *index)],
                    });
                }
                MemberFamilyPhysicalAnchor::MethodSignature { method }
                | MemberFamilyPhysicalAnchor::MethodPoint { method, .. }
                    if hide_method
                        && method_unclaimed(plan, method)
                        && !methods.contains(method) =>
                {
                    methods.push(method.clone());
                    edits.push(Edit::Hide {
                        target: Declaration::Method {
                            id: method.clone(),
                            index: method_table_index(report, method),
                        },
                        rendering: HiddenRendering::Omitted,
                        origins: vec![method_signature_origin(method)],
                    });
                }
                _ => {}
            }
        }
    }
}

/// The child-placement writes, projection hides and primary an embedded channel claims.
/// Origin seeds of the placed spans extend the first write, in that order. The spans arrive
/// borrowed and are traversed twice, so the caller keeps ownership of whatever they live in.
pub fn embedded_projection_claims<'a>(
    plan: &ClassModificationPlan,
    report: &ClassSourceReport,
    children: &[PhysicalDefinitionId],
    derived: impl IntoIterator<Item = &'a MemberFamilyDerivedProjection> + Clone,
) -> (Vec<Edit<()>>, Declaration) {
    let mut edits = Vec::new();
    for child in children {
        edits.push(Edit::Write {
            slot: Slot::ChildPlacement(child.clone()),
            payload: (),
            compose: None,
            origins: vec![class_definition_origin(child)],
        });
    }
    push_projection_hides(plan, report, derived.clone(), &mut edits);
    if let Some(Edit::Write { origins, .. }) = edits.first_mut() {
        origins.extend(derived_origin_seeds(derived));
    }
    let primary = children
        .first()
        .map(|child| Declaration::Child(child.clone()))
        .unwrap_or_else(|| Declaration::Class(report.class.clone()));
    (edits, primary)
}

/// Shared report/channel identity for committing an embedded root-source projection.
#[derive(Clone, Copy)]
pub struct EmbeddedProjectionTarget<'a> {
    pub channel: ProjectionKind,
    pub report: &'a ClassSourceReport,
    pub children: &'a [PhysicalDefinitionId],
}

/// One local insertion at `at`. The ledger text must still be the report's; a divergence refuses
/// with the same whole-text gap the annotation channel used, before any byte is inserted.
#[allow(clippy::result_large_err)]
pub fn commit_embedded_insertion<O: PlanCommitObserver + ?Sized>(
    plan: &mut ClassModificationPlan,
    target: EmbeddedProjectionTarget<'_>,
    text: String,
    derived: Vec<MemberFamilyDerivedProjection>,
    at: usize,
    observer: &mut O,
) -> std::result::Result<(String, Vec<MemberFamilyDerivedProjection>), Conflict> {
    let EmbeddedProjectionTarget {
        channel,
        report,
        children,
    } = target;
    let base = plan.ensure_text_bound(&report.text);
    let (mismatch, gap_old_end) = {
        let bound = plan.text().expect("binding the root plan stores its text");
        (bound != report.text, bound.len())
    };
    if mismatch {
        return Err(Conflict::NonVerbatimAssemblyGap {
            candidate: channel,
            gap_old: 0..gap_old_end,
            gap_new: 0..report.text.len(),
        });
    }
    let (edits, primary) = embedded_projection_claims(plan, report, children, &derived);
    let committed = commit_post(
        plan,
        CandidatePlan {
            channel,
            primary,
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits,
            placement: Placement::LocalReplacement {
                base,
                old: at..at,
                text,
                derived,
            },
            require_closed_uses: false,
        },
        observer,
    )?;
    Ok((
        committed
            .new_text
            .expect("a local replacement produces text"),
        committed.placed_derived,
    ))
}

/// An embedded projection supplies the paired spans its writer recorded, used exactly,
/// including an empty list when the staged text matches the root and records no ranges. Its
/// placement is the one the broad member fold states over the same evidence.
#[allow(clippy::result_large_err)]
pub fn commit_embedded_paired<O: PlanCommitObserver + ?Sized>(
    plan: &mut ClassModificationPlan,
    target: EmbeddedProjectionTarget<'_>,
    text: String,
    derived: Vec<MemberFamilyDerivedProjection>,
    paired_spans: Vec<PairedSpan>,
    observer: &mut O,
) -> std::result::Result<(String, Vec<MemberFamilyDerivedProjection>), Conflict> {
    let EmbeddedProjectionTarget {
        channel,
        report,
        children,
    } = target;
    let (edits, primary) = embedded_projection_claims(plan, report, children, &derived);
    let placement =
        plan.paired_writer_placement(channel, &report.text, text, derived, paired_spans);
    let committed = commit_post(
        plan,
        CandidatePlan {
            channel,
            primary,
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits,
            placement,
            require_closed_uses: false,
        },
        observer,
    )?;
    Ok((
        committed
            .new_text
            .expect("a paired placement produces text"),
        committed.placed_derived,
    ))
}

/// One ordered group of local replacements. The ledger text must still be the report's; a
/// divergence refuses with the same whole-text gap the insertion channel used, before any byte is
/// placed. Each edit states its derived spans in its own text's coordinates, and the ledger places
/// them in the order this list holds, after the carried spans that name bytes no edit replaces, so
/// the claims read the same order the ledger will.
#[allow(clippy::result_large_err)]
pub fn commit_embedded_replacements<O: PlanCommitObserver + ?Sized>(
    plan: &mut ClassModificationPlan,
    channel: ProjectionKind,
    report: &ClassSourceReport,
    children: &[PhysicalDefinitionId],
    edits: Vec<LocalSourceEdit>,
    carried_derived: Vec<MemberFamilyDerivedProjection>,
    observer: &mut O,
) -> std::result::Result<(String, Vec<MemberFamilyDerivedProjection>), Conflict> {
    let base = plan.ensure_text_bound(&report.text);
    let (mismatch, gap_old_end) = {
        let bound = plan.text().expect("binding the root plan stores its text");
        (bound != report.text, bound.len())
    };
    if mismatch {
        return Err(Conflict::NonVerbatimAssemblyGap {
            candidate: channel,
            gap_old: 0..gap_old_end,
            gap_new: 0..report.text.len(),
        });
    }
    let (claims, primary) = embedded_projection_claims(
        plan,
        report,
        children,
        carried_derived
            .iter()
            .chain(edits.iter().flat_map(|edit| edit.derived.iter())),
    );
    let committed = commit_post(
        plan,
        CandidatePlan {
            channel,
            primary,
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits: claims,
            placement: Placement::LocalReplacements {
                base,
                edits,
                carried_derived,
            },
            require_closed_uses: false,
        },
        observer,
    )?;
    Ok((
        committed
            .new_text
            .expect("a local replacement produces text"),
        committed.placed_derived,
    ))
}

#[allow(clippy::result_large_err)]
pub fn commit_member_fold<O: PlanCommitObserver + ?Sized>(
    plan: &mut ClassModificationPlan,
    report: &ClassSourceReport,
    children: &[PhysicalDefinitionId],
    text: String,
    derived: Vec<MemberFamilyDerivedProjection>,
    paired_spans: Vec<PairedSpan>,
    observer: &mut O,
) -> std::result::Result<(String, Vec<MemberFamilyDerivedProjection>), Conflict> {
    let mut edits = Vec::new();
    for child in children {
        edits.push(Edit::Write {
            slot: Slot::ChildPlacement(child.clone()),
            payload: (),
            compose: None,
            origins: vec![class_definition_origin(child)],
        });
    }
    push_projection_hides(plan, report, &derived, &mut edits);
    let hidden_methods: Vec<PhysicalMethodId> = edits
        .iter()
        .filter_map(|edit| match edit {
            Edit::Hide {
                target: Declaration::Method { id, .. },
                ..
            } => Some(id.clone()),
            _ => None,
        })
        .collect();
    let mut replayed_ranges: Option<Option<HashMap<u64, Range<usize>>>> = None;
    for method in &report.methods {
        if declaration_hidden(plan, &method.item.identity)
            || hidden_methods.contains(&method.item.identity)
            || method.text.is_empty()
            || text.contains(&method.text)
        {
            continue;
        }
        // The slot follows the writer's recorded method span, not how often the text occurs.
        let Some(range) = replayed_ranges
            .get_or_insert_with(|| replayed_method_declaration_ranges(report))
            .as_ref()
            .and_then(|ranges| ranges.get(&method.item.index))
            .cloned()
        else {
            continue;
        };
        if range.len() != method.text.len() || report.text.get(range) != Some(method.text.as_str())
        {
            continue;
        }
        edits.push(Edit::Write {
            slot: Slot::MethodBody {
                id: method.item.identity.clone(),
                index: method.item.index,
            },
            payload: (),
            compose: method_body_written(plan, &method.item.identity)
                .then_some(CompositionContract::FoldRespellEmission),
            origins: vec![method_signature_origin(&method.item.identity)],
        });
    }
    if let Some(Edit::Write { origins, .. }) = edits.first_mut() {
        origins.extend(derived_origin_seeds(&derived));
    }
    let primary = children
        .first()
        .map(|child| Declaration::Child(child.clone()))
        .unwrap_or_else(|| Declaration::Class(report.class.clone()));
    // The fold renders through the same writer twice, so the ledger's paired placement decides
    // where its staged unit stands over the report's own text.
    let placement = plan.paired_writer_placement(
        ProjectionKind::MemberFold,
        &report.text,
        text,
        derived,
        paired_spans,
    );
    let committed = commit_post(
        plan,
        CandidatePlan {
            channel: ProjectionKind::MemberFold,
            primary,
            uses: RelatedUses::NoAffectedUses,
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits,
            placement,
            require_closed_uses: false,
        },
        observer,
    )?;
    Ok((
        committed.new_text.expect("a fold placement produces text"),
        committed.placed_derived,
    ))
}

#[allow(clippy::too_many_arguments, clippy::result_large_err)]
pub fn commit_anonymous_projection<O: PlanCommitObserver + ?Sized>(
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
    observer: &mut O,
) -> std::result::Result<(), Conflict> {
    let method_index_in_table = root.methods[method_index].item.index;
    let mut edits = vec![Edit::Write {
        slot: Slot::MethodBody {
            id: root_method.clone(),
            index: method_index_in_table,
        },
        payload: (),
        compose: None,
        origins,
    }];
    for child in children {
        if child_hidden(plan, child) {
            continue;
        }
        edits.push(Edit::Hide {
            target: Declaration::Child(child.clone()),
            rendering: HiddenRendering::Omitted,
            origins: vec![class_definition_origin(child)],
        });
    }
    let committed = commit_post(
        plan,
        CandidatePlan {
            channel,
            primary: Declaration::Method {
                id: root_method.clone(),
                index: method_index_in_table,
            },
            uses: RelatedUses::Closed {
                scope: UseScope::CurrentClass(root.class.clone()),
                sites: vec![UseSite::CreationSite {
                    caller: root_method.clone(),
                    allocation_bci,
                    constructor_bci,
                    disposition: UseDisposition::Rewritten,
                }],
            },
            effects: Vec::new(),
            dependencies: Vec::new(),
            edits,
            placement,
            require_closed_uses: false,
        },
        observer,
    )?;
    root.text = committed
        .new_text
        .expect("an anonymous placement produces text");
    bind_report_class_map(root, plan);
    root.methods[method_index].text = projected_method_text;
    if publish_derived {
        root.anonymous_interface_projection =
            crate::class_unit::source_model::ClassSourceAnonymousInterfaceProjection::Projected {
                derived: committed.placed_derived,
            };
    }
    Ok(())
}

pub fn method_signature_origin(method: &PhysicalMethodId) -> OriginSeed {
    OriginSeed::Metadata(MemberFamilyPhysicalAnchor::MethodSignature {
        method: method.clone(),
    })
}

pub fn method_bci_origin(method: &PhysicalMethodId, bci: u32) -> OriginSeed {
    OriginSeed::MethodBci {
        method: method.clone(),
        bci,
    }
}

pub fn field_anchor(field: &PhysicalMemberId, index: u64) -> OriginSeed {
    OriginSeed::Metadata(MemberFamilyPhysicalAnchor::Field {
        field: field.clone(),
        index,
    })
}

pub fn method_body_written(plan: &ClassModificationPlan, method: &PhysicalMethodId) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt
            .written_slots
            .iter()
            .any(|slot| matches!(slot, Slot::MethodBody { id, .. } if id == method))
    })
}

pub fn method_declaration_written(plan: &ClassModificationPlan, method: &PhysicalMethodId) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt
            .written_slots
            .iter()
            .any(|slot| matches!(slot, Slot::MethodDeclaration { id, .. } if id == method))
    })
}

pub fn field_declaration_written(plan: &ClassModificationPlan, field: &PhysicalMemberId) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt
            .written_slots
            .iter()
            .any(|slot| matches!(slot, Slot::FieldDeclaration { id, .. } if id == field))
    })
}

pub fn declaration_hidden(plan: &ClassModificationPlan, key_method: &PhysicalMethodId) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt
            .hidden_targets
            .iter()
            .any(|(target, _)| matches!(target, Declaration::Method { id, .. } if id == key_method))
    })
}

pub fn member_slots_plan(
    channel: ProjectionKind,
    primary: Declaration,
    uses: RelatedUses,
    effects: Vec<EffectRequirement>,
    edits: Vec<Edit<()>>,
    require_closed_uses: bool,
) -> CandidatePlan<()> {
    CandidatePlan {
        channel,
        primary,
        uses,
        effects,
        dependencies: Vec::new(),
        edits,
        placement: Placement::MemberSlots,
        require_closed_uses,
    }
}

pub fn class_definition_origin(definition: &PhysicalDefinitionId) -> OriginSeed {
    OriginSeed::Metadata(MemberFamilyPhysicalAnchor::ClassDefinition {
        definition: definition.clone(),
    })
}

pub fn field_hidden(plan: &ClassModificationPlan, field: &PhysicalMemberId) -> bool {
    plan.committed().iter().any(|receipt| {
        receipt
            .hidden_targets
            .iter()
            .any(|(target, _)| matches!(target, Declaration::Field { id, .. } if id == field))
    })
}

pub fn method_unclaimed(plan: &ClassModificationPlan, method: &PhysicalMethodId) -> bool {
    !declaration_hidden(plan, method)
        && !method_body_written(plan, method)
        && !method_declaration_written(plan, method)
}

pub fn field_unclaimed(plan: &ClassModificationPlan, field: &PhysicalMemberId) -> bool {
    !field_hidden(plan, field) && !field_declaration_written(plan, field)
}

/// Borrowed class-level facts for committing a static initializer field-order plan.
pub struct StaticInitializerCommit<'a> {
    pub definition: &'a PhysicalDefinitionId,
    pub proof: &'a ClassSourceInitializerProof,
    pub fields: &'a [ClassSourceField],
    pub methods: &'a [ClassSourceMethod],
    pub declarations_before: &'a [Option<String>],
    pub order: &'a [usize],
}

pub fn commit_static_initializer<O: PlanCommitObserver + ?Sized>(
    plan: &mut FirstPassLedger,
    commit: StaticInitializerCommit<'_>,
    observer: &mut O,
) -> bool {
    let StaticInitializerCommit {
        definition,
        proof,
        fields,
        methods,
        declarations_before,
        order,
    } = commit;
    let mut edits = vec![Edit::Write {
        slot: Slot::FieldOrder(definition.clone()),
        payload: (),
        compose: None,
        origins: vec![class_definition_origin(definition)],
    }];
    let mut effects = Vec::new();
    if let ClassSourceInitializerProof::Proved { fields: proved } = proof {
        for proved_field in proved {
            let Some(field) = fields
                .iter()
                .find(|field| field.item.index == proved_field.field_index)
            else {
                continue;
            };
            let position = order
                .iter()
                .position(|slot| {
                    fields
                        .get(*slot)
                        .is_some_and(|field| field.item.index == proved_field.field_index)
                })
                .unwrap_or(proved_field.write_order);
            effects.push(EffectRequirement {
                kind: EffectKind::ClinitWriteOrder,
                order: u32::try_from(position).unwrap_or(u32::MAX),
                anchor: Some(MemberFamilyPhysicalAnchor::Field {
                    field: field.item.identity.clone(),
                    index: field.item.index,
                }),
                description: "static field initializer write order".to_owned(),
            });
        }
    }
    for (index, field) in fields.iter().enumerate() {
        if declarations_before.get(index) != Some(&field.declaration) {
            edits.push(Edit::Write {
                slot: Slot::FieldDeclaration {
                    id: field.item.identity.clone(),
                    index: field.item.index,
                },
                payload: (),
                compose: field_declaration_written(plan, &field.item.identity)
                    .then_some(CompositionContract::FieldInitializerAppend),
                origins: vec![field_anchor(&field.item.identity, field.item.index)],
            });
        }
    }
    if let Some(clinit) = methods.iter().find(|method| {
        method.item.identity.name.0 == b"<clinit>" && method.item.identity.descriptor.0 == b"()V"
    }) && method_unclaimed(plan, &clinit.item.identity)
    {
        edits.push(Edit::Hide {
            target: Declaration::Method {
                id: clinit.item.identity.clone(),
                index: clinit.item.index,
            },
            rendering: HiddenRendering::Omitted,
            origins: vec![method_signature_origin(&clinit.item.identity)],
        });
    }
    let primary = fields
        .first()
        .map(|field| Declaration::Field {
            id: field.item.identity.clone(),
            index: field.item.index,
        })
        .unwrap_or_else(|| Declaration::Class(definition.clone()));
    commit_first_pass(
        plan,
        FirstPassBoundary::StaticInitializer,
        definition,
        member_slots_plan(
            ProjectionKind::StaticInitializer,
            primary,
            RelatedUses::NoAffectedUses,
            effects,
            edits,
            false,
        ),
        observer,
    )
}

pub fn commit_instance_array_initializer<O: PlanCommitObserver + ?Sized>(
    plan: &mut FirstPassLedger,
    definition: &PhysicalDefinitionId,
    fields: &[ClassSourceField],
    methods: &[ClassSourceMethod],
    declarations_before: &[Option<String>],
    staged_methods: &[(u64, String)],
    observer: &mut O,
) -> bool {
    let mut edits = Vec::new();
    let mut effects = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        if declarations_before.get(index) == Some(&field.declaration) {
            continue;
        }
        edits.push(Edit::Write {
            slot: Slot::FieldDeclaration {
                id: field.item.identity.clone(),
                index: field.item.index,
            },
            payload: (),
            compose: field_declaration_written(plan, &field.item.identity)
                .then_some(CompositionContract::FieldInitializerAppend),
            origins: vec![field_anchor(&field.item.identity, field.item.index)],
        });
        let order = u32::try_from(effects.len()).unwrap_or(u32::MAX);
        effects.push(EffectRequirement {
            kind: EffectKind::ClinitWriteOrder,
            order,
            anchor: Some(MemberFamilyPhysicalAnchor::Field {
                field: field.item.identity.clone(),
                index: field.item.index,
            }),
            description: "instance array field initializer".to_owned(),
        });
    }
    for (offset, (member_index, _)) in staged_methods.iter().enumerate() {
        let Some(method) = methods
            .iter()
            .find(|method| method.item.index == *member_index)
        else {
            continue;
        };
        edits.push(Edit::Write {
            slot: Slot::MethodBody {
                id: method.item.identity.clone(),
                index: method.item.index,
            },
            payload: (),
            compose: None,
            origins: vec![method_signature_origin(&method.item.identity)],
        });
        effects.push(EffectRequirement {
            kind: EffectKind::ConstructorDelegation,
            order: u32::try_from(offset).unwrap_or(u32::MAX),
            anchor: Some(MemberFamilyPhysicalAnchor::MethodSignature {
                method: method.item.identity.clone(),
            }),
            description: "instance array constructor delegation".to_owned(),
        });
    }
    if edits.is_empty() {
        return true;
    }
    let primary = match &edits[0] {
        Edit::Write { slot, .. } => slot.owner_declaration(),
        Edit::Hide { target, .. } => target.clone(),
        Edit::Marker { .. } => Declaration::Class(definition.clone()),
    };
    commit_first_pass(
        plan,
        FirstPassBoundary::InstanceArrayInitializer,
        definition,
        member_slots_plan(
            ProjectionKind::InstanceArrayInitializer,
            primary,
            RelatedUses::NoAffectedUses,
            effects,
            edits,
            false,
        ),
        observer,
    )
}

pub fn commit_enum_constants<O: PlanCommitObserver + ?Sized>(
    plan: &mut FirstPassLedger,
    definition: &PhysicalDefinitionId,
    fields: &[ClassSourceField],
    methods: &[ClassSourceMethod],
    projection: &ClassSourceEnumProjectionTexts,
    observer: &mut O,
) -> bool {
    let mut edits = Vec::new();
    let mut hidden_fields = projection.constant_field_indices.clone();
    hidden_fields.push(projection.backing_field_index);
    for index in hidden_fields {
        let Some(field) = fields.iter().find(|field| field.item.index == index) else {
            continue;
        };
        if !field_unclaimed(plan, &field.item.identity) {
            continue;
        }
        edits.push(Edit::Hide {
            target: Declaration::Field {
                id: field.item.identity.clone(),
                index: field.item.index,
            },
            rendering: HiddenRendering::Omitted,
            origins: vec![field_anchor(&field.item.identity, field.item.index)],
        });
    }
    for index in &projection.implicit_method_indices {
        if projection
            .constructor_texts
            .iter()
            .any(|constructor| constructor.member == *index)
        {
            continue;
        }
        let Some(method) = methods.iter().find(|method| method.item.index == *index) else {
            continue;
        };
        if !method_unclaimed(plan, &method.item.identity) {
            continue;
        }
        edits.push(Edit::Hide {
            target: Declaration::Method {
                id: method.item.identity.clone(),
                index: method.item.index,
            },
            rendering: HiddenRendering::Omitted,
            origins: vec![method_signature_origin(&method.item.identity)],
        });
    }
    for constructor in &projection.constructor_texts {
        let Some(method) = methods
            .iter()
            .find(|method| method.item.index == constructor.member)
        else {
            continue;
        };
        if !method_unclaimed(plan, &method.item.identity) {
            continue;
        }
        edits.push(Edit::Write {
            slot: Slot::MethodBody {
                id: method.item.identity.clone(),
                index: method.item.index,
            },
            payload: (),
            compose: None,
            origins: vec![method_signature_origin(&method.item.identity)],
        });
    }
    if edits.is_empty() {
        return true;
    }
    let primary = match &edits[0] {
        Edit::Hide { target, .. } => target.clone(),
        Edit::Write { slot, .. } => slot.owner_declaration(),
        Edit::Marker { .. } => Declaration::Class(definition.clone()),
    };
    commit_first_pass(
        plan,
        FirstPassBoundary::EnumConstants,
        definition,
        member_slots_plan(
            ProjectionKind::EnumConstants,
            primary,
            RelatedUses::NoAffectedUses,
            Vec::new(),
            edits,
            false,
        ),
        observer,
    )
}

/// Borrowed inputs for committing assert-statement field/method edits in first-pass ledger.
pub struct AssertStatementsCommit<'a> {
    pub definition: &'a PhysicalDefinitionId,
    pub fields: &'a [ClassSourceField],
    pub methods: &'a [ClassSourceMethod],
    pub texts_before: &'a [String],
    pub field_uses: &'a [ClassSourceEnumSwitchFieldUse],
    pub omitted_methods: &'a [u64],
    pub field_index: u64,
}

pub fn commit_assert_statements<O: PlanCommitObserver + ?Sized>(
    plan: &mut FirstPassLedger,
    commit: AssertStatementsCommit<'_>,
    observer: &mut O,
) -> bool {
    let AssertStatementsCommit {
        definition,
        fields,
        methods,
        texts_before,
        field_uses,
        omitted_methods,
        field_index,
    } = commit;
    let Some(field) = fields.iter().find(|field| field.item.index == field_index) else {
        return false;
    };
    let field_origin = field_anchor(&field.item.identity, field.item.index);
    let mut edits = vec![Edit::Hide {
        target: Declaration::Field {
            id: field.item.identity.clone(),
            index: field.item.index,
        },
        rendering: HiddenRendering::Omitted,
        origins: vec![field_origin.clone(), class_definition_origin(definition)],
    }];
    let mut sites = Vec::new();
    let mut effects = Vec::new();
    let mut order = 0u32;
    for (index, method) in methods.iter().enumerate() {
        let changed = texts_before
            .get(index)
            .is_some_and(|text| text != &method.text);
        let omitted = omitted_methods.contains(&method.item.index);
        if !changed && !omitted {
            continue;
        }
        let mut origins = vec![
            method_signature_origin(&method.item.identity),
            field_origin.clone(),
        ];
        for site in field_uses {
            if site.member.as_ref() != Some(&method.item.identity) {
                continue;
            }
            sites.push(UseSite::MethodPoint {
                caller: method.item.identity.clone(),
                bci: site.bci,
                disposition: UseDisposition::Rewritten,
            });
            origins.push(method_bci_origin(&method.item.identity, site.bci));
            effects.push(EffectRequirement {
                kind: if site.write {
                    EffectKind::ClinitWriteOrder
                } else {
                    EffectKind::GuardCheckOrder
                },
                order,
                anchor: Some(MemberFamilyPhysicalAnchor::MethodPoint {
                    method: method.item.identity.clone(),
                    bci: site.bci,
                }),
                description: "assert switch-field use".to_owned(),
            });
            order = order.saturating_add(1);
        }
        if omitted {
            edits.push(Edit::Hide {
                target: Declaration::Method {
                    id: method.item.identity.clone(),
                    index: method.item.index,
                },
                rendering: HiddenRendering::Omitted,
                origins,
            });
        } else {
            edits.push(Edit::Write {
                slot: Slot::MethodBody {
                    id: method.item.identity.clone(),
                    index: method.item.index,
                },
                payload: (),
                compose: None,
                origins,
            });
        }
    }
    commit_first_pass(
        plan,
        FirstPassBoundary::AssertStatement,
        definition,
        member_slots_plan(
            ProjectionKind::AssertStatement,
            Declaration::Field {
                id: field.item.identity.clone(),
                index: field.item.index,
            },
            RelatedUses::Closed {
                scope: UseScope::CurrentClass(definition.clone()),
                sites,
            },
            effects,
            edits,
            true,
        ),
        observer,
    )
}

/// The physical method indices a committed record header hides: read from the receipt, so a
/// refusal states nothing here.
pub fn record_regenerated_methods(plan: &ClassModificationPlan) -> Vec<u64> {
    plan.committed()
        .iter()
        .filter(|receipt| receipt.channel == ProjectionKind::RecordDeclaration)
        .flat_map(|receipt| receipt.hidden_targets.iter())
        .filter_map(|(target, _)| match target {
            Declaration::Method { index, .. } => Some(*index),
            _ => None,
        })
        .collect()
}

pub fn record_source_stop(
    error: &Error,
    execution: &mut ExecutionReport,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &Budget,
    provenance: Option<Provenance>,
) {
    merge_execution(execution, stop_execution(error, budget));
    diagnostics.push(stop_diagnostic(error, provenance));
}

pub fn record_refused(
    diagnostics: &mut Vec<Diagnostic>,
    definition: &PhysicalDefinitionId,
    code: &'static str,
    message: String,
) {
    diagnostics.push(Diagnostic {
        code: code.to_owned(),
        severity: DiagnosticSeverity::Warning,
        message,
        provenance: Some(definition_provenance(definition)),
    });
}

/// Charges the sealed header's bytes and commits them as the class's `ClassHeader` claim.
pub fn commit_sealed_declaration<O: PlanCommitObserver + ?Sized>(
    ledger: &mut FirstPassLedger,
    definition: &PhysicalDefinitionId,
    bytes: u64,
    budget: &mut Budget,
    observer: &mut O,
) -> std::result::Result<bool, Error> {
    budget.charge(CountedBudgetDimension::OutputBytes, bytes)?;
    Ok(commit_first_pass(
        ledger,
        FirstPassBoundary::SealedDeclaration,
        definition,
        member_slots_plan(
            ProjectionKind::SealedDeclaration,
            Declaration::Class(definition.clone()),
            RelatedUses::NoAffectedUses,
            Vec::new(),
            vec![Edit::Write {
                slot: Slot::ClassHeader(definition.clone()),
                payload: (),
                compose: None,
                origins: vec![class_definition_origin(definition)],
            }],
            false,
        ),
        observer,
    ))
}

pub fn commit_package_info<O: PlanCommitObserver + ?Sized>(
    ledger: &mut FirstPassLedger,
    definition: &PhysicalDefinitionId,
    marker: Option<&str>,
    budget: &mut Budget,
    output_bytes: u64,
    observer: &mut O,
) -> std::result::Result<(), CommitFailure> {
    let mut edits = vec![Edit::Write {
        slot: Slot::UnitForm(definition.clone()),
        payload: (),
        compose: None,
        origins: vec![class_definition_origin(definition)],
    }];
    if let Some(marker) = marker {
        edits.push(Edit::Marker {
            line: marker.to_owned(),
            origins: vec![class_definition_origin(definition)],
        });
    }
    let candidate = CandidatePlan {
        channel: ProjectionKind::PackageInfo,
        primary: Declaration::Class(definition.clone()),
        uses: RelatedUses::NoAffectedUses,
        effects: Vec::new(),
        dependencies: Vec::new(),
        edits,
        placement: Placement::MemberSlots,
        require_closed_uses: false,
    };
    observer.before_first_pass(
        FirstPassBoundary::PackageInfo,
        definition,
        &mut ledger.plan,
        &candidate,
    );
    match ledger
        .plan
        .commit_with_budget(candidate, budget, |_| output_bytes)
    {
        Ok(_) => Ok(()),
        Err(CommitFailure::Conflict(conflict)) => {
            ledger.conflicts.push((*conflict).clone());
            Err(CommitFailure::Conflict(conflict))
        }
        Err(stopped) => Err(stopped),
    }
}

pub fn commit_module_info(
    ledger: &mut FirstPassLedger,
    definition: &PhysicalDefinitionId,
    marker: Option<&str>,
    budget: &mut Budget,
    output_bytes: u64,
) -> std::result::Result<(), CommitFailure> {
    let mut edits = vec![Edit::Write {
        slot: Slot::UnitForm(definition.clone()),
        payload: (),
        compose: None,
        origins: vec![class_definition_origin(definition)],
    }];
    if let Some(marker) = marker {
        edits.push(Edit::Marker {
            line: marker.to_owned(),
            origins: vec![class_definition_origin(definition)],
        });
    }
    let candidate = CandidatePlan {
        channel: ProjectionKind::ModuleInfo,
        primary: Declaration::Class(definition.clone()),
        uses: RelatedUses::NoAffectedUses,
        effects: Vec::new(),
        dependencies: Vec::new(),
        edits,
        placement: Placement::MemberSlots,
        require_closed_uses: false,
    };
    match ledger
        .plan
        .commit_with_budget(candidate, budget, |_| output_bytes)
    {
        Ok(_) => Ok(()),
        Err(CommitFailure::Conflict(conflict)) => {
            ledger.conflicts.push((*conflict).clone());
            Err(CommitFailure::Conflict(conflict))
        }
        Err(stopped) => Err(stopped),
    }
}
