//! Stateful, opt-in [`FocusSession`] orchestrating hot-region tracking, bounded fixed-point
//! neighborhood closure, method-windowed lazy recovery, and `CpBloom`-accelerated XRef queries.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use jarde_java::{EmissionStyle, SourceTarget, format_ergonomic_source_with_import_scope};
use jarde_jvm::ir::{AnalysisStage, MethodAnalysisRequest};
use jarde_query::query::{
    ConsumerKind, ConsumerSchema, QueryRelation, QueryRequest, QueryTarget,
    execute_with_class_prefilter,
};
use jarde_query::xref::{CandidateFilter, scan_candidates_with_prefilter};
use jarde_reader::accounting::with_usage;
use jarde_reader::artifact::{ArtifactKind, ArtifactSnapshot, ContainerFactsHandle};
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::classfile::{
    ClassCodeReader, ClassFacts, CpEntryKind, attribute_facts, class_facts_shared, cp_class_name,
};
use jarde_reader::cp_bloom::{CP_BLOOM_BYTES, CpBloom};
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    ContainerOrigin, Diagnostic, DiagnosticSeverity, ExecutionReport, JvmBytes, JvmString,
    PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId, PhysicalVariant, SymbolRef,
    physical_variant_for_path,
};
use jarde_reader::prepared::PreparedClassRead;
use jarde_reader::view::{PhysicalScope, PhysicalView};

use crate::class_source::{ClassSourceReport, ClassSourceRequest};
use crate::environment::ResolutionEnvironment;
use crate::facade::{
    ClassRef, Engine, EnvironmentPolicy, EnvironmentRequest, OperationOutcome, RecoveredMethod,
    candidate_internal_name_from_raw_path, merge_execution, stop_execution,
};

use super::hot_region::{
    ClosureCoverage, HotRegionTracker, LayerCoverageState, RegionCapBounds, RegionCapState,
    RegionCoverage,
};
use super::{
    BloomWarmReport, FocusClassSlice, FocusClosure, FocusEdge, FocusEdgeKind, FocusExportReport,
    FocusExternalSymbol, FocusMethodSlice, FocusQueryReport, FocusRecoveryMode, FocusReport,
    FocusSeed, FocusSessionConfig, FocusStats, FocusStrategy, FocusWindow,
};

struct ConfirmedClassMeta {
    this_class: JvmString,
}

enum FocusNeighborTarget {
    /// Already has a verified `PhysicalDefinitionId` (e.g. caller returned by `jarde-query`).
    Confirmed(PhysicalDefinitionId),
    /// Candidate internal class name (e.g. superclass, interface, inner/nest, permitted, or CP).
    ByName(JvmBytes),
    /// Candidate physical location expected to declare a class in `expected_package`.
    ByPackageLocation {
        location: PhysicalClassLocation,
        expected_package: JvmBytes,
    },
}

struct FocusNeighborCandidate {
    target: FocusNeighborTarget,
    kind: FocusEdgeKind,
    member: Option<String>,
    is_incoming: bool,
}

#[derive(Default)]
struct MergedCpRefs {
    outgoing_neighbors: Vec<FocusNeighborCandidate>,
    same_class_edges: Vec<FocusEdge>,
    external_symbols: Vec<FocusExternalSymbol>,
}

#[derive(Default)]
struct ExpansionCapTracker {
    core_capped: bool,
    boundary_capped: bool,
    peak_core: usize,
    peak_boundary: usize,
}

impl ExpansionCapTracker {
    fn observe_core_len(&mut self, len: usize) {
        self.peak_core = self.peak_core.max(len);
    }

    fn observe_boundary_len(&mut self, len: usize) {
        self.peak_boundary = self.peak_boundary.max(len);
    }

    fn mark_skipped_capacity(
        &mut self,
        can_promote_core: bool,
        core_len: usize,
        max_core: usize,
        boundary_len: usize,
        max_boundary: usize,
    ) {
        if can_promote_core && core_len >= max_core {
            self.core_capped = true;
        }
        if boundary_len >= max_boundary {
            self.boundary_capped = true;
        }
    }

    fn bounds(&self, max_core: usize, max_boundary: usize) -> RegionCapBounds {
        RegionCapBounds {
            core: RegionCapState::from_run(self.core_capped, max_core, self.peak_core),
            boundary: RegionCapState::from_run(
                self.boundary_capped,
                max_boundary,
                self.peak_boundary,
            ),
        }
    }
}

struct SnapshotClassInventory {
    listing_complete: bool,
    candidates: Vec<PhysicalClassLocation>,
    candidate_locations: HashSet<PhysicalClassLocation>,
    by_candidate_name: HashMap<JvmBytes, Vec<usize>>,
    by_candidate_package: HashMap<JvmBytes, Vec<usize>>,
    candidate_package_simple_names: HashMap<String, BTreeSet<String>>,
    standalone_indices: Vec<usize>,
    confirmed_by_def: HashMap<PhysicalDefinitionId, ConfirmedClassMeta>,
    confirmed_by_location: HashMap<PhysicalClassLocation, PhysicalDefinitionId>,
    confirmed_by_name: HashMap<JvmBytes, Vec<PhysicalDefinitionId>>,
    failed_locations: HashSet<PhysicalClassLocation>,
}

impl SnapshotClassInventory {
    fn build(
        engine: &Engine,
        snapshot: &ArtifactSnapshot,
        environment: &EnvironmentRequest,
        budget: &mut Budget,
    ) -> Result<(Self, ExecutionReport, Vec<Diagnostic>)> {
        let listing = engine.list_class_candidates(snapshot, &environment.scope, budget)?;
        let listing_complete = matches!(listing.execution, ExecutionReport::Complete { .. });
        let mut candidates: Vec<PhysicalClassLocation> = Vec::new();
        let mut candidate_locations: HashSet<PhysicalClassLocation> = HashSet::new();
        let mut by_candidate_name: HashMap<JvmBytes, Vec<usize>> = HashMap::new();
        let mut by_candidate_package: HashMap<JvmBytes, Vec<usize>> = HashMap::new();
        let mut candidate_package_simple_names: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut standalone_indices: Vec<usize> = Vec::new();

        for location in listing.candidates() {
            let idx = candidates.len();
            candidates.push(location.clone());
            candidate_locations.insert(location.clone());
            match location {
                PhysicalClassLocation::StandaloneRoot { .. } => {
                    standalone_indices.push(idx);
                }
                PhysicalClassLocation::ArchiveEntry { entry } => {
                    if let Some(logical) = candidate_internal_name_from_raw_path(&entry.raw_name.0)
                    {
                        by_candidate_name
                            .entry(JvmBytes(logical.to_vec()))
                            .or_default()
                            .push(idx);
                        let pkg_bytes = package_prefix_bytes(logical);
                        by_candidate_package
                            .entry(JvmBytes(pkg_bytes.to_vec()))
                            .or_default()
                            .push(idx);
                        if let Ok(unicode) = std::str::from_utf8(logical) {
                            record_package_simple_name(
                                &mut candidate_package_simple_names,
                                unicode,
                            );
                        }
                    }
                }
            }
        }

        Ok((
            Self {
                listing_complete,
                candidates,
                candidate_locations,
                by_candidate_name,
                by_candidate_package,
                candidate_package_simple_names,
                standalone_indices,
                confirmed_by_def: HashMap::new(),
                confirmed_by_location: HashMap::new(),
                confirmed_by_name: HashMap::new(),
                failed_locations: HashSet::new(),
            },
            listing.execution,
            listing.diagnostics,
        ))
    }

    fn has_candidates_for_name(&self, internal_name: &JvmBytes) -> bool {
        self.by_candidate_name.contains_key(internal_name)
            || self.confirmed_by_name.contains_key(internal_name)
            || !self.standalone_indices.is_empty()
    }

    fn is_in_snapshot_for_external(&self, internal_name: &JvmBytes) -> bool {
        if self.by_candidate_name.contains_key(internal_name)
            || self.confirmed_by_name.contains_key(internal_name)
        {
            return true;
        }
        self.standalone_indices.iter().any(|&idx| {
            let loc = &self.candidates[idx];
            !self.confirmed_by_location.contains_key(loc) && !self.failed_locations.contains(loc)
        })
    }

    fn candidate_locations_for_name(&self, internal_name: &JvmBytes) -> Vec<PhysicalClassLocation> {
        let mut indices: Vec<usize> = Vec::new();
        if let Some(named) = self.by_candidate_name.get(internal_name) {
            indices.extend_from_slice(named);
        }
        if !self.standalone_indices.is_empty() {
            indices.extend_from_slice(&self.standalone_indices);
            indices.sort_unstable();
            indices.dedup();
        }
        indices
            .into_iter()
            .map(|idx| self.candidates[idx].clone())
            .collect()
    }

    fn register_confirmed(&mut self, def: &PhysicalDefinitionId, this_class: &JvmString) {
        let raw = this_class.raw().clone();
        if let Some(existing) = self.confirmed_by_def.get(def) {
            debug_assert_eq!(existing.this_class.raw(), &raw);
            return;
        }
        self.confirmed_by_def.insert(
            def.clone(),
            ConfirmedClassMeta {
                this_class: this_class.clone(),
            },
        );
        self.confirmed_by_location
            .insert(def.location.clone(), def.clone());
        let defs = self.confirmed_by_name.entry(raw).or_default();
        if !defs.contains(def) {
            defs.push(def.clone());
        }
        if let Ok(unicode) = String::from_utf16(this_class.utf16()) {
            record_package_simple_name(&mut self.candidate_package_simple_names, &unicode);
        }
    }

    fn merge_prior_confirmations(&mut self, prev: SnapshotClassInventory) {
        let mut prior_confirmed: Vec<(PhysicalDefinitionId, ConfirmedClassMeta)> = prev
            .confirmed_by_def
            .into_iter()
            .filter(|(def, _)| self.candidate_locations.contains(&def.location))
            .collect();
        prior_confirmed.sort_by(|(a, _), (b, _)| a.cmp(b));
        for (def, meta) in prior_confirmed {
            self.register_confirmed(&def, &meta.this_class);
        }
        for loc in prev.failed_locations {
            if self.candidate_locations.contains(&loc) {
                self.failed_locations.insert(loc);
            }
        }
    }

    fn declared_name_of(&self, def: &PhysicalDefinitionId) -> Option<String> {
        let meta = self.confirmed_by_def.get(def)?;
        String::from_utf16(meta.this_class.utf16()).ok()
    }

    fn raw_name_of(&self, def: &PhysicalDefinitionId) -> Option<&JvmBytes> {
        let meta = self.confirmed_by_def.get(def)?;
        Some(meta.this_class.raw())
    }

    fn same_package_types_for(&self, def: &PhysicalDefinitionId) -> BTreeSet<String> {
        let Some(name) = self.declared_name_of(def) else {
            return BTreeSet::new();
        };
        let pkg = match name.rsplit_once('/') {
            Some((p, _)) => p.replace('/', "."),
            None => String::new(),
        };
        self.candidate_package_simple_names
            .get(&pkg)
            .cloned()
            .unwrap_or_default()
    }
}

/// Caller-owned hot-region focus session over one artifact snapshot and environment.
///
/// Reuses bounded `CpBloom` fingerprints, header-only boundary `ClassFacts`, recovered core
/// slices, pinned nested container handles, and directional [`HotRegionTracker`] coverage across
/// consecutive investigation calls without introducing global state or implicit caches on
/// ordinary [`Engine`] entries.
pub struct FocusSession {
    environment: EnvironmentRequest,
    resolved_environment: Option<ResolutionEnvironment>,
    config: FocusSessionConfig,
    tracker: HotRegionTracker,
    inventory: Option<SnapshotClassInventory>,
    pinned_containers: VecDeque<(ContainerOrigin, ContainerFactsHandle)>,
    blooms: HashMap<PhysicalDefinitionId, CpBloom>,
    blooms_by_location: HashMap<PhysicalClassLocation, CpBloom>,
    bloom_warmed_complete: bool,
    headers: HashMap<PhysicalDefinitionId, Arc<ClassFacts>>,
    recovered_classes:
        HashMap<(PhysicalDefinitionId, SourceTarget, EmissionStyle, bool), ClassSourceReport>,
    recovered_methods: HashMap<(PhysicalMethodId, SourceTarget), RecoveredMethod>,
    stats: FocusStats,
}

impl FocusSession {
    /// Creates a new focus session bound to `environment` with bounded memory caps in `config`.
    pub fn new(environment: EnvironmentRequest, config: FocusSessionConfig) -> Self {
        let tracker = HotRegionTracker::new(config.max_regions);
        Self {
            environment,
            resolved_environment: None,
            config,
            tracker,
            inventory: None,
            pinned_containers: VecDeque::new(),
            blooms: HashMap::new(),
            blooms_by_location: HashMap::new(),
            bloom_warmed_complete: false,
            headers: HashMap::new(),
            recovered_classes: HashMap::new(),
            recovered_methods: HashMap::new(),
            stats: FocusStats::default(),
        }
    }

    /// Inspects the active hot-region tracker.
    pub fn tracker(&self) -> &HotRegionTracker {
        &self.tracker
    }

    /// Cumulative telemetry counters for this session.
    pub fn stats(&self) -> &FocusStats {
        &self.stats
    }

    /// Number of 256-byte `CpBloom` fingerprints currently materialized in this session.
    pub fn bloom_count(&self) -> usize {
        self.blooms.len()
    }

    /// Explicitly warms the Tier-0 256-byte `CpBloom` fingerprint inventory across the snapshot.
    ///
    /// Stops cleanly on budget exhaustion or cancellation; every fingerprint already built stays
    /// available to subsequent `focus_query` and `IncomingRefs` calls.
    pub fn warm_bloom(
        &mut self,
        engine: &Engine,
        content: &[ArtifactSnapshot],
        budget: &mut Budget,
    ) -> Result<BloomWarmReport> {
        let snapshot = find_snapshot(content, &self.environment.snapshot)?;
        let (mut execution, _) = self.ensure_inventory(engine, snapshot, budget)?;
        let (candidates, listing_complete) = self
            .inventory
            .as_ref()
            .map(|inv| (inv.candidates.clone(), inv.listing_complete))
            .unwrap_or_else(|| (Vec::new(), false));
        let classes_seen = candidates.len() as u64;
        let mut blooms_built = 0u64;
        let mut blooms_already_warm = 0u64;
        let mut completed_all =
            listing_complete && matches!(execution, ExecutionReport::Complete { .. });

        for location in candidates {
            if let Err(err) = budget.poll() {
                merge_execution(&mut execution, stop_execution(&err, budget));
                completed_all = false;
                break;
            }
            if self.blooms_by_location.contains_key(&location) {
                blooms_already_warm += 1;
                continue;
            }
            if self.blooms.len() >= self.config.max_bloom_entries {
                completed_all = false;
                break;
            }
            match self.confirm_location(snapshot, &location, budget) {
                Ok(Some(_)) => {
                    blooms_built += 1;
                }
                Ok(None) => {}
                Err(err) => {
                    merge_execution(&mut execution, stop_execution(&err, budget));
                    completed_all = false;
                    break;
                }
            }
        }
        if completed_all {
            self.bloom_warmed_complete = true;
        }
        self.stats.bloom_entries = self.blooms.len() as u64;

        Ok(BloomWarmReport {
            classes_seen,
            blooms_built,
            blooms_already_warm,
            bloom_bytes_total: (self.blooms.len() * CP_BLOOM_BYTES) as u64,
            execution: with_usage(execution, budget.usage()),
        })
    }

    /// Runs a `CpBloom`-accelerated XRef query over this session's snapshot.
    ///
    /// Guarantees **zero false negatives** and exact item-for-item equivalence with direct
    /// [`Engine::query`]: archive `.class` entries whose 256-byte `CpBloom` proves zero match
    /// possibility are skipped in `O(1)` without decompressing or decoding any method bodies.
    pub fn focus_query(
        &mut self,
        engine: &Engine,
        content: &[ArtifactSnapshot],
        request: &QueryRequest,
        budget: &mut Budget,
    ) -> Result<FocusQueryReport> {
        let snapshot = find_snapshot(content, &request.physical.snapshot)?;
        if request.physical.snapshot != self.environment.snapshot {
            let report = engine.query(snapshot, request, budget)?;
            return Ok(FocusQueryReport {
                report,
                bloom_used: false,
                bloom_pruned_classes: 0,
                bloom_passed_classes: 0,
            });
        }
        if !self.bloom_warmed_complete
            && self.blooms.len() < self.config.max_bloom_entries
            && self.config.auto_warm_bloom_on_query
            && !request.consumers.kinds.contains(&ConsumerKind::Resource)
            && request.cursor.is_none()
        {
            let _ = self.warm_bloom(engine, content, budget)?;
            if budget.poll().is_err() {
                let report = engine.query(snapshot, request, budget)?;
                return Ok(FocusQueryReport {
                    report,
                    bloom_used: false,
                    bloom_pruned_classes: 0,
                    bloom_passed_classes: 0,
                });
            }
        }

        if self.blooms_by_location.is_empty()
            || request.consumers.kinds.contains(&ConsumerKind::Resource)
            || request.cursor.is_some()
        {
            let report = engine.query(snapshot, request, budget)?;
            return Ok(FocusQueryReport {
                report,
                bloom_used: false,
                bloom_pruned_classes: 0,
                bloom_passed_classes: 0,
            });
        }

        let mut pruned = 0u64;
        let mut passed = 0u64;
        let blooms_by_location = &self.blooms_by_location;
        let target = &request.target;
        let consumers = &request.consumers;
        let report = execute_with_class_prefilter(snapshot, request, budget, &mut |location| {
            let Some(bloom) = blooms_by_location.get(location) else {
                // Unknown class (e.g. bloom table cap reached): never skip (zero false negatives).
                passed += 1;
                return true;
            };
            if target.may_match_bloom(bloom, consumers) {
                passed += 1;
                true
            } else {
                pruned += 1;
                false
            }
        })?;
        self.stats.bloom_pruned_classes += pruned;
        self.stats.bloom_passed_classes += passed;

        Ok(FocusQueryReport {
            report,
            bloom_used: true,
            bloom_pruned_classes: pruned,
            bloom_passed_classes: passed,
        })
    }

    /// Executes a hot-region-aware bounded focus closure around `window.seed`, with optional
    /// method-windowed or core-class Java recovery.
    pub fn focus(
        &mut self,
        engine: &Engine,
        content: &[ArtifactSnapshot],
        window: &FocusWindow,
        budget: &mut Budget,
    ) -> Result<FocusReport> {
        let snapshot = find_snapshot(content, &self.environment.snapshot)?;
        let (mut execution, mut diagnostics) = self.ensure_inventory(engine, snapshot, budget)?;
        let inventory_complete = self
            .inventory
            .as_ref()
            .is_some_and(|inv| inv.listing_complete)
            && matches!(execution, ExecutionReport::Complete { .. });
        let seed_defs = match self.resolve_seed_definitions(snapshot, &window.seed, budget) {
            Ok(defs) => defs,
            Err(err) => {
                merge_execution(&mut execution, stop_execution(&err, budget));
                self.stats.hot_region_misses += 1;
                self.stats.bloom_entries = self.blooms.len() as u64;
                return Ok(FocusReport {
                    hot_region_hit: false,
                    promoted_from_boundary: false,
                    closure: FocusClosure {
                        region_id: None,
                        seed_classes: Vec::new(),
                        core_classes: Vec::new(),
                        boundary_classes: Vec::new(),
                        edges: Vec::new(),
                        external_symbols: Vec::new(),
                        depth: 0,
                        coverage_bits: 0,
                        coverage_labels: Vec::new(),
                    },
                    class_slices: Vec::new(),
                    method_slices: Vec::new(),
                    skipped_sibling_methods: 0,
                    execution: with_usage(execution, budget.usage()),
                    diagnostics,
                    stats: self.stats.clone(),
                });
            }
        };
        if seed_defs.is_empty() {
            diagnostics.push(Diagnostic {
                code: "focus_seed_not_found".to_owned(),
                severity: DiagnosticSeverity::Warning,
                message: "focus seed did not match any class definition in this snapshot"
                    .to_owned(),
                provenance: None,
            });
            self.stats.hot_region_misses += 1;
            self.stats.bloom_entries = self.blooms.len() as u64;
            return Ok(FocusReport {
                hot_region_hit: false,
                promoted_from_boundary: false,
                closure: FocusClosure {
                    region_id: None,
                    seed_classes: Vec::new(),
                    core_classes: Vec::new(),
                    boundary_classes: Vec::new(),
                    edges: Vec::new(),
                    external_symbols: Vec::new(),
                    depth: 0,
                    coverage_bits: 0,
                    coverage_labels: Vec::new(),
                },
                class_slices: Vec::new(),
                method_slices: Vec::new(),
                skipped_sibling_methods: 0,
                execution: with_usage(execution, budget.usage()),
                diagnostics,
                stats: self.stats.clone(),
            });
        }

        // Fast path: check whether every seed already sits in a warm hot region covering the
        // requested depth, analytical directions, capacity bounds, and recovery artifacts.
        let closed_same_pkg_scope = window.style == EmissionStyle::Ergonomic
            && self.ergonomic_import_scope_closed(content, snapshot, inventory_complete);
        let current_execution = with_usage(execution.clone(), budget.usage());
        if let Some(report) = self.try_hot_region_fast_path(
            &seed_defs,
            window,
            closed_same_pkg_scope,
            &current_execution,
            &diagnostics,
        ) {
            return Ok(report);
        }

        self.stats.hot_region_misses += 1;

        let max_core = window.budget.max_core_classes.max(1);
        let max_boundary = window.budget.max_boundary_classes;
        let max_depth = window.budget.max_depth;

        let mut core_set: BTreeSet<PhysicalDefinitionId> = BTreeSet::new();
        let mut expanded_core_set: BTreeSet<PhysicalDefinitionId> = BTreeSet::new();
        let mut boundary_set: BTreeSet<PhysicalDefinitionId> = BTreeSet::new();
        let mut edges: BTreeSet<FocusEdge> = BTreeSet::new();
        let mut external_symbols: BTreeSet<FocusExternalSymbol> = BTreeSet::new();
        let mut queue: VecDeque<(PhysicalDefinitionId, u32)> = VecDeque::new();
        let mut cap_tracker = ExpansionCapTracker::default();

        for def in &seed_defs {
            if core_set.contains(def) {
                continue;
            }
            if core_set.len() >= max_core {
                cap_tracker.core_capped = true;
                break;
            }
            if core_set.insert(def.clone()) {
                cap_tracker.observe_core_len(core_set.len());
                queue.push_back((def.clone(), 0));
            }
        }

        let is_member_scoped = is_member_scoped_seed(&window.seed);
        let mut outgoing_strat_depth: Option<u32> = None;
        let mut want_same_class_refs = false;
        let mut want_external_symbols = false;
        for strategy in &window.strategies {
            match strategy {
                FocusStrategy::OutgoingCalls { depth: strat_depth } => {
                    let effective = (*strat_depth).min(max_depth);
                    outgoing_strat_depth =
                        Some(outgoing_strat_depth.map_or(effective, |d| d.max(effective)));
                }
                FocusStrategy::SameClassRefs => want_same_class_refs = true,
                FocusStrategy::ExternalSymbols => want_external_symbols = true,
                FocusStrategy::Hierarchy { .. }
                | FocusStrategy::IncomingRefs { .. }
                | FocusStrategy::SamePackage => {}
            }
        }
        let mut hierarchy_depth: Option<u32> = None;
        let mut outgoing_depth: Option<u32> = None;
        let mut incoming_depth: Option<u32> = None;
        let mut incoming_truncated = false;
        let mut same_package_ran = false;
        let mut same_class_refs_ran = false;
        let mut external_symbols_ran = false;
        let mut stopped = false;

        // Bounded fixed-point expansion: materializes header+CpBloom for frontier classes and
        // places outer neighbors on `boundary_set` (promoting to `core_set` when depth allows).
        'expand: while let Some((current_def, depth)) = queue.pop_front() {
            if let Err(err) = budget.poll() {
                merge_execution(&mut execution, stop_execution(&err, budget));
                stopped = true;
                break;
            }

            let facts = match self.load_header_and_bloom(snapshot, &current_def, budget) {
                Ok(facts) => facts,
                Err(err) => {
                    merge_execution(&mut execution, stop_execution(&err, budget));
                    stopped = true;
                    break;
                }
            };
            self.stats.core_classes_materialized += 1;

            let mut ran_cp_scan = false;
            for strategy in &window.strategies {
                match strategy {
                    FocusStrategy::Hierarchy { depth: strat_depth } => {
                        let effective = (*strat_depth).min(max_depth);
                        if depth <= effective {
                            let neighbors = match self.collect_hierarchy_neighbors(
                                snapshot,
                                &current_def,
                                &facts,
                                budget,
                            ) {
                                Ok(neighbors) => neighbors,
                                Err(err) => {
                                    merge_execution(&mut execution, stop_execution(&err, budget));
                                    stopped = true;
                                    break 'expand;
                                }
                            };
                            if let Err(err) = self.record_neighbors(
                                snapshot,
                                &current_def,
                                depth,
                                effective,
                                max_core,
                                max_boundary,
                                neighbors,
                                &mut core_set,
                                &mut boundary_set,
                                &mut edges,
                                &mut queue,
                                &mut cap_tracker,
                                budget,
                            ) {
                                merge_execution(&mut execution, stop_execution(&err, budget));
                                stopped = true;
                                break 'expand;
                            }
                            if depth < effective {
                                hierarchy_depth =
                                    Some(hierarchy_depth.map_or(effective, |d| d.max(effective)));
                            }
                        }
                    }
                    FocusStrategy::OutgoingCalls { .. }
                    | FocusStrategy::SameClassRefs
                    | FocusStrategy::ExternalSymbols => {
                        if ran_cp_scan {
                            continue;
                        }
                        ran_cp_scan = true;
                        let need_outgoing =
                            outgoing_strat_depth.is_some_and(|effective| depth <= effective);
                        let need_same_class = want_same_class_refs;
                        let need_external = want_external_symbols;
                        if need_outgoing || need_same_class || need_external {
                            let merged = match self.collect_cp_and_method_refs(
                                snapshot,
                                &current_def,
                                &facts,
                                &window.seed,
                                depth == 0,
                                need_outgoing,
                                need_same_class,
                                need_external,
                                budget,
                            ) {
                                Ok(merged) => merged,
                                Err(err) => {
                                    merge_execution(&mut execution, stop_execution(&err, budget));
                                    stopped = true;
                                    break 'expand;
                                }
                            };
                            for edge in merged.same_class_edges {
                                edges.insert(edge);
                            }
                            for sym in merged.external_symbols {
                                external_symbols.insert(sym);
                            }
                            if need_same_class && !is_member_scoped {
                                same_class_refs_ran = true;
                            }
                            if need_external && !is_member_scoped {
                                external_symbols_ran = true;
                            }
                            if need_outgoing {
                                let effective = outgoing_strat_depth
                                    .expect("outgoing depth present when need_outgoing is true");
                                if let Err(err) = self.record_neighbors(
                                    snapshot,
                                    &current_def,
                                    depth,
                                    effective,
                                    max_core,
                                    max_boundary,
                                    merged.outgoing_neighbors,
                                    &mut core_set,
                                    &mut boundary_set,
                                    &mut edges,
                                    &mut queue,
                                    &mut cap_tracker,
                                    budget,
                                ) {
                                    merge_execution(&mut execution, stop_execution(&err, budget));
                                    stopped = true;
                                    break 'expand;
                                }
                                if depth < effective && !is_member_scoped {
                                    outgoing_depth = Some(
                                        outgoing_depth.map_or(effective, |d| d.max(effective)),
                                    );
                                }
                            }
                        }
                    }
                    FocusStrategy::SamePackage if depth == 0 => {
                        let neighbors = self.collect_same_package_neighbors(&current_def);
                        // Same-package siblings always populate the header-only boundary unless
                        // already in `core_set`.
                        if let Err(err) = self.record_neighbors(
                            snapshot,
                            &current_def,
                            depth,
                            0,
                            max_core,
                            max_boundary,
                            neighbors,
                            &mut core_set,
                            &mut boundary_set,
                            &mut edges,
                            &mut queue,
                            &mut cap_tracker,
                            budget,
                        ) {
                            merge_execution(&mut execution, stop_execution(&err, budget));
                            stopped = true;
                            break 'expand;
                        }
                        same_package_ran = true;
                    }
                    FocusStrategy::IncomingRefs { depth: strat_depth } => {
                        let effective = (*strat_depth).min(max_depth);
                        if depth < effective {
                            let (neighbors, inc_exec, truncated) = match self
                                .collect_incoming_neighbors(
                                    engine,
                                    content,
                                    &current_def,
                                    &window.seed,
                                    depth == 0,
                                    budget,
                                ) {
                                Ok(res) => res,
                                Err(err) => {
                                    merge_execution(&mut execution, stop_execution(&err, budget));
                                    stopped = true;
                                    break 'expand;
                                }
                            };
                            incoming_truncated |= truncated;
                            let inc_complete = matches!(inc_exec, ExecutionReport::Complete { .. });
                            merge_execution(&mut execution, inc_exec);
                            if !inc_complete {
                                stopped = true;
                                break 'expand;
                            }
                            if let Err(err) = self.record_neighbors(
                                snapshot,
                                &current_def,
                                depth,
                                effective,
                                max_core,
                                max_boundary,
                                neighbors,
                                &mut core_set,
                                &mut boundary_set,
                                &mut edges,
                                &mut queue,
                                &mut cap_tracker,
                                budget,
                            ) {
                                merge_execution(&mut execution, stop_execution(&err, budget));
                                stopped = true;
                                break 'expand;
                            }
                            if !is_member_scoped {
                                incoming_depth =
                                    Some(incoming_depth.map_or(effective, |d| d.max(effective)));
                            }
                        }
                    }
                    _ => {}
                }
            }
            expanded_core_set.insert(current_def);
        }

        let mut achieved_layers = ClosureCoverage::default();
        if !stopped && inventory_complete {
            let bounds = cap_tracker.bounds(max_core, max_boundary);
            if let Some(depth) = hierarchy_depth {
                achieved_layers.hierarchy = Some(LayerCoverageState { depth, bounds });
            }
            if let Some(depth) = outgoing_depth {
                achieved_layers.outgoing = Some(LayerCoverageState { depth, bounds });
            }
            if let Some(depth) = incoming_depth
                && !incoming_truncated
            {
                achieved_layers.incoming = Some(LayerCoverageState { depth, bounds });
            }
            if same_package_ran {
                achieved_layers.same_package = Some(LayerCoverageState { depth: 0, bounds });
            }
            if same_class_refs_ran {
                achieved_layers.same_class_refs = Some(LayerCoverageState { depth: 0, bounds });
            }
            if external_symbols_ran {
                achieved_layers.external_symbols = Some(LayerCoverageState { depth: 0, bounds });
            }
        }

        // Keep core and boundary strictly disjoint.
        for core in &core_set {
            boundary_set.remove(core);
        }

        // Selective recovery phase (method-windowed or core-classes only; boundary classes are
        // NEVER decompiled here).
        let mut class_slices = Vec::new();
        let mut method_slices = Vec::new();
        let mut skipped_sibling_methods = 0u64;

        if !stopped {
            match window.recovery {
                FocusRecoveryMode::None => {}
                FocusRecoveryMode::CoreMethodsOnly => {
                    let (slices, skipped, rec_exec) = self.recover_focused_methods(
                        engine, content, snapshot, &core_set, window, budget,
                    )?;
                    let rec_complete = matches!(rec_exec, ExecutionReport::Complete { .. });
                    method_slices = slices;
                    skipped_sibling_methods = skipped;
                    merge_execution(&mut execution, rec_exec);
                    if inventory_complete && rec_complete && !method_slices.is_empty() {
                        achieved_layers.decompiled = true;
                    }
                }
                FocusRecoveryMode::CoreClasses => {
                    let (slices, rec_exec) = self.recover_core_classes(
                        engine,
                        content,
                        &core_set,
                        window,
                        inventory_complete,
                        closed_same_pkg_scope,
                        budget,
                    )?;
                    let rec_complete = matches!(rec_exec, ExecutionReport::Complete { .. });
                    class_slices = slices;
                    merge_execution(&mut execution, rec_exec);
                    if inventory_complete
                        && rec_complete
                        && !core_set.is_empty()
                        && class_slices.len() == core_set.len()
                    {
                        achieved_layers.decompiled = true;
                    }
                }
            }
        }

        let expanded_seeds: Vec<PhysicalDefinitionId> = seed_defs
            .iter()
            .filter(|def| expanded_core_set.contains(*def))
            .cloned()
            .collect();
        let expanded_core_vec: Vec<PhysicalDefinitionId> = expanded_core_set.into_iter().collect();
        let core_vec: Vec<PhysicalDefinitionId> = core_set.into_iter().collect();
        let boundary_vec: Vec<PhysicalDefinitionId> = boundary_set.into_iter().collect();
        let edges_vec: Vec<FocusEdge> = edges.into_iter().collect();
        let external_symbols_vec: Vec<FocusExternalSymbol> = external_symbols.into_iter().collect();
        let achieved_coverage = achieved_layers.mask();
        let achieved_depth = achieved_layers.max_depth();

        // Method/member-scoped seeds MUST NOT pollute class-level hot regions with method-window
        // self-loop edges, external symbols, or class-level `same_class_refs`/`external_symbols`
        // coverage bits.
        let (region_id, promoted) = if !stopped && inventory_complete {
            let observed_edges: Vec<FocusEdge>;
            let edges_for_tracker: &[FocusEdge] = if is_member_scoped {
                observed_edges = edges_vec
                    .iter()
                    .filter(|edge| edge.from != edge.to)
                    .cloned()
                    .collect();
                &observed_edges
            } else {
                &edges_vec
            };
            let external_for_tracker: &[FocusExternalSymbol] = if is_member_scoped {
                &[]
            } else {
                &external_symbols_vec
            };
            match self.tracker.observe_closure(
                &expanded_seeds,
                &expanded_core_vec,
                &boundary_vec,
                edges_for_tracker,
                external_for_tracker,
                achieved_layers,
            ) {
                Some((id, promoted)) => (Some(id), promoted),
                None => (None, false),
            }
        } else {
            (None, false)
        };
        if promoted {
            self.stats.boundary_promotions += 1;
        }
        self.stats.bloom_entries = self.blooms.len() as u64;

        Ok(FocusReport {
            hot_region_hit: false,
            promoted_from_boundary: promoted,
            closure: FocusClosure {
                region_id,
                seed_classes: seed_defs,
                core_classes: core_vec,
                boundary_classes: boundary_vec,
                edges: edges_vec,
                external_symbols: external_symbols_vec,
                depth: achieved_depth,
                coverage_bits: achieved_coverage.bits(),
                coverage_labels: achieved_coverage
                    .labels()
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            },
            class_slices,
            method_slices,
            skipped_sibling_methods,
            execution: with_usage(execution, budget.usage()),
            diagnostics,
            stats: self.stats.clone(),
        })
    }

    /// Materializes a focused hot region (promoting `CoreClasses` recovery) and writes ONLY its
    /// recovered `.java` files + `focus_manifest.json` under `output_dir`.
    pub fn export_hot_region(
        &mut self,
        engine: &Engine,
        content: &[ArtifactSnapshot],
        window: &FocusWindow,
        output_dir: &Path,
        budget: &mut Budget,
    ) -> Result<FocusExportReport> {
        let mut export_window = window.clone();
        if export_window.recovery == FocusRecoveryMode::None {
            export_window.recovery = FocusRecoveryMode::CoreClasses;
        }
        let report = self.focus(engine, content, &export_window, budget)?;
        let sources_dir = output_dir.join("sources");
        fs::create_dir_all(&sources_dir).map_err(|err| Error::Io {
            operation: "focus_export_io".to_owned(),
            message: format!("failed to create focus output directory: {err}"),
        })?;
        let mut files_written = Vec::new();
        for slice in &report.class_slices {
            let rel = format!("{}.java", slice.declared_class);
            let dst = sources_dir.join(&rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|err| Error::Io {
                    operation: "focus_export_io".to_owned(),
                    message: format!("failed to create package directory: {err}"),
                })?;
            }
            fs::write(&dst, &slice.text).map_err(|err| Error::Io {
                operation: "focus_export_io".to_owned(),
                message: format!("failed to write focused source `{rel}`: {err}"),
            })?;
            files_written.push(format!("sources/{rel}"));
        }
        Ok(FocusExportReport {
            output_dir: output_dir.display().to_string(),
            manifest_path: None,
            files_written,
            report,
        })
    }

    fn pin_container_facts(&mut self, handle: ContainerFactsHandle) {
        let cap = self.config.max_pinned_containers;
        if cap == 0 {
            return;
        }
        let origin = handle.origin().clone();
        if let Some(pos) = self
            .pinned_containers
            .iter()
            .position(|(existing, _)| existing == &origin)
        {
            self.pinned_containers.remove(pos);
            self.pinned_containers.push_back((origin, handle));
            return;
        }
        if self.pinned_containers.len() >= cap {
            self.pinned_containers.pop_front();
        }
        self.pinned_containers.push_back((origin, handle));
    }

    fn prepare_class_read(
        &mut self,
        snapshot: &ArtifactSnapshot,
        location: &PhysicalClassLocation,
        budget: &mut Budget,
    ) -> Result<PreparedClassRead> {
        let read = match location {
            PhysicalClassLocation::ArchiveEntry { entry } => {
                snapshot.prepared_class(entry, budget)?
            }
            PhysicalClassLocation::StandaloneRoot { .. } => snapshot.prepared_root_class(budget)?,
        };
        if let Some(handle) = read.container_facts() {
            self.pin_container_facts(handle);
        }
        Ok(read)
    }

    fn cache_header_and_bloom(&mut self, def: &PhysicalDefinitionId, facts: &Arc<ClassFacts>) {
        if self.blooms.len() < self.config.max_bloom_entries && !self.blooms.contains_key(def) {
            let bloom = CpBloom::from_constant_pool(&facts.constant_pool);
            self.blooms.insert(def.clone(), bloom);
            self.blooms_by_location.insert(def.location.clone(), bloom);
        }
        if self.headers.len() < self.config.max_header_entries && !self.headers.contains_key(def) {
            self.headers.insert(def.clone(), Arc::clone(facts));
        }
        if let Some(inv) = self.inventory.as_mut() {
            inv.register_confirmed(def, &facts.this_class);
        }
    }

    fn confirm_location(
        &mut self,
        snapshot: &ArtifactSnapshot,
        location: &PhysicalClassLocation,
        budget: &mut Budget,
    ) -> Result<Option<(PhysicalDefinitionId, Arc<ClassFacts>)>> {
        if self
            .inventory
            .as_ref()
            .is_some_and(|inv| inv.failed_locations.contains(location))
        {
            return Ok(None);
        }
        if let Some(existing_def) = self
            .inventory
            .as_ref()
            .and_then(|inv| inv.confirmed_by_location.get(location))
            .cloned()
        {
            let facts = self.load_header_and_bloom(snapshot, &existing_def, budget)?;
            return Ok(Some((existing_def, facts)));
        }
        budget.charge(CountedBudgetDimension::ClassHeaders, 1)?;
        let read = match self.prepare_class_read(snapshot, location, budget) {
            Ok(read) => read,
            Err(err) if is_stop_error(&err) => return Err(err),
            Err(_) => {
                if let Some(inv) = self.inventory.as_mut() {
                    inv.failed_locations.insert(location.clone());
                }
                return Ok(None);
            }
        };
        let facts = match class_facts_shared(read.bytes(), budget) {
            Ok(facts) => facts,
            Err(err) if is_stop_error(&err) => return Err(err),
            Err(_) => {
                if let Some(inv) = self.inventory.as_mut() {
                    inv.failed_locations.insert(location.clone());
                }
                return Ok(None);
            }
        };
        let def = definition_of_prepared_read(&read);
        self.cache_header_and_bloom(&def, &facts);
        Ok(Some((def, facts)))
    }

    fn ensure_inventory(
        &mut self,
        engine: &Engine,
        snapshot: &ArtifactSnapshot,
        budget: &mut Budget,
    ) -> Result<(ExecutionReport, Vec<Diagnostic>)> {
        if self
            .inventory
            .as_ref()
            .is_some_and(|inv| inv.listing_complete)
        {
            return Ok((
                ExecutionReport::Complete {
                    usage: budget.usage(),
                },
                Vec::new(),
            ));
        }
        let (mut inv, exec, diags) =
            SnapshotClassInventory::build(engine, snapshot, &self.environment, budget)?;
        if let Some(prev) = self.inventory.take() {
            inv.merge_prior_confirmations(prev);
        }
        self.inventory = Some(inv);
        Ok((exec, diags))
    }

    fn resolve_definitions_for_name(
        &mut self,
        snapshot: &ArtifactSnapshot,
        internal_name: &JvmBytes,
        budget: &mut Budget,
    ) -> Result<Vec<PhysicalDefinitionId>> {
        let candidate_locs = self
            .inventory
            .as_ref()
            .map(|inv| inv.candidate_locations_for_name(internal_name))
            .unwrap_or_default();

        let mut out: Vec<PhysicalDefinitionId> = Vec::new();
        let mut seen: BTreeSet<PhysicalDefinitionId> = BTreeSet::new();

        for loc in candidate_locs {
            if let Some((def, matches_name)) = self.inventory.as_ref().and_then(|inv| {
                let def = inv.confirmed_by_location.get(&loc)?;
                let meta = inv.confirmed_by_def.get(def)?;
                Some((def.clone(), meta.this_class.raw() == internal_name))
            }) {
                if matches_name && seen.insert(def.clone()) {
                    out.push(def);
                }
                continue;
            }
            if let Some((def, facts)) = self.confirm_location(snapshot, &loc, budget)?
                && facts.this_class.raw() == internal_name
                && seen.insert(def.clone())
            {
                out.push(def);
            }
        }

        if let Some(confirmed) = self
            .inventory
            .as_ref()
            .and_then(|inv| inv.confirmed_by_name.get(internal_name))
            .cloned()
        {
            for def in confirmed {
                if seen.insert(def.clone()) {
                    out.push(def);
                }
            }
        }

        Ok(out)
    }

    fn resolve_seed_definitions(
        &mut self,
        snapshot: &ArtifactSnapshot,
        seed: &FocusSeed,
        budget: &mut Budget,
    ) -> Result<Vec<PhysicalDefinitionId>> {
        if self.inventory.is_none() {
            return Ok(Vec::new());
        }
        match seed {
            FocusSeed::ClassName { internal_name } => {
                self.resolve_definitions_for_name(snapshot, internal_name, budget)
            }
            FocusSeed::ClassDefinition { definition } => {
                let in_scope = self
                    .inventory
                    .as_ref()
                    .is_some_and(|inv| inv.candidate_locations.contains(&definition.location));
                if !in_scope {
                    return Ok(Vec::new());
                }
                if let Some(confirmed_def) = self
                    .inventory
                    .as_ref()
                    .and_then(|inv| inv.confirmed_by_location.get(&definition.location))
                    .cloned()
                {
                    return Ok(if confirmed_def == *definition {
                        vec![confirmed_def]
                    } else {
                        Vec::new()
                    });
                }
                match self.confirm_location(snapshot, &definition.location, budget)? {
                    Some((confirmed_def, _)) if confirmed_def == *definition => {
                        Ok(vec![confirmed_def])
                    }
                    _ => Ok(Vec::new()),
                }
            }
            FocusSeed::Method { owner, .. } => {
                self.resolve_definitions_for_name(snapshot, owner, budget)
            }
            FocusSeed::Symbol { symbol } => match symbol {
                SymbolRef::Class { owner }
                | SymbolRef::Field { owner, .. }
                | SymbolRef::Method { owner, .. } => {
                    self.resolve_definitions_for_name(snapshot, owner, budget)
                }
            },
        }
    }

    fn ergonomic_import_scope_closed(
        &self,
        content: &[ArtifactSnapshot],
        snapshot: &ArtifactSnapshot,
        inventory_complete: bool,
    ) -> bool {
        inventory_complete
            && content.len() == 1
            && snapshot.kind() == ArtifactKind::Zip
            && self.environment.scope == PhysicalScope::SnapshotAll
            && matches!(self.environment.policy, EnvironmentPolicy::PlainJar)
    }

    fn try_hot_region_fast_path(
        &mut self,
        seed_defs: &[PhysicalDefinitionId],
        window: &FocusWindow,
        closed_same_pkg_scope: bool,
        execution: &ExecutionReport,
        diagnostics: &[Diagnostic],
    ) -> Option<FocusReport> {
        let requests_outgoing = window
            .strategies
            .iter()
            .any(|s| matches!(s, FocusStrategy::OutgoingCalls { .. }));
        let requests_same_class_refs = window
            .strategies
            .iter()
            .any(|s| matches!(s, FocusStrategy::SameClassRefs));
        let requests_external_symbols = window
            .strategies
            .iter()
            .any(|s| matches!(s, FocusStrategy::ExternalSymbols));
        // Member-scoped seeds must bypass class-level hot-region edge/symbol reuse when requesting
        // member-sensitive strategies so unrelated sibling methods' edges/symbols are never mixed
        // into a single-method response.
        if is_member_scoped_seed(&window.seed)
            && (requests_outgoing || requests_same_class_refs || requests_external_symbols)
        {
            return None;
        }

        let first_hit = self.tracker.boundary_hit(&seed_defs[0])?;
        if !first_hit.in_core {
            return None;
        }
        let region_id = first_hit.region_id;
        // Every seed must belong to this warm region's core.
        let region = self.tracker.region_by_id(&region_id)?;
        if !seed_defs
            .iter()
            .all(|def| region.core_classes.contains(def))
        {
            return None;
        }
        if !region.satisfies_window(
            &window.strategies,
            window.recovery,
            window.budget.max_depth,
            window.budget.max_core_classes,
            window.budget.max_boundary_classes,
        ) {
            return None;
        }

        // Verify requested recovery slices are already cached for this `(target, style)`.
        let mut class_slices = Vec::new();
        let mut method_slices = Vec::new();
        match window.recovery {
            FocusRecoveryMode::None => {}
            FocusRecoveryMode::CoreClasses => {
                for def in &region.core_classes {
                    let key = (
                        def.clone(),
                        window.source_target,
                        window.style,
                        closed_same_pkg_scope,
                    );
                    let rep = self.recovered_classes.get(&key)?;
                    let declared_class = self
                        .inventory
                        .as_ref()
                        .and_then(|inv| inv.declared_name_of(def))
                        .unwrap_or_else(|| "Unknown".to_owned());
                    class_slices.push(FocusClassSlice {
                        definition: def.clone(),
                        declared_class,
                        has_quote: rep.text.contains("@bytecode"),
                        text: rep.text.clone(),
                    });
                }
            }
            FocusRecoveryMode::CoreMethodsOnly => {
                let target_methods =
                    self.matching_method_ids_for_window(&region.core_classes, window)?;
                if target_methods.is_empty() {
                    return None;
                }
                for (method_id, name, descriptor) in target_methods {
                    let rec = self
                        .recovered_methods
                        .get(&(method_id.clone(), window.source_target))?;
                    method_slices.push(FocusMethodSlice {
                        method: method_id,
                        name,
                        descriptor,
                        quality: rec.recovery().quality,
                        has_quote: rec.recovery().text.contains("@bytecode"),
                        text: rec.recovery().text.clone(),
                    });
                }
            }
        }

        let mut reported_coverage = region.coverage();
        let edges: Vec<FocusEdge> = if requests_same_class_refs {
            region.edges.iter().cloned().collect()
        } else {
            reported_coverage = reported_coverage.without(RegionCoverage::SAME_CLASS_REFS);
            region
                .edges
                .iter()
                .filter(|edge| edge.from != edge.to)
                .cloned()
                .collect()
        };
        let external_symbols: Vec<FocusExternalSymbol> = if requests_external_symbols {
            region.external_symbols.iter().cloned().collect()
        } else {
            reported_coverage = reported_coverage.without(RegionCoverage::EXTERNAL_SYMBOLS);
            Vec::new()
        };
        let closure = FocusClosure {
            region_id: Some(region.id.clone()),
            seed_classes: seed_defs.to_vec(),
            core_classes: region.core_classes.iter().cloned().collect(),
            boundary_classes: region.boundary_classes.iter().cloned().collect(),
            edges,
            external_symbols,
            depth: region.depth(),
            coverage_bits: reported_coverage.bits(),
            coverage_labels: reported_coverage
                .labels()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };

        self.stats.hot_region_hits += 1;
        Some(FocusReport {
            hot_region_hit: true,
            promoted_from_boundary: false,
            closure,
            class_slices,
            method_slices,
            skipped_sibling_methods: 0,
            execution: execution.clone(),
            diagnostics: diagnostics.to_vec(),
            stats: self.stats.clone(),
        })
    }

    fn load_header_and_bloom(
        &mut self,
        snapshot: &ArtifactSnapshot,
        def: &PhysicalDefinitionId,
        budget: &mut Budget,
    ) -> Result<Arc<ClassFacts>> {
        if let Some(existing) = self.headers.get(def) {
            let facts = Arc::clone(existing);
            self.cache_header_and_bloom(def, &facts);
            return Ok(facts);
        }
        budget.charge(CountedBudgetDimension::ClassHeaders, 1)?;
        let read = self.prepare_class_read(snapshot, &def.location, budget)?;
        let facts = class_facts_shared(read.bytes(), budget)?;
        self.cache_header_and_bloom(def, &facts);
        Ok(facts)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_resolved_neighbor(
        &mut self,
        snapshot: &ArtifactSnapshot,
        current_def: &PhysicalDefinitionId,
        target_def: PhysicalDefinitionId,
        kind: FocusEdgeKind,
        member: Option<String>,
        is_incoming: bool,
        next_depth: u32,
        can_promote_core: bool,
        max_core: usize,
        max_boundary: usize,
        already_materialized: bool,
        core_set: &mut BTreeSet<PhysicalDefinitionId>,
        boundary_set: &mut BTreeSet<PhysicalDefinitionId>,
        edges: &mut BTreeSet<FocusEdge>,
        queue: &mut VecDeque<(PhysicalDefinitionId, u32)>,
        cap_tracker: &mut ExpansionCapTracker,
        budget: &mut Budget,
    ) -> Result<()> {
        if target_def == *current_def {
            return Ok(());
        }
        let (from, to) = if is_incoming {
            (target_def.clone(), current_def.clone())
        } else {
            (current_def.clone(), target_def.clone())
        };
        edges.insert(FocusEdge {
            from,
            to,
            kind,
            member,
        });
        if core_set.contains(&target_def) {
            return Ok(());
        }
        if can_promote_core && core_set.len() < max_core {
            boundary_set.remove(&target_def);
            core_set.insert(target_def.clone());
            cap_tracker.observe_core_len(core_set.len());
            queue.push_back((target_def, next_depth));
        } else {
            if can_promote_core && core_set.len() >= max_core {
                cap_tracker.core_capped = true;
            }
            if !boundary_set.contains(&target_def) {
                if boundary_set.len() < max_boundary {
                    // Header-only boundary materialization: builds ClassFacts + CpBloom without
                    // decoding any method bodies.
                    if already_materialized {
                        boundary_set.insert(target_def);
                        cap_tracker.observe_boundary_len(boundary_set.len());
                        self.stats.boundary_headers_materialized += 1;
                    } else {
                        match self.load_header_and_bloom(snapshot, &target_def, budget) {
                            Ok(_) => {
                                boundary_set.insert(target_def);
                                cap_tracker.observe_boundary_len(boundary_set.len());
                                self.stats.boundary_headers_materialized += 1;
                            }
                            Err(err) if is_stop_error(&err) => return Err(err),
                            Err(_) => {}
                        }
                    }
                } else {
                    cap_tracker.boundary_capped = true;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn record_neighbors(
        &mut self,
        snapshot: &ArtifactSnapshot,
        current_def: &PhysicalDefinitionId,
        current_depth: u32,
        effective_depth: u32,
        max_core: usize,
        max_boundary: usize,
        neighbors: Vec<FocusNeighborCandidate>,
        core_set: &mut BTreeSet<PhysicalDefinitionId>,
        boundary_set: &mut BTreeSet<PhysicalDefinitionId>,
        edges: &mut BTreeSet<FocusEdge>,
        queue: &mut VecDeque<(PhysicalDefinitionId, u32)>,
        cap_tracker: &mut ExpansionCapTracker,
        budget: &mut Budget,
    ) -> Result<()> {
        let next_depth = current_depth + 1;
        let can_promote_core = next_depth <= effective_depth;
        for candidate in neighbors {
            let FocusNeighborCandidate {
                target,
                kind,
                member,
                is_incoming,
            } = candidate;
            match target {
                FocusNeighborTarget::Confirmed(target_def) => {
                    self.record_resolved_neighbor(
                        snapshot,
                        current_def,
                        target_def,
                        kind,
                        member,
                        is_incoming,
                        next_depth,
                        can_promote_core,
                        max_core,
                        max_boundary,
                        false,
                        core_set,
                        boundary_set,
                        edges,
                        queue,
                        cap_tracker,
                        budget,
                    )?;
                }
                FocusNeighborTarget::ByName(raw_name) => {
                    let candidate_locs = self
                        .inventory
                        .as_ref()
                        .map(|inv| inv.candidate_locations_for_name(&raw_name))
                        .unwrap_or_default();
                    let mut seen_defs: BTreeSet<PhysicalDefinitionId> = BTreeSet::new();

                    for loc in candidate_locs {
                        let has_capacity = has_neighbor_capacity(
                            can_promote_core,
                            core_set,
                            max_core,
                            boundary_set,
                            max_boundary,
                        );
                        if let Some((def, matches_name)) = self.inventory.as_ref().and_then(|inv| {
                            let def = inv.confirmed_by_location.get(&loc)?;
                            let meta = inv.confirmed_by_def.get(def)?;
                            Some((def.clone(), meta.this_class.raw() == &raw_name))
                        }) {
                            if matches_name && seen_defs.insert(def.clone()) {
                                if has_capacity
                                    || core_set.contains(&def)
                                    || boundary_set.contains(&def)
                                {
                                    self.record_resolved_neighbor(
                                        snapshot,
                                        current_def,
                                        def,
                                        kind,
                                        member.clone(),
                                        is_incoming,
                                        next_depth,
                                        can_promote_core,
                                        max_core,
                                        max_boundary,
                                        false,
                                        core_set,
                                        boundary_set,
                                        edges,
                                        queue,
                                        cap_tracker,
                                        budget,
                                    )?;
                                } else {
                                    cap_tracker.mark_skipped_capacity(
                                        can_promote_core,
                                        core_set.len(),
                                        max_core,
                                        boundary_set.len(),
                                        max_boundary,
                                    );
                                }
                            }
                            continue;
                        }
                        if !has_capacity {
                            let is_failed = self
                                .inventory
                                .as_ref()
                                .is_some_and(|inv| inv.failed_locations.contains(&loc));
                            if !is_failed {
                                cap_tracker.mark_skipped_capacity(
                                    can_promote_core,
                                    core_set.len(),
                                    max_core,
                                    boundary_set.len(),
                                    max_boundary,
                                );
                            }
                            continue;
                        }
                        if let Some((def, facts)) = self.confirm_location(snapshot, &loc, budget)?
                            && facts.this_class.raw() == &raw_name
                            && seen_defs.insert(def.clone())
                        {
                            self.record_resolved_neighbor(
                                snapshot,
                                current_def,
                                def,
                                kind,
                                member.clone(),
                                is_incoming,
                                next_depth,
                                can_promote_core,
                                max_core,
                                max_boundary,
                                true,
                                core_set,
                                boundary_set,
                                edges,
                                queue,
                                cap_tracker,
                                budget,
                            )?;
                        }
                    }

                    if let Some(confirmed) = self
                        .inventory
                        .as_ref()
                        .and_then(|inv| inv.confirmed_by_name.get(&raw_name))
                        .cloned()
                    {
                        for def in confirmed {
                            let has_capacity = has_neighbor_capacity(
                                can_promote_core,
                                core_set,
                                max_core,
                                boundary_set,
                                max_boundary,
                            );
                            if seen_defs.insert(def.clone()) {
                                if has_capacity
                                    || core_set.contains(&def)
                                    || boundary_set.contains(&def)
                                {
                                    self.record_resolved_neighbor(
                                        snapshot,
                                        current_def,
                                        def,
                                        kind,
                                        member.clone(),
                                        is_incoming,
                                        next_depth,
                                        can_promote_core,
                                        max_core,
                                        max_boundary,
                                        false,
                                        core_set,
                                        boundary_set,
                                        edges,
                                        queue,
                                        cap_tracker,
                                        budget,
                                    )?;
                                } else {
                                    cap_tracker.mark_skipped_capacity(
                                        can_promote_core,
                                        core_set.len(),
                                        max_core,
                                        boundary_set.len(),
                                        max_boundary,
                                    );
                                }
                            }
                        }
                    }
                }
                FocusNeighborTarget::ByPackageLocation {
                    location,
                    expected_package,
                } => {
                    let has_capacity = has_neighbor_capacity(
                        can_promote_core,
                        core_set,
                        max_core,
                        boundary_set,
                        max_boundary,
                    );
                    if let Some((def, matches_pkg)) = self.inventory.as_ref().and_then(|inv| {
                        let def = inv.confirmed_by_location.get(&location)?;
                        let meta = inv.confirmed_by_def.get(def)?;
                        let pkg = package_prefix_bytes(&meta.this_class.raw().0);
                        Some((def.clone(), pkg == expected_package.0.as_slice()))
                    }) {
                        if matches_pkg {
                            if has_capacity
                                || core_set.contains(&def)
                                || boundary_set.contains(&def)
                            {
                                self.record_resolved_neighbor(
                                    snapshot,
                                    current_def,
                                    def,
                                    kind,
                                    member,
                                    is_incoming,
                                    next_depth,
                                    can_promote_core,
                                    max_core,
                                    max_boundary,
                                    false,
                                    core_set,
                                    boundary_set,
                                    edges,
                                    queue,
                                    cap_tracker,
                                    budget,
                                )?;
                            } else {
                                cap_tracker.mark_skipped_capacity(
                                    can_promote_core,
                                    core_set.len(),
                                    max_core,
                                    boundary_set.len(),
                                    max_boundary,
                                );
                            }
                        }
                        continue;
                    }
                    if !has_capacity {
                        let is_failed = self
                            .inventory
                            .as_ref()
                            .is_some_and(|inv| inv.failed_locations.contains(&location));
                        if !is_failed {
                            cap_tracker.mark_skipped_capacity(
                                can_promote_core,
                                core_set.len(),
                                max_core,
                                boundary_set.len(),
                                max_boundary,
                            );
                        }
                        continue;
                    }
                    if let Some((def, facts)) =
                        self.confirm_location(snapshot, &location, budget)?
                        && package_prefix_bytes(&facts.this_class.raw().0)
                            == expected_package.0.as_slice()
                    {
                        self.record_resolved_neighbor(
                            snapshot,
                            current_def,
                            def,
                            kind,
                            member,
                            is_incoming,
                            next_depth,
                            can_promote_core,
                            max_core,
                            max_boundary,
                            true,
                            core_set,
                            boundary_set,
                            edges,
                            queue,
                            cap_tracker,
                            budget,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    fn collect_hierarchy_neighbors(
        &mut self,
        snapshot: &ArtifactSnapshot,
        def: &PhysicalDefinitionId,
        facts: &ClassFacts,
        budget: &mut Budget,
    ) -> Result<Vec<FocusNeighborCandidate>> {
        if self.inventory.is_none() {
            return Ok(Vec::new());
        }
        let read = self.prepare_class_read(snapshot, &def.location, budget)?;
        let Some(inv) = self.inventory.as_ref() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        if let Some(super_cls) = &facts.super_class
            && inv.has_candidates_for_name(super_cls.raw())
        {
            out.push(FocusNeighborCandidate {
                target: FocusNeighborTarget::ByName(super_cls.raw().clone()),
                kind: FocusEdgeKind::Extends,
                member: None,
                is_incoming: false,
            });
        }
        for iface in &facts.interfaces {
            if inv.has_candidates_for_name(iface.raw()) {
                out.push(FocusNeighborCandidate {
                    target: FocusNeighborTarget::ByName(iface.raw().clone()),
                    kind: FocusEdgeKind::Implements,
                    member: None,
                    is_incoming: false,
                });
            }
        }
        // Inspect class-level InnerClasses / NestHost / NestMembers / PermittedSubclasses.
        match attribute_facts(
            read.bytes(),
            &facts.attributes,
            &facts.constant_pool,
            budget,
        ) {
            Ok(attrs) => {
                if let Some(host) = attrs.nest_host
                    && inv.has_candidates_for_name(&host)
                {
                    out.push(FocusNeighborCandidate {
                        target: FocusNeighborTarget::ByName(host),
                        kind: FocusEdgeKind::InnerOrNest,
                        member: None,
                        is_incoming: false,
                    });
                }
                for member in attrs.nest_members {
                    if inv.has_candidates_for_name(&member) {
                        out.push(FocusNeighborCandidate {
                            target: FocusNeighborTarget::ByName(member),
                            kind: FocusEdgeKind::InnerOrNest,
                            member: None,
                            is_incoming: false,
                        });
                    }
                }
                for inner in attrs.inner_classes {
                    if let Ok(inner_name) = cp_class_name(&facts.constant_pool, inner.class_index)
                        && inv.has_candidates_for_name(&inner_name)
                    {
                        out.push(FocusNeighborCandidate {
                            target: FocusNeighborTarget::ByName(inner_name),
                            kind: FocusEdgeKind::InnerOrNest,
                            member: None,
                            is_incoming: false,
                        });
                    }
                    if inner.outer_class_index != 0
                        && let Ok(outer_name) =
                            cp_class_name(&facts.constant_pool, inner.outer_class_index)
                        && inv.has_candidates_for_name(&outer_name)
                    {
                        out.push(FocusNeighborCandidate {
                            target: FocusNeighborTarget::ByName(outer_name),
                            kind: FocusEdgeKind::InnerOrNest,
                            member: None,
                            is_incoming: false,
                        });
                    }
                }
                for permitted in attrs.permitted_subclasses {
                    if inv.has_candidates_for_name(&permitted) {
                        out.push(FocusNeighborCandidate {
                            target: FocusNeighborTarget::ByName(permitted),
                            kind: FocusEdgeKind::Permits,
                            member: None,
                            is_incoming: false,
                        });
                    }
                }
            }
            Err(err) if is_stop_error(&err) => return Err(err),
            Err(_) => {}
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_cp_and_method_refs(
        &mut self,
        snapshot: &ArtifactSnapshot,
        def: &PhysicalDefinitionId,
        facts: &ClassFacts,
        seed: &FocusSeed,
        is_seed_depth: bool,
        need_outgoing: bool,
        need_same_class: bool,
        need_external: bool,
        budget: &mut Budget,
    ) -> Result<MergedCpRefs> {
        if self.inventory.is_none() {
            return Ok(MergedCpRefs::default());
        }
        let mut out = MergedCpRefs::default();
        let this_class = facts.this_class.raw();
        let method_filter = if is_seed_depth {
            match seed {
                FocusSeed::Method {
                    name, descriptor, ..
                } => Some((name, descriptor.as_ref())),
                FocusSeed::Symbol {
                    symbol:
                        SymbolRef::Method {
                            name, descriptor, ..
                        },
                } => Some((name, Some(descriptor))),
                _ => None,
            }
        } else {
            None
        };

        // Method-windowed discovery: decode ONLY the focused method(s)' `Code` attribute ONCE and
        // emit outgoing neighbors, same-class refs, and external symbols in a single pass.
        if let Some((name, descriptor)) = method_filter {
            let read = self.prepare_class_read(snapshot, &def.location, budget)?;
            let Some(inv) = self.inventory.as_ref() else {
                return Ok(MergedCpRefs::default());
            };
            let mut cp_by_index: HashMap<u16, &CpEntryKind> = HashMap::new();
            for entry in &facts.constant_pool {
                cp_by_index.insert(entry.index, &entry.kind);
            }
            let mut code_reader: Option<ClassCodeReader<'_>> = None;
            for method in &facts.methods {
                if method.name.raw() != name {
                    continue;
                }
                if let Some(desc) = descriptor
                    && method.descriptor.raw() != desc
                {
                    continue;
                }
                if code_reader.is_none() {
                    match ClassCodeReader::open(read.bytes(), budget) {
                        Ok(reader) => code_reader = Some(reader),
                        Err(err) if is_stop_error(&err) => return Err(err),
                        Err(_) => return Ok(out),
                    }
                }
                let code = match code_reader
                    .as_ref()
                    .expect("code reader initialized on first matching method")
                    .method_code(method, budget)
                {
                    Ok(code) => code,
                    Err(err) if is_stop_error(&err) => return Err(err),
                    Err(_) => continue,
                };
                for insn in &code.instructions {
                    if let Some(idx) = insn.constant_pool_index
                        && let Some(kind) = cp_by_index.get(&idx)
                    {
                        collect_cp_ref_entry(
                            inv,
                            def,
                            this_class,
                            kind,
                            need_outgoing,
                            need_same_class,
                            need_external,
                            &mut out,
                        );
                    }
                }
            }
            return Ok(out);
        }

        // Class-level discovery: single O(CP entries) scan over the already-parsed constant pool
        // with ZERO bytecode decoding.
        let Some(inv) = self.inventory.as_ref() else {
            return Ok(MergedCpRefs::default());
        };
        for entry in &facts.constant_pool {
            collect_cp_ref_entry(
                inv,
                def,
                this_class,
                &entry.kind,
                need_outgoing,
                need_same_class,
                need_external,
                &mut out,
            );
        }
        Ok(out)
    }

    fn collect_same_package_neighbors(
        &self,
        def: &PhysicalDefinitionId,
    ) -> Vec<FocusNeighborCandidate> {
        let Some(inv) = self.inventory.as_ref() else {
            return Vec::new();
        };
        let Some(raw) = inv.raw_name_of(def) else {
            return Vec::new();
        };
        let pkg = JvmBytes(package_prefix_bytes(&raw.0).to_vec());
        let mut out = Vec::new();
        let mut emitted_locs: HashSet<&PhysicalClassLocation> = HashSet::new();
        emitted_locs.insert(&def.location);

        if let Some(indices) = inv.by_candidate_package.get(&pkg) {
            for &idx in indices {
                let loc = &inv.candidates[idx];
                if emitted_locs.insert(loc) {
                    out.push(FocusNeighborCandidate {
                        target: FocusNeighborTarget::ByPackageLocation {
                            location: loc.clone(),
                            expected_package: pkg.clone(),
                        },
                        kind: FocusEdgeKind::ReferencesType,
                        member: None,
                        is_incoming: false,
                    });
                }
            }
        }

        // Include any already-confirmed class whose verified `this_class` belongs to `pkg`
        // (for example, a standalone class or path-mismatched entry confirmed earlier).
        let extra_confirmed: BTreeSet<&PhysicalDefinitionId> = inv
            .confirmed_by_def
            .iter()
            .filter_map(|(other_def, meta)| {
                if package_prefix_bytes(&meta.this_class.raw().0) == pkg.0.as_slice()
                    && !emitted_locs.contains(&other_def.location)
                {
                    Some(other_def)
                } else {
                    None
                }
            })
            .collect();
        for other_def in extra_confirmed {
            out.push(FocusNeighborCandidate {
                target: FocusNeighborTarget::ByPackageLocation {
                    location: other_def.location.clone(),
                    expected_package: pkg.clone(),
                },
                kind: FocusEdgeKind::ReferencesType,
                member: None,
                is_incoming: false,
            });
        }

        out
    }

    fn collect_incoming_neighbors(
        &mut self,
        engine: &Engine,
        content: &[ArtifactSnapshot],
        def: &PhysicalDefinitionId,
        seed: &FocusSeed,
        is_seed_depth: bool,
        budget: &mut Budget,
    ) -> Result<(Vec<FocusNeighborCandidate>, ExecutionReport, bool)> {
        let consumers = ConsumerSchema::new(
            1,
            [
                ConsumerKind::Invocation,
                ConsumerKind::Field,
                ConsumerKind::Type,
                ConsumerKind::Exception,
                ConsumerKind::Signature,
                ConsumerKind::InnerNest,
                ConsumerKind::Bootstrap,
            ],
        );
        let (items, inc_execution, truncated) = if is_seed_depth
            && let FocusSeed::Method {
                owner,
                name,
                descriptor: Some(descriptor),
            } = seed
        {
            let req = QueryRequest {
                relation: QueryRelation::MentionsSymbol,
                target: QueryTarget::Symbol {
                    value: SymbolRef::Method {
                        owner: owner.clone(),
                        name: name.clone(),
                        descriptor: descriptor.clone(),
                    },
                },
                physical: PhysicalView {
                    snapshot: self.environment.snapshot.clone(),
                    scope: self.environment.scope.clone(),
                },
                consumers,
                max_items: 256,
                cursor: None,
            };
            let query_res = self.focus_query(engine, content, &req, budget)?;
            (
                query_res.report.items,
                query_res.report.execution,
                query_res.report.page.has_more,
            )
        } else {
            let filter = if is_seed_depth
                && let FocusSeed::Method {
                    owner,
                    name,
                    descriptor: None,
                } = seed
            {
                CandidateFilter::SignaturePolymorphic {
                    owner: owner.clone(),
                    name: name.clone(),
                }
            } else {
                let Some(owner) = self
                    .inventory
                    .as_ref()
                    .and_then(|inv| inv.raw_name_of(def).cloned())
                else {
                    return Ok((
                        Vec::new(),
                        ExecutionReport::Complete {
                            usage: budget.usage(),
                        },
                        true,
                    ));
                };
                CandidateFilter::Owner { owner }
            };
            let mut inc_execution = ExecutionReport::Complete {
                usage: budget.usage(),
            };
            if self.config.auto_warm_bloom_on_query
                && !self.bloom_warmed_complete
                && self.blooms.len() < self.config.max_bloom_entries
            {
                let warm = self.warm_bloom(engine, content, budget)?;
                merge_execution(&mut inc_execution, warm.execution);
                if !matches!(inc_execution, ExecutionReport::Complete { .. }) {
                    return Ok((Vec::new(), inc_execution, true));
                }
            }
            let snapshot = find_snapshot(content, &self.environment.snapshot)?;
            let mut passed = 0u64;
            let mut pruned = 0u64;
            let blooms_by_location = &self.blooms_by_location;
            let filter_ref = &filter;
            let scan = scan_candidates_with_prefilter(
                snapshot,
                &self.environment.scope,
                &consumers,
                filter.clone(),
                256,
                budget,
                &mut |location| {
                    if let Some(bloom) = blooms_by_location.get(location)
                        && !filter_ref.may_match_bloom(bloom)
                    {
                        pruned += 1;
                        return false;
                    }
                    passed += 1;
                    true
                },
            )?;
            self.stats.bloom_passed_classes += passed;
            self.stats.bloom_pruned_classes += pruned;
            merge_execution(&mut inc_execution, scan.execution);
            (scan.items, inc_execution, scan.has_more)
        };
        let mut seen: BTreeSet<PhysicalDefinitionId> = BTreeSet::new();
        let mut out = Vec::new();
        for item in items {
            let caller_def = match item.source.location {
                jarde_reader::model::Location::Code { method, .. } => Some(method.owner),
                jarde_reader::model::Location::ClassOffset { definition, .. } => Some(definition),
                jarde_reader::model::Location::Attribute { owner, .. } => Some(owner),
                _ => None,
            };
            if let Some(caller) = caller_def
                && seen.insert(caller.clone())
            {
                out.push(FocusNeighborCandidate {
                    target: FocusNeighborTarget::Confirmed(caller),
                    kind: FocusEdgeKind::IncomingRef,
                    member: None,
                    is_incoming: true,
                });
            }
        }
        Ok((out, inc_execution, truncated))
    }

    fn matching_method_ids_for_window(
        &self,
        core_classes: &BTreeSet<PhysicalDefinitionId>,
        window: &FocusWindow,
    ) -> Option<Vec<(PhysicalMethodId, String, String)>> {
        let mut matched = Vec::new();
        for def in core_classes {
            let facts = self.headers.get(def)?;
            for method in &facts.methods {
                let keep = match &window.seed {
                    FocusSeed::Method {
                        owner,
                        name,
                        descriptor,
                    } => {
                        let owner_matches = self
                            .inventory
                            .as_ref()
                            .and_then(|inv| inv.raw_name_of(def))
                            .is_some_and(|raw| raw == owner);
                        owner_matches
                            && method.name.raw() == name
                            && descriptor
                                .as_ref()
                                .is_none_or(|d| method.descriptor.raw() == d)
                    }
                    FocusSeed::Symbol {
                        symbol:
                            SymbolRef::Method {
                                owner,
                                name,
                                descriptor,
                            },
                    } => {
                        let owner_matches = self
                            .inventory
                            .as_ref()
                            .and_then(|inv| inv.raw_name_of(def))
                            .is_some_and(|raw| raw == owner);
                        owner_matches
                            && method.name.raw() == name
                            && method.descriptor.raw() == descriptor
                    }
                    _ => true,
                };
                if keep {
                    let name_str = String::from_utf8_lossy(&method.name.raw().0).into_owned();
                    let desc_str = String::from_utf8_lossy(&method.descriptor.raw().0).into_owned();
                    matched.push((
                        PhysicalMethodId {
                            owner: def.clone(),
                            name: method.name.raw().clone(),
                            descriptor: method.descriptor.raw().clone(),
                        },
                        name_str,
                        desc_str,
                    ));
                }
            }
        }
        Some(matched)
    }

    fn recover_focused_methods(
        &mut self,
        engine: &Engine,
        content: &[ArtifactSnapshot],
        snapshot: &ArtifactSnapshot,
        core_classes: &BTreeSet<PhysicalDefinitionId>,
        window: &FocusWindow,
        budget: &mut Budget,
    ) -> Result<(Vec<FocusMethodSlice>, u64, ExecutionReport)> {
        let mut slices = Vec::new();
        let mut skipped_siblings = 0u64;
        let mut execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };

        for def in core_classes {
            let facts = match self.load_header_and_bloom(snapshot, def, budget) {
                Ok(facts) => facts,
                Err(err) if is_stop_error(&err) => {
                    merge_execution(&mut execution, stop_execution(&err, budget));
                    return Ok((slices, skipped_siblings, execution));
                }
                Err(err) => return Err(err),
            };
            let total_methods = facts.methods.len() as u64;
            let mut matched_here = 0u64;
            for method in &facts.methods {
                let keep = match &window.seed {
                    FocusSeed::Method {
                        owner,
                        name,
                        descriptor,
                    } => {
                        let owner_matches = self
                            .inventory
                            .as_ref()
                            .and_then(|inv| inv.raw_name_of(def))
                            .is_some_and(|raw| raw == owner);
                        owner_matches
                            && method.name.raw() == name
                            && descriptor
                                .as_ref()
                                .is_none_or(|d| method.descriptor.raw() == d)
                    }
                    FocusSeed::Symbol {
                        symbol:
                            SymbolRef::Method {
                                owner,
                                name,
                                descriptor,
                            },
                    } => {
                        let owner_matches = self
                            .inventory
                            .as_ref()
                            .and_then(|inv| inv.raw_name_of(def))
                            .is_some_and(|raw| raw == owner);
                        owner_matches
                            && method.name.raw() == name
                            && method.descriptor.raw() == descriptor
                    }
                    _ => true,
                };
                if !keep {
                    continue;
                }
                matched_here += 1;
                let method_id = PhysicalMethodId {
                    owner: def.clone(),
                    name: method.name.raw().clone(),
                    descriptor: method.descriptor.raw().clone(),
                };
                let name_str = String::from_utf8_lossy(&method.name.raw().0).into_owned();
                let desc_str = String::from_utf8_lossy(&method.descriptor.raw().0).into_owned();
                let key = (method_id.clone(), window.source_target);
                if let Some(cached) = self.recovered_methods.get(&key) {
                    slices.push(FocusMethodSlice {
                        method: method_id,
                        name: name_str,
                        descriptor: desc_str,
                        quality: cached.recovery().quality,
                        has_quote: cached.recovery().text.contains("@bytecode"),
                        text: cached.recovery().text.clone(),
                    });
                    continue;
                }
                let resolved_env = if let Some(env) = self.resolved_environment.as_ref() {
                    env.clone()
                } else {
                    let built = self.environment.build(content)?;
                    self.resolved_environment = Some(built.clone());
                    built
                };
                let req = MethodAnalysisRequest {
                    environment: resolved_env,
                    method: method_id.clone(),
                    stages: AnalysisStage::ALL.to_vec(),
                };
                match engine.recover_method(content, window.source_target, &req, budget) {
                    Ok(rec) => {
                        let analysis_complete =
                            matches!(rec.analysis().execution, ExecutionReport::Complete { .. });
                        let recovery_complete =
                            matches!(rec.recovery().execution, ExecutionReport::Complete { .. });
                        merge_execution(&mut execution, rec.analysis().execution.clone());
                        merge_execution(&mut execution, rec.recovery().execution.clone());
                        let method_complete = analysis_complete && recovery_complete;
                        if method_complete {
                            self.stats.methods_recovered += 1;
                            if self.recovered_methods.len() < self.config.max_recovered_methods {
                                self.recovered_methods.insert(key, rec.clone());
                            }
                            slices.push(FocusMethodSlice {
                                method: method_id,
                                name: name_str,
                                descriptor: desc_str,
                                quality: rec.recovery().quality,
                                has_quote: rec.recovery().text.contains("@bytecode"),
                                text: rec.recovery().text.clone(),
                            });
                        } else {
                            if rec.recovery().produced() {
                                slices.push(FocusMethodSlice {
                                    method: method_id,
                                    name: name_str,
                                    descriptor: desc_str,
                                    quality: rec.recovery().quality,
                                    has_quote: rec.recovery().text.contains("@bytecode"),
                                    text: rec.recovery().text.clone(),
                                });
                            }
                            return Ok((slices, skipped_siblings, execution));
                        }
                    }
                    Err(err) => {
                        merge_execution(&mut execution, stop_execution(&err, budget));
                        return Ok((slices, skipped_siblings, execution));
                    }
                }
            }
            let skipped = total_methods.saturating_sub(matched_here);
            skipped_siblings += skipped;
            self.stats.methods_skipped_by_window += skipped;
        }
        Ok((slices, skipped_siblings, execution))
    }

    #[allow(clippy::too_many_arguments)]
    fn recover_core_classes(
        &mut self,
        engine: &Engine,
        content: &[ArtifactSnapshot],
        core_classes: &BTreeSet<PhysicalDefinitionId>,
        window: &FocusWindow,
        inventory_complete: bool,
        closed_same_pkg_scope: bool,
        budget: &mut Budget,
    ) -> Result<(Vec<FocusClassSlice>, ExecutionReport)> {
        let mut slices = Vec::new();
        let mut execution = ExecutionReport::Complete {
            usage: budget.usage(),
        };
        let mut same_pkg_cache: BTreeMap<PhysicalDefinitionId, BTreeSet<String>> = BTreeMap::new();
        if closed_same_pkg_scope {
            for def in core_classes {
                if let Some(inv) = self.inventory.as_ref() {
                    same_pkg_cache.insert(def.clone(), inv.same_package_types_for(def));
                }
            }
        }

        for def in core_classes {
            let key = (
                def.clone(),
                window.source_target,
                window.style,
                closed_same_pkg_scope,
            );
            let declared_class = self
                .inventory
                .as_ref()
                .and_then(|inv| inv.declared_name_of(def))
                .unwrap_or_else(|| "Unknown".to_owned());
            if let Some(cached) = self.recovered_classes.get(&key) {
                slices.push(FocusClassSlice {
                    definition: def.clone(),
                    declared_class,
                    has_quote: cached.text.contains("@bytecode"),
                    text: cached.text.clone(),
                });
                continue;
            }
            let req = ClassSourceRequest {
                source_target: window.source_target,
                class: ClassRef::Definition {
                    definition: def.clone(),
                },
                environment: self.environment.clone(),
            };
            match engine.class_source(content, &req, budget) {
                Ok(OperationOutcome::Performed(mut report)) => {
                    let class_complete =
                        matches!(report.execution, ExecutionReport::Complete { .. });
                    merge_execution(&mut execution, report.execution.clone());
                    if class_complete {
                        if window.style == EmissionStyle::Ergonomic {
                            let empty = BTreeSet::new();
                            let same_pkg = closed_same_pkg_scope
                                .then(|| same_pkg_cache.get(def).unwrap_or(&empty));
                            report.text =
                                format_ergonomic_source_with_import_scope(&report.text, same_pkg);
                        }
                        slices.push(FocusClassSlice {
                            definition: def.clone(),
                            declared_class,
                            has_quote: report.text.contains("@bytecode"),
                            text: report.text.clone(),
                        });
                        if (window.style != EmissionStyle::Ergonomic || inventory_complete)
                            && self.recovered_classes.len() < self.config.max_recovered_classes
                        {
                            self.recovered_classes.insert(key, report);
                        }
                    } else {
                        if report.declaration.is_some() {
                            if window.style == EmissionStyle::Ergonomic {
                                let empty = BTreeSet::new();
                                let same_pkg = closed_same_pkg_scope
                                    .then(|| same_pkg_cache.get(def).unwrap_or(&empty));
                                report.text = format_ergonomic_source_with_import_scope(
                                    &report.text,
                                    same_pkg,
                                );
                            }
                            slices.push(FocusClassSlice {
                                definition: def.clone(),
                                declared_class,
                                has_quote: report.text.contains("@bytecode"),
                                text: report.text.clone(),
                            });
                        }
                        break;
                    }
                }
                Ok(OperationOutcome::Ambiguous(_)) => {
                    break;
                }
                Ok(OperationOutcome::Incomplete(incomplete)) => {
                    merge_execution(&mut execution, incomplete.execution);
                    break;
                }
                Err(err) => {
                    merge_execution(&mut execution, stop_execution(&err, budget));
                    break;
                }
            }
        }
        Ok((slices, execution))
    }
}

fn find_snapshot<'a>(
    content: &'a [ArtifactSnapshot],
    id: &jarde_reader::model::SnapshotId,
) -> Result<&'a ArtifactSnapshot> {
    content.iter().find(|snap| snap.id() == id).ok_or_else(|| {
        Error::invalid_input(
            "focus_snapshot_not_found",
            "the focus environment names a snapshot not present in `content`",
        )
    })
}

fn is_stop_error(err: &Error) -> bool {
    matches!(
        err,
        Error::BudgetExceeded { .. } | Error::Cancelled { .. } | Error::Io { .. }
    )
}

fn definition_of_prepared_read(read: &PreparedClassRead) -> PhysicalDefinitionId {
    let variant = match read.location.entry() {
        Some(entry) => physical_variant_for_path(&entry.raw_name.0),
        None => PhysicalVariant::Base,
    };
    PhysicalDefinitionId {
        location: read.location.clone(),
        class_bytes: read.class_bytes.clone(),
        variant,
    }
}

fn has_neighbor_capacity(
    can_promote_core: bool,
    core_set: &BTreeSet<PhysicalDefinitionId>,
    max_core: usize,
    boundary_set: &BTreeSet<PhysicalDefinitionId>,
    max_boundary: usize,
) -> bool {
    (can_promote_core && core_set.len() < max_core) || boundary_set.len() < max_boundary
}

fn record_package_simple_name(
    package_simple_names: &mut HashMap<String, BTreeSet<String>>,
    internal_unicode: &str,
) {
    let (pkg, simple) = match internal_unicode.rsplit_once('/') {
        Some((p, s)) => (p.replace('/', "."), s),
        None => (String::new(), internal_unicode),
    };
    if !simple.is_empty()
        && !simple.contains('$')
        && simple != "module-info"
        && simple != "package-info"
    {
        package_simple_names
            .entry(pkg)
            .or_default()
            .insert(simple.to_owned());
    }
}

fn package_prefix_bytes(internal: &[u8]) -> &[u8] {
    match internal.iter().rposition(|&b| b == b'/') {
        Some(pos) => &internal[..pos],
        None => b"",
    }
}

fn is_member_scoped_seed(seed: &FocusSeed) -> bool {
    matches!(
        seed,
        FocusSeed::Method { .. }
            | FocusSeed::Symbol {
                symbol: SymbolRef::Method { .. } | SymbolRef::Field { .. }
            }
    )
}

fn format_member_label(name: &JvmBytes, descriptor: &JvmBytes) -> String {
    format!(
        "{}:{}",
        String::from_utf8_lossy(&name.0),
        String::from_utf8_lossy(&descriptor.0)
    )
}

/// Normalizes a constant-pool class/owner name before checking whether it belongs to the snapshot
/// or represents an external class symbol:
/// - Plain internal names (`java/lang/String`, `p/Inner`) are returned unchanged.
/// - Array descriptors strip leading `[`:
///   - Reference arrays (`[Lcom/foo/Bar;`, `[[Ljava/lang/String;`) yield the element internal name.
///   - Primitive arrays (`[B`, `[[I`, etc.) and malformed/empty descriptors return `None`.
fn normalize_cp_class_name(raw: &JvmBytes) -> Option<JvmBytes> {
    let bytes = raw.0.as_slice();
    if !bytes.starts_with(b"[") {
        return (!bytes.is_empty()).then(|| raw.clone());
    }
    let trimmed = bytes
        .iter()
        .position(|&b| b != b'[')
        .map(|pos| &bytes[pos..])?;
    if trimmed.len() >= 3 && trimmed[0] == b'L' && trimmed[trimmed.len() - 1] == b';' {
        let inner = &trimmed[1..trimmed.len() - 1];
        (!inner.is_empty()).then(|| JvmBytes(inner.to_vec()))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_cp_ref_entry(
    inv: &SnapshotClassInventory,
    current_def: &PhysicalDefinitionId,
    current_this_class: &JvmBytes,
    kind: &CpEntryKind,
    need_outgoing: bool,
    need_same_class: bool,
    need_external: bool,
    out: &mut MergedCpRefs,
) {
    match kind {
        CpEntryKind::MethodRef {
            owner,
            name,
            descriptor,
            ..
        }
        | CpEntryKind::InterfaceMethodRef {
            owner,
            name,
            descriptor,
            ..
        } => {
            let mut label: Option<String> = None;
            let mut member_label = || {
                label
                    .get_or_insert_with(|| format_member_label(name, descriptor))
                    .clone()
            };
            if need_same_class && owner == current_this_class {
                out.same_class_edges.push(FocusEdge {
                    from: current_def.clone(),
                    to: current_def.clone(),
                    kind: FocusEdgeKind::Calls,
                    member: Some(member_label()),
                });
            }
            if need_outgoing && inv.has_candidates_for_name(owner) {
                out.outgoing_neighbors.push(FocusNeighborCandidate {
                    target: FocusNeighborTarget::ByName(owner.clone()),
                    kind: FocusEdgeKind::Calls,
                    member: Some(member_label()),
                    is_incoming: false,
                });
            }
            if need_external
                && let Some(norm_owner) = normalize_cp_class_name(owner)
                && !inv.is_in_snapshot_for_external(&norm_owner)
            {
                out.external_symbols.push(FocusExternalSymbol {
                    from: current_def.clone(),
                    target_class: String::from_utf8_lossy(&norm_owner.0).into_owned(),
                    kind: FocusEdgeKind::Calls,
                    member: Some(member_label()),
                });
            }
        }
        CpEntryKind::FieldRef {
            owner,
            name,
            descriptor,
            ..
        } => {
            let mut label: Option<String> = None;
            let mut member_label = || {
                label
                    .get_or_insert_with(|| format_member_label(name, descriptor))
                    .clone()
            };
            if need_same_class && owner == current_this_class {
                out.same_class_edges.push(FocusEdge {
                    from: current_def.clone(),
                    to: current_def.clone(),
                    kind: FocusEdgeKind::ReferencesField,
                    member: Some(member_label()),
                });
            }
            if need_outgoing && inv.has_candidates_for_name(owner) {
                out.outgoing_neighbors.push(FocusNeighborCandidate {
                    target: FocusNeighborTarget::ByName(owner.clone()),
                    kind: FocusEdgeKind::ReferencesField,
                    member: Some(member_label()),
                    is_incoming: false,
                });
            }
            if need_external
                && let Some(norm_owner) = normalize_cp_class_name(owner)
                && !inv.is_in_snapshot_for_external(&norm_owner)
            {
                out.external_symbols.push(FocusExternalSymbol {
                    from: current_def.clone(),
                    target_class: String::from_utf8_lossy(&norm_owner.0).into_owned(),
                    kind: FocusEdgeKind::ReferencesField,
                    member: Some(member_label()),
                });
            }
        }
        CpEntryKind::Class { name, .. } => {
            if need_outgoing && inv.has_candidates_for_name(name) {
                out.outgoing_neighbors.push(FocusNeighborCandidate {
                    target: FocusNeighborTarget::ByName(name.clone()),
                    kind: FocusEdgeKind::ReferencesType,
                    member: None,
                    is_incoming: false,
                });
            }
            if need_external
                && let Some(norm_name) = normalize_cp_class_name(name)
                && !inv.is_in_snapshot_for_external(&norm_name)
            {
                out.external_symbols.push(FocusExternalSymbol {
                    from: current_def.clone(),
                    target_class: String::from_utf8_lossy(&norm_name.0).into_owned(),
                    kind: FocusEdgeKind::ReferencesType,
                    member: None,
                });
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_cp_class_name_handles_plain_reference_and_primitive_arrays() {
        assert_eq!(
            normalize_cp_class_name(&JvmBytes::from_unicode("java/lang/String")),
            Some(JvmBytes::from_unicode("java/lang/String"))
        );
        assert_eq!(
            normalize_cp_class_name(&JvmBytes::from_unicode("[Lp/Inner;")),
            Some(JvmBytes::from_unicode("p/Inner"))
        );
        assert_eq!(
            normalize_cp_class_name(&JvmBytes::from_unicode("[[Ljava/lang/String;")),
            Some(JvmBytes::from_unicode("java/lang/String"))
        );
        assert_eq!(normalize_cp_class_name(&JvmBytes::from_unicode("[B")), None);
        assert_eq!(
            normalize_cp_class_name(&JvmBytes::from_unicode("[[I")),
            None
        );
        assert_eq!(normalize_cp_class_name(&JvmBytes::from_unicode("[")), None);
        assert_eq!(
            normalize_cp_class_name(&JvmBytes::from_unicode("[L;")),
            None
        );
        assert_eq!(normalize_cp_class_name(&JvmBytes::from_unicode("")), None);
    }

    #[test]
    fn candidate_internal_name_strips_war_boot_and_multi_release_prefixes() {
        assert_eq!(
            candidate_internal_name_from_raw_path(b"pkg/Alpha.class"),
            Some(b"pkg/Alpha".as_slice())
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"WEB-INF/classes/web/Home.class"),
            Some(b"web/Home".as_slice())
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"BOOT-INF/classes/com/app/Main.class"),
            Some(b"com/app/Main".as_slice())
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"META-INF/versions/17/pkg/Modern.class"),
            Some(b"pkg/Modern".as_slice())
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(
                b"WEB-INF/classes/META-INF/versions/21/pkg/Modern.class"
            ),
            Some(b"pkg/Modern".as_slice())
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"META-INF/versions/abc/pkg/Bad.class"),
            Some(b"META-INF/versions/abc/pkg/Bad".as_slice())
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"META-INF/versions/09/pkg/Bad.class"),
            Some(b"META-INF/versions/09/pkg/Bad".as_slice())
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"META-INF/MANIFEST.MF"),
            None
        );
        assert_eq!(candidate_internal_name_from_raw_path(b".class"), None);
        assert_eq!(
            candidate_internal_name_from_raw_path(b"WEB-INF/classes/.class"),
            None
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"META-INF/versions/17/.class"),
            None
        );
        assert_eq!(
            candidate_internal_name_from_raw_path(b"WEB-INF/classes/META-INF/versions/17/.class"),
            None
        );
    }

    #[test]
    fn focus_session_config_defaults_max_pinned_containers_on_deserialize() {
        let json = r#"{
            "max_regions": 8,
            "max_bloom_entries": 1024,
            "max_header_entries": 256,
            "max_recovered_classes": 32,
            "max_recovered_methods": 64,
            "auto_warm_bloom_on_query": false
        }"#;
        let cfg: FocusSessionConfig = serde_json::from_str(json).expect("deserialize config");
        assert_eq!(cfg.max_pinned_containers, 16);
        assert!(!cfg.auto_warm_bloom_on_query);
    }
}
