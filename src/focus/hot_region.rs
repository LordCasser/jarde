//! Semantic hot-region state machine (`HotRegionTracker`, `HotRegion`, `RegionCoverage`,
//! `BoundaryHit`).
//!
//! Directly inspired by Atlas's `HotRegionTracker` (`atlas-engine/src/focus/runtime.rs`), adapted
//! to JVM physical class definitions:
//! - Maintains strictly disjoint `core_classes` (fully inspected / recovered classes) and
//!   `boundary_classes` (header-only outer frontier classes such as superclasses, interfaces,
//!   nestmates, and direct callees).
//! - Tracks an explicit [`RegionCoverage`] bitmask (`HEADERS`, `HIERARCHY`, `OUTGOING`,
//!   `INCOMING`, `DECOMPILED`, `SAME_PACKAGE`, `SAME_CLASS_REFS`, `EXTERNAL_SYMBOLS`) so an
//!   `OUTGOING`-only warm region never suppresses an `INCOMING` callers query, a `SAME_PACKAGE`
//!   sibling scan, a `SAME_CLASS_REFS`/`EXTERNAL_SYMBOLS` request, or a `DECOMPILED` source
//!   request.
//! - Promotes former `boundary_classes` seamlessly into `core_classes` of the SAME hot region when
//!   investigation walks outward across a frontier edge.
//! - Bounds in-memory residency via explicit `max_regions` LRU eviction preferring to retain the
//!   deepest and most recently active regions (`(depth, recency)`).

use std::collections::BTreeSet;

use jarde_reader::model::PhysicalDefinitionId;
use serde::{Deserialize, Serialize};

use super::{FocusEdge, FocusExternalSymbol, FocusRecoveryMode, FocusStrategy};

/// Bitmask describing which analytical directions/layers a [`HotRegion`] has already covered so an
/// outgoing-only closure never suppresses an incoming-caller or decompilation request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct RegionCoverage(u8);

impl RegionCoverage {
    pub const NONE: Self = Self(0);
    /// Class header, constant pool, and `CpBloom` materialized.
    pub const HEADERS: Self = Self(1 << 0);
    /// Superclass, interfaces, `InnerClasses`, `NestHost`/`NestMembers`, `PermittedSubclasses`.
    pub const HIERARCHY: Self = Self(1 << 1);
    /// Outgoing call, field, and type references from core classes/methods.
    pub const OUTGOING: Self = Self(1 << 2);
    /// Incoming callers and referrers across the physical scope.
    pub const INCOMING: Self = Self(1 << 3);
    /// Recovered Java source materialized for core classes/methods.
    pub const DECOMPILED: Self = Self(1 << 4);
    /// Same-package sibling classes attached to the outer boundary.
    pub const SAME_PACKAGE: Self = Self(1 << 5);
    /// Same-class method/field self-references from core classes.
    pub const SAME_CLASS_REFS: Self = Self(1 << 6);
    /// External (out-of-snapshot) class/member symbol summaries from core classes.
    pub const EXTERNAL_SYMBOLS: Self = Self(1 << 7);

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn without(self, excluded: Self) -> Self {
        Self(self.0 & !excluded.0)
    }

    #[inline]
    pub const fn contains(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Derives the required/covered bitmask from closure strategies and recovery mode.
    pub fn from_strategies(strategies: &[FocusStrategy], recovery: FocusRecoveryMode) -> Self {
        let mut mask = Self::HEADERS;
        for strategy in strategies {
            match strategy {
                FocusStrategy::Hierarchy { .. } => mask = mask.union(Self::HIERARCHY),
                FocusStrategy::OutgoingCalls { .. } => mask = mask.union(Self::OUTGOING),
                FocusStrategy::IncomingRefs { .. } => mask = mask.union(Self::INCOMING),
                FocusStrategy::SamePackage => mask = mask.union(Self::SAME_PACKAGE),
                FocusStrategy::SameClassRefs => mask = mask.union(Self::SAME_CLASS_REFS),
                FocusStrategy::ExternalSymbols => mask = mask.union(Self::EXTERNAL_SYMBOLS),
            }
        }
        if recovery != FocusRecoveryMode::None {
            mask = mask.union(Self::DECOMPILED);
        }
        mask
    }

    /// Human-readable layer names for JSON/CLI reports.
    pub fn labels(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.contains(Self::HEADERS) {
            out.push("headers");
        }
        if self.contains(Self::HIERARCHY) {
            out.push("hierarchy");
        }
        if self.contains(Self::OUTGOING) {
            out.push("outgoing");
        }
        if self.contains(Self::INCOMING) {
            out.push("incoming");
        }
        if self.contains(Self::DECOMPILED) {
            out.push("decompiled");
        }
        if self.contains(Self::SAME_PACKAGE) {
            out.push("same_package");
        }
        if self.contains(Self::SAME_CLASS_REFS) {
            out.push("same_class_refs");
        }
        if self.contains(Self::EXTERNAL_SYMBOLS) {
            out.push("external_symbols");
        }
        out
    }
}

/// Result of probing [`HotRegionTracker`] for a candidate class definition.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BoundaryHit {
    pub region_id: String,
    pub depth: u32,
    pub coverage: RegionCoverage,
    /// `true` when the class sits in `core_classes`; `false` when it is only on `boundary_classes`.
    pub in_core: bool,
}

impl BoundaryHit {
    /// Whether this warm hit completely satisfies a query asking for `(required_depth, required)`.
    ///
    /// Boundary-only hits (`!in_core`) always return `false` so following a frontier class promotes
    /// it into `core_classes` and expands its own neighborhood.
    pub fn covers(&self, required_depth: u32, required: RegionCoverage) -> bool {
        self.in_core && self.depth >= required_depth && self.coverage.contains(required)
    }
}

/// Public snapshot of one tracked hot region.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HotRegionSummary {
    pub id: String,
    pub core_classes: usize,
    pub boundary_classes: usize,
    pub edge_count: usize,
    pub depth: u32,
    pub coverage_bits: u8,
    pub coverage_labels: Vec<String>,
}

/// Capacity state for one expansion dimension (`core_classes` or `boundary_classes`) within a
/// single analytical layer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RegionCapState {
    /// Expansion finished naturally without dropping or skipping any candidate on this dimension;
    /// `peak` is the highest occupancy reached during expansion.
    Exhausted { peak: usize },
    /// Expansion hit this dimension's cap (`limit`) and discarded or skipped at least one
    /// candidate.
    CappedAt(usize),
}

impl RegionCapState {
    pub(crate) fn from_run(capped: bool, limit: usize, peak: usize) -> Self {
        if capped {
            Self::CappedAt(limit)
        } else {
            Self::Exhausted { peak }
        }
    }

    pub(crate) fn satisfies(self, req_cap: usize) -> bool {
        match self {
            Self::Exhausted { peak } => req_cap >= peak,
            Self::CappedAt(limit) => req_cap == limit,
        }
    }

    /// Conservative intersection used when merging incomparable or overlapping closures (for
    /// example, promoting a boundary class as a new seed): any truncation is preserved at the
    /// tighter limit and natural exhaustion takes the larger peak.
    pub(crate) fn meet(self, other: Self) -> Self {
        match (self, other) {
            (Self::Exhausted { peak: a }, Self::Exhausted { peak: b }) => {
                Self::Exhausted { peak: a.max(b) }
            }
            (Self::CappedAt(a), Self::CappedAt(b)) => Self::CappedAt(a.min(b)),
            (Self::CappedAt(limit), Self::Exhausted { .. })
            | (Self::Exhausted { .. }, Self::CappedAt(limit)) => Self::CappedAt(limit),
        }
    }

    /// Same-core, same-depth re-run merge: natural exhaustion absorbs prior truncation and a wider
    /// cap absorbs a narrower one.
    pub(crate) fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Exhausted { peak: a }, Self::Exhausted { peak: b }) => {
                Self::Exhausted { peak: a.max(b) }
            }
            (Self::Exhausted { peak }, Self::CappedAt(_))
            | (Self::CappedAt(_), Self::Exhausted { peak }) => Self::Exhausted { peak },
            (Self::CappedAt(a), Self::CappedAt(b)) => Self::CappedAt(a.max(b)),
        }
    }
}

/// Core and boundary capacity bounds for one analytical layer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RegionCapBounds {
    pub(crate) core: RegionCapState,
    pub(crate) boundary: RegionCapState,
}

impl RegionCapBounds {
    pub(crate) fn satisfies(self, req_max_core: usize, req_max_boundary: usize) -> bool {
        self.core.satisfies(req_max_core) && self.boundary.satisfies(req_max_boundary)
    }

    pub(crate) fn meet(self, other: Self) -> Self {
        Self {
            core: self.core.meet(other.core),
            boundary: self.boundary.meet(other.boundary),
        }
    }

    pub(crate) fn join(self, other: Self) -> Self {
        Self {
            core: self.core.join(other.core),
            boundary: self.boundary.join(other.boundary),
        }
    }
}

/// Effective depth and capacity bounds established for one analytical direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LayerCoverageState {
    pub(crate) depth: u32,
    pub(crate) bounds: RegionCapBounds,
}

/// Per-layer directional coverage, depth, and recovery completeness state (single source of truth
/// for [`HotRegion`]).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ClosureCoverage {
    pub(crate) hierarchy: Option<LayerCoverageState>,
    pub(crate) outgoing: Option<LayerCoverageState>,
    pub(crate) incoming: Option<LayerCoverageState>,
    pub(crate) same_package: Option<LayerCoverageState>,
    pub(crate) same_class_refs: Option<LayerCoverageState>,
    pub(crate) external_symbols: Option<LayerCoverageState>,
    pub(crate) decompiled: bool,
}

impl ClosureCoverage {
    pub(crate) fn mask(&self) -> RegionCoverage {
        let mut mask = RegionCoverage::HEADERS;
        if self.hierarchy.is_some() {
            mask = mask.union(RegionCoverage::HIERARCHY);
        }
        if self.outgoing.is_some() {
            mask = mask.union(RegionCoverage::OUTGOING);
        }
        if self.incoming.is_some() {
            mask = mask.union(RegionCoverage::INCOMING);
        }
        if self.same_package.is_some() {
            mask = mask.union(RegionCoverage::SAME_PACKAGE);
        }
        if self.same_class_refs.is_some() {
            mask = mask.union(RegionCoverage::SAME_CLASS_REFS);
        }
        if self.external_symbols.is_some() {
            mask = mask.union(RegionCoverage::EXTERNAL_SYMBOLS);
        }
        if self.decompiled {
            mask = mask.union(RegionCoverage::DECOMPILED);
        }
        mask
    }

    pub(crate) fn max_depth(&self) -> u32 {
        [
            self.hierarchy.map(|layer| layer.depth),
            self.outgoing.map(|layer| layer.depth),
            self.incoming.map(|layer| layer.depth),
            self.same_package.map(|layer| layer.depth),
            self.same_class_refs.map(|layer| layer.depth),
            self.external_symbols.map(|layer| layer.depth),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0)
    }
}

fn merge_layer(
    prev: Option<LayerCoverageState>,
    new: Option<LayerCoverageState>,
    prev_subset_new: bool,
    new_subset_prev: bool,
    prev_seeds_covered: bool,
) -> Option<LayerCoverageState> {
    match (prev, new) {
        (None, x) | (x, None) => x,
        (Some(p), Some(n)) => {
            if prev_subset_new && prev_seeds_covered {
                if n.depth > p.depth {
                    Some(n)
                } else if n.depth == p.depth && new_subset_prev {
                    Some(LayerCoverageState {
                        depth: p.depth,
                        bounds: p.bounds.join(n.bounds),
                    })
                } else if n.depth == p.depth {
                    Some(n)
                } else if n.depth < p.depth && new_subset_prev {
                    Some(p)
                } else {
                    Some(LayerCoverageState {
                        depth: p.depth.min(n.depth),
                        bounds: p.bounds.meet(n.bounds),
                    })
                }
            } else if new_subset_prev && prev_seeds_covered {
                Some(p)
            } else {
                Some(LayerCoverageState {
                    depth: p.depth.min(n.depth),
                    bounds: p.bounds.meet(n.bounds),
                })
            }
        }
    }
}

/// All-core coverage merge rule (aligned with `decompiled`): layers that must cover every class
/// in `region.core_classes` (`same_class_refs`, `external_symbols`) must be cleared whenever an
/// unscanned merge introduces new core classes (`!new_subset_prev`), and can only be stamped fresh
/// when the scan covers all prior core classes (`prev_subset_new`).
fn merge_all_core_layer(
    prev: Option<LayerCoverageState>,
    new: Option<LayerCoverageState>,
    prev_subset_new: bool,
    new_subset_prev: bool,
    prev_seeds_covered: bool,
) -> Option<LayerCoverageState> {
    match (prev, new) {
        (None, None) => None,
        (None, Some(n)) => prev_subset_new.then_some(n),
        (Some(p), None) => new_subset_prev.then_some(p),
        (Some(p), Some(n)) => merge_layer(
            Some(p),
            Some(n),
            prev_subset_new,
            new_subset_prev,
            prev_seeds_covered,
        ),
    }
}

/// One semantic investigation hot region in memory.
#[derive(Clone, Debug)]
pub(crate) struct HotRegion {
    pub(crate) id: String,
    /// Seed classes that initiated closures merged into this region.
    pub(crate) seed_classes: BTreeSet<PhysicalDefinitionId>,
    /// Core classes materialized in this region (strictly disjoint from `boundary_classes`).
    pub(crate) core_classes: BTreeSet<PhysicalDefinitionId>,
    /// Outer frontier classes materialized header-only (superclasses, interfaces, direct callees).
    pub(crate) boundary_classes: BTreeSet<PhysicalDefinitionId>,
    /// Per-layer directional coverage, depth, and capacity state (single source of truth).
    pub(crate) layers: ClosureCoverage,
    /// Directed typed edges discovered within this region.
    pub(crate) edges: BTreeSet<FocusEdge>,
    /// External (out-of-snapshot) symbol references discovered within this region.
    pub(crate) external_symbols: BTreeSet<FocusExternalSymbol>,
}

impl HotRegion {
    pub(crate) fn coverage(&self) -> RegionCoverage {
        self.layers.mask()
    }

    pub(crate) fn depth(&self) -> u32 {
        self.layers.max_depth()
    }

    pub(crate) fn summary(&self) -> HotRegionSummary {
        let coverage = self.coverage();
        HotRegionSummary {
            id: self.id.clone(),
            core_classes: self.core_classes.len(),
            boundary_classes: self.boundary_classes.len(),
            edge_count: self.edges.len(),
            depth: self.depth(),
            coverage_bits: coverage.bits(),
            coverage_labels: coverage.labels().into_iter().map(str::to_owned).collect(),
        }
    }

    /// Checks whether this warm region can serve a focus request without violating expansion
    /// direction, effective depth, capacity truncation, shrinking-budget, or recovery completeness
    /// guarantees.
    pub(crate) fn satisfies_window(
        &self,
        strategies: &[FocusStrategy],
        recovery: FocusRecoveryMode,
        max_depth: u32,
        req_max_core: usize,
        req_max_boundary: usize,
    ) -> bool {
        let req_max_core = req_max_core.max(1);
        if self.core_classes.len() > req_max_core || self.boundary_classes.len() > req_max_boundary
        {
            return false;
        }
        if recovery != FocusRecoveryMode::None && !self.layers.decompiled {
            return false;
        }
        for strategy in strategies {
            let satisfied = match strategy {
                FocusStrategy::Hierarchy { depth } => {
                    let required = (*depth).min(max_depth);
                    self.layers.hierarchy.is_some_and(|layer| {
                        layer.depth >= required
                            && layer.bounds.satisfies(req_max_core, req_max_boundary)
                    })
                }
                FocusStrategy::OutgoingCalls { depth } => {
                    let required = (*depth).min(max_depth);
                    self.layers.outgoing.is_some_and(|layer| {
                        layer.depth >= required
                            && layer.bounds.satisfies(req_max_core, req_max_boundary)
                    })
                }
                FocusStrategy::IncomingRefs { depth } => {
                    let required = (*depth).min(max_depth);
                    self.layers.incoming.is_some_and(|layer| {
                        layer.depth >= required
                            && layer.bounds.satisfies(req_max_core, req_max_boundary)
                    })
                }
                FocusStrategy::SamePackage => self
                    .layers
                    .same_package
                    .is_some_and(|layer| layer.bounds.satisfies(req_max_core, req_max_boundary)),
                FocusStrategy::SameClassRefs => self
                    .layers
                    .same_class_refs
                    .is_some_and(|layer| layer.bounds.satisfies(req_max_core, req_max_boundary)),
                FocusStrategy::ExternalSymbols => self
                    .layers
                    .external_symbols
                    .is_some_and(|layer| layer.bounds.satisfies(req_max_core, req_max_boundary)),
            };
            if !satisfied {
                return false;
            }
        }
        true
    }
}

/// Bounded in-memory tracker of active semantic hot regions.
#[derive(Debug)]
pub struct HotRegionTracker {
    regions: Vec<HotRegion>,
    next_region_id: u64,
    max_regions: usize,
}

impl HotRegionTracker {
    /// Creates a new tracker retaining at most `max_regions` independent hot regions (`>= 1`).
    pub fn new(max_regions: usize) -> Self {
        Self {
            regions: Vec::new(),
            next_region_id: 0,
            max_regions: max_regions.max(1),
        }
    }

    /// Number of currently active hot regions.
    pub fn len(&self) -> usize {
        self.regions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    /// Summarizes all active hot regions in recency order (oldest first, most recent last).
    pub fn summaries(&self) -> Vec<HotRegionSummary> {
        self.regions.iter().map(HotRegion::summary).collect()
    }

    /// Looks up a class definition across active hot regions, preferring core hits over boundary
    /// hits.
    pub fn boundary_hit(&self, definition: &PhysicalDefinitionId) -> Option<BoundaryHit> {
        if let Some(region) = self
            .regions
            .iter()
            .rev()
            .find(|region| region.core_classes.contains(definition))
        {
            return Some(BoundaryHit {
                region_id: region.id.clone(),
                depth: region.depth(),
                coverage: region.coverage(),
                in_core: true,
            });
        }
        self.regions
            .iter()
            .rev()
            .find(|region| region.boundary_classes.contains(definition))
            .map(|region| BoundaryHit {
                region_id: region.id.clone(),
                depth: region.depth(),
                coverage: region.coverage(),
                in_core: false,
            })
    }

    /// Returns a reference to the region matching `region_id`, if active.
    pub(crate) fn region_by_id(&self, region_id: &str) -> Option<&HotRegion> {
        self.regions.iter().find(|region| region.id == region_id)
    }

    /// Merges a completed focus closure into an overlapping hot region (promoting boundary classes
    /// into `core_classes` while maintaining strict disjointness) or creates a new hot region.
    ///
    /// Returns `(region_id, promoted_from_boundary)` where `promoted_from_boundary` is `true` when
    /// at least one seed/core class was previously sitting on the region's outer `boundary_classes`.
    pub(crate) fn observe_closure(
        &mut self,
        seed_classes: &[PhysicalDefinitionId],
        core_classes: &[PhysicalDefinitionId],
        boundary_classes: &[PhysicalDefinitionId],
        edges: &[FocusEdge],
        external_symbols: &[FocusExternalSymbol],
        new_layers: ClosureCoverage,
    ) -> Option<(String, bool)> {
        if core_classes.is_empty() && boundary_classes.is_empty() {
            return None;
        }

        let matched_idx = self.find_region_index(seed_classes, core_classes, boundary_classes);
        let mut promoted = false;
        let mut region = match matched_idx {
            Some(index) => self.regions.remove(index),
            None => {
                let id = format!("hr_{}", self.next_region_id);
                self.next_region_id += 1;
                HotRegion {
                    id,
                    seed_classes: BTreeSet::new(),
                    core_classes: BTreeSet::new(),
                    boundary_classes: BTreeSet::new(),
                    layers: ClosureCoverage::default(),
                    edges: BTreeSet::new(),
                    external_symbols: BTreeSet::new(),
                }
            }
        };

        let new_seed_set: BTreeSet<PhysicalDefinitionId> = seed_classes.iter().cloned().collect();
        let new_core_set: BTreeSet<PhysicalDefinitionId> = core_classes.iter().cloned().collect();
        let prev_subset_new = region.core_classes.is_subset(&new_core_set);
        let new_subset_prev = new_core_set.is_subset(&region.core_classes);
        let prev_seeds_covered = region.seed_classes.is_subset(&new_seed_set);

        region.layers.hierarchy = merge_layer(
            region.layers.hierarchy,
            new_layers.hierarchy,
            prev_subset_new,
            new_subset_prev,
            prev_seeds_covered,
        );
        region.layers.outgoing = merge_layer(
            region.layers.outgoing,
            new_layers.outgoing,
            prev_subset_new,
            new_subset_prev,
            prev_seeds_covered,
        );
        region.layers.incoming = merge_layer(
            region.layers.incoming,
            new_layers.incoming,
            prev_subset_new,
            new_subset_prev,
            prev_seeds_covered,
        );
        region.layers.same_package = merge_layer(
            region.layers.same_package,
            new_layers.same_package,
            prev_subset_new,
            new_subset_prev,
            prev_seeds_covered,
        );
        region.layers.same_class_refs = merge_all_core_layer(
            region.layers.same_class_refs,
            new_layers.same_class_refs,
            prev_subset_new,
            new_subset_prev,
            prev_seeds_covered,
        );
        region.layers.external_symbols = merge_all_core_layer(
            region.layers.external_symbols,
            new_layers.external_symbols,
            prev_subset_new,
            new_subset_prev,
            prev_seeds_covered,
        );
        region.layers.decompiled = match (region.layers.decompiled, new_layers.decompiled) {
            (true, true) => true,
            (false, true) => prev_subset_new,
            (true, false) => new_subset_prev,
            (false, false) => false,
        };

        region.seed_classes.extend(new_seed_set);

        for def in core_classes {
            if region.boundary_classes.remove(def) {
                promoted = true;
            }
            region.core_classes.insert(def.clone());
        }
        for def in boundary_classes {
            if !region.core_classes.contains(def) {
                region.boundary_classes.insert(def.clone());
            }
        }
        for edge in edges {
            region.edges.insert(edge.clone());
        }
        for sym in external_symbols {
            region.external_symbols.insert(sym.clone());
        }

        let region_id = region.id.clone();
        self.regions.push(region);

        // Enforce bounded region count: preserve the just-touched region at the back and evict the
        // shallowest oldest region (exact Atlas `(effective_depth, lru_index)` eviction policy).
        if self.regions.len() > self.max_regions {
            let touched_idx = self.regions.len() - 1;
            if let Some(evict_idx) = self
                .regions
                .iter()
                .enumerate()
                .filter(|(idx, _)| *idx != touched_idx)
                .min_by_key(|(idx, region)| (region.depth(), *idx))
                .map(|(idx, _)| idx)
            {
                self.regions.remove(evict_idx);
            }
        }

        Some((region_id, promoted))
    }

    fn find_region_index(
        &self,
        seed_classes: &[PhysicalDefinitionId],
        core_classes: &[PhysicalDefinitionId],
        boundary_classes: &[PhysicalDefinitionId],
    ) -> Option<usize> {
        // Priority 1: a region that already has any seed in its core or boundary.
        for seed in seed_classes {
            if let Some(idx) = self
                .regions
                .iter()
                .rposition(|r| r.core_classes.contains(seed) || r.boundary_classes.contains(seed))
            {
                return Some(idx);
            }
        }
        // Priority 2: a region overlapping any new core class.
        for core in core_classes {
            if let Some(idx) = self
                .regions
                .iter()
                .rposition(|r| r.core_classes.contains(core) || r.boundary_classes.contains(core))
            {
                return Some(idx);
            }
        }
        // Priority 3: a region whose core already contains any of our boundary classes.
        for boundary in boundary_classes {
            if let Some(idx) = self
                .regions
                .iter()
                .rposition(|r| r.core_classes.contains(boundary))
            {
                return Some(idx);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalVariant, SnapshotId,
    };

    fn fake_def(tag: u8) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId(format!("snap-{tag:02x}")),
            },
            class_bytes: ClassBytesId {
                digest: Digest(format!("digest-{tag:02x}")),
                length: 128,
            },
            variant: PhysicalVariant::Base,
        }
    }

    fn exhausted_layer(depth: u32, core_peak: usize, boundary_peak: usize) -> LayerCoverageState {
        LayerCoverageState {
            depth,
            bounds: RegionCapBounds {
                core: RegionCapState::Exhausted { peak: core_peak },
                boundary: RegionCapState::Exhausted {
                    peak: boundary_peak,
                },
            },
        }
    }

    #[test]
    fn directional_coverage_prevents_false_hit_and_promotes_boundary_to_core() {
        let mut tracker = HotRegionTracker::new(4);
        let a = fake_def(1);
        let b = fake_def(2);
        let c = fake_def(3);

        // Observe an OUTGOING-only closure centered at A with frontier B.
        let (rid, promoted) = tracker
            .observe_closure(
                std::slice::from_ref(&a),
                std::slice::from_ref(&a),
                std::slice::from_ref(&b),
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(exhausted_layer(1, 1, 1)),
                    ..ClosureCoverage::default()
                },
            )
            .expect("region created");
        assert!(!promoted);

        // Repeated OUTGOING depth=1 query on A hits warm.
        let hit_a = tracker.boundary_hit(&a).expect("A in core");
        assert!(hit_a.in_core);
        assert!(hit_a.covers(1, RegionCoverage::OUTGOING));
        // INCOMING / DECOMPILED / SAME_PACKAGE / SAME_CLASS_REFS / EXTERNAL_SYMBOLS queries on A
        // must NOT falsely hit an OUTGOING-only region!
        assert!(!hit_a.covers(1, RegionCoverage::INCOMING));
        assert!(!hit_a.covers(1, RegionCoverage::DECOMPILED));
        assert!(!hit_a.covers(1, RegionCoverage::SAME_PACKAGE));
        assert!(!hit_a.covers(1, RegionCoverage::SAME_CLASS_REFS));
        assert!(!hit_a.covers(1, RegionCoverage::EXTERNAL_SYMBOLS));
        let same_pkg_mask =
            RegionCoverage::from_strategies(&[FocusStrategy::SamePackage], FocusRecoveryMode::None);
        assert!(same_pkg_mask.contains(RegionCoverage::SAME_PACKAGE));
        assert!(same_pkg_mask.labels().contains(&"same_package"));
        assert!(!hit_a.covers(1, same_pkg_mask));
        let opt_in_mask = RegionCoverage::from_strategies(
            &[FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
            FocusRecoveryMode::None,
        );
        assert!(opt_in_mask.contains(RegionCoverage::SAME_CLASS_REFS));
        assert!(opt_in_mask.contains(RegionCoverage::EXTERNAL_SYMBOLS));
        assert!(opt_in_mask.labels().contains(&"same_class_refs"));
        assert!(opt_in_mask.labels().contains(&"external_symbols"));
        assert!(!hit_a.covers(1, opt_in_mask));
        // Deeper depth=2 query must NOT falsely hit depth=1 region!
        assert!(!hit_a.covers(2, RegionCoverage::OUTGOING));

        // B is on the boundary: hit reports in_core=false and covers()=false.
        let hit_b = tracker.boundary_hit(&b).expect("B on boundary");
        assert!(!hit_b.in_core);
        assert!(!hit_b.covers(1, RegionCoverage::OUTGOING));

        // Walking into B promotes B from boundary -> core in the SAME region `rid`!
        let (rid2, promoted2) = tracker
            .observe_closure(
                std::slice::from_ref(&b),
                std::slice::from_ref(&b),
                std::slice::from_ref(&c),
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(exhausted_layer(1, 1, 1)),
                    incoming: Some(exhausted_layer(1, 1, 1)),
                    ..ClosureCoverage::default()
                },
            )
            .expect("region merged");
        assert_eq!(rid2, rid);
        assert!(promoted2);
        let region = tracker.region_by_id(&rid).unwrap();
        assert!(region.core_classes.contains(&a));
        assert!(region.core_classes.contains(&b));
        assert!(!region.boundary_classes.contains(&b));
        assert!(region.boundary_classes.contains(&c));
        assert!(
            tracker
                .boundary_hit(&a)
                .unwrap()
                .covers(1, RegionCoverage::INCOMING)
        );
    }

    #[test]
    fn lru_eviction_keeps_deepest_and_most_recent_regions() {
        let mut tracker = HotRegionTracker::new(2);
        let deep = fake_def(10);
        let shallow = fake_def(11);
        let fresh = fake_def(12);

        tracker.observe_closure(
            std::slice::from_ref(&deep),
            std::slice::from_ref(&deep),
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(exhausted_layer(3, 1, 0)),
                ..ClosureCoverage::default()
            },
        );
        tracker.observe_closure(
            std::slice::from_ref(&shallow),
            std::slice::from_ref(&shallow),
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(exhausted_layer(1, 1, 0)),
                ..ClosureCoverage::default()
            },
        );
        // Adding a 3rd region evicts `shallow` (depth 1) rather than `deep` (depth 3).
        tracker.observe_closure(
            std::slice::from_ref(&fresh),
            std::slice::from_ref(&fresh),
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(exhausted_layer(1, 1, 0)),
                ..ClosureCoverage::default()
            },
        );
        assert_eq!(tracker.len(), 2);
        assert!(tracker.boundary_hit(&deep).is_some());
        assert!(tracker.boundary_hit(&fresh).is_some());
        assert!(tracker.boundary_hit(&shallow).is_none());
    }

    #[test]
    fn m1_merge_capped_to_exhausted_upgrades_same_and_expanded_core() {
        let mut tracker = HotRegionTracker::new(4);
        let a = fake_def(21);
        let b = fake_def(22);
        let c = fake_def(23);

        // Initial run capped at core=1, boundary=0.
        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&a),
                std::slice::from_ref(&a),
                &[],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(LayerCoverageState {
                        depth: 1,
                        bounds: RegionCapBounds {
                            core: RegionCapState::CappedAt(1),
                            boundary: RegionCapState::CappedAt(0),
                        },
                    }),
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");
        let region = tracker.region_by_id(&rid).unwrap();
        let outgoing = [FocusStrategy::OutgoingCalls { depth: 1 }];
        // Normalized max_core=0 -> 1 matches CappedAt(1), boundary=0 matches CappedAt(0).
        assert!(region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 0, 0));
        assert!(!region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 16, 64));

        // Same core {A}, same depth 1, boundary now Exhausted { peak: 2 } -> `join` upgrades boundary.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            std::slice::from_ref(&a),
            &[b.clone(), c.clone()],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(LayerCoverageState {
                    depth: 1,
                    bounds: RegionCapBounds {
                        core: RegionCapState::CappedAt(1),
                        boundary: RegionCapState::Exhausted { peak: 2 },
                    },
                }),
                ..ClosureCoverage::default()
            },
        );
        let region = tracker.region_by_id(&rid).unwrap();
        assert_eq!(
            region.layers.outgoing,
            Some(LayerCoverageState {
                depth: 1,
                bounds: RegionCapBounds {
                    core: RegionCapState::CappedAt(1),
                    boundary: RegionCapState::Exhausted { peak: 2 },
                },
            })
        );
        assert!(region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 1, 64));
        assert!(!region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 16, 64));

        // Expanded superset core {A, B, C} with Exhausted replaces core cap too.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            &[a.clone(), b.clone(), c.clone()],
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(exhausted_layer(1, 3, 0)),
                ..ClosureCoverage::default()
            },
        );
        let region = tracker.region_by_id(&rid).unwrap();
        assert_eq!(region.layers.outgoing, Some(exhausted_layer(1, 3, 0)));
        assert!(region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 16, 64));
        assert!(!region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 1, 64));
    }

    #[test]
    fn m2_merge_preserves_orthogonal_direction_cap_state() {
        let mut tracker = HotRegionTracker::new(4);
        let a = fake_def(31);

        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&a),
                std::slice::from_ref(&a),
                &[],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(LayerCoverageState {
                        depth: 1,
                        bounds: RegionCapBounds {
                            core: RegionCapState::CappedAt(1),
                            boundary: RegionCapState::CappedAt(0),
                        },
                    }),
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");

        // Orthogonal IncomingRefs(1) run does not run OutgoingCalls and must not erase OutgoingCalls's cap.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            std::slice::from_ref(&a),
            &[],
            &[],
            &[],
            ClosureCoverage {
                incoming: Some(exhausted_layer(1, 1, 0)),
                ..ClosureCoverage::default()
            },
        );

        let region = tracker.region_by_id(&rid).unwrap();
        assert_eq!(
            region.layers.outgoing,
            Some(LayerCoverageState {
                depth: 1,
                bounds: RegionCapBounds {
                    core: RegionCapState::CappedAt(1),
                    boundary: RegionCapState::CappedAt(0),
                },
            })
        );
        assert_eq!(region.layers.incoming, Some(exhausted_layer(1, 1, 0)));
        assert!(!region.satisfies_window(
            &[FocusStrategy::OutgoingCalls { depth: 1 }],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
        assert!(region.satisfies_window(
            &[FocusStrategy::IncomingRefs { depth: 1 }],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
    }

    #[test]
    fn m3_merge_promoted_boundary_seed_never_erases_prior_seed_cap() {
        let mut tracker = HotRegionTracker::new(4);
        let alpha = fake_def(41);
        let beta = fake_def(42);
        let gamma = fake_def(43);

        // Alpha OutgoingCalls(1) capped at max_core=1, putting Beta and Gamma on boundary.
        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&alpha),
                std::slice::from_ref(&alpha),
                &[beta.clone(), gamma.clone()],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(LayerCoverageState {
                        depth: 1,
                        bounds: RegionCapBounds {
                            core: RegionCapState::CappedAt(1),
                            boundary: RegionCapState::Exhausted { peak: 2 },
                        },
                    }),
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");

        // Promote Beta with uncapped OutgoingCalls(1) (neither core set is a subset of the other).
        let (rid2, promoted) = tracker
            .observe_closure(
                std::slice::from_ref(&beta),
                std::slice::from_ref(&beta),
                &[],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(exhausted_layer(1, 1, 0)),
                    ..ClosureCoverage::default()
                },
            )
            .expect("merged");
        assert_eq!(rid2, rid);
        assert!(promoted);

        let region = tracker.region_by_id(&rid).unwrap();
        assert_eq!(
            region.layers.outgoing,
            Some(LayerCoverageState {
                depth: 1,
                bounds: RegionCapBounds {
                    core: RegionCapState::CappedAt(1),
                    boundary: RegionCapState::Exhausted { peak: 2 },
                },
            })
        );
        // Alpha OutgoingCalls(1) at cap 16 MUST miss so Alpha re-expands Gamma into core.
        assert!(!region.satisfies_window(
            &[FocusStrategy::OutgoingCalls { depth: 1 }],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
    }

    #[test]
    fn m4_merge_shrinking_cap_sub_closure_never_downgrades_superset_region() {
        let mut tracker = HotRegionTracker::new(4);
        let a = fake_def(51);
        let b = fake_def(52);
        let c = fake_def(53);
        let d = fake_def(54);

        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&a),
                &[a.clone(), b.clone(), c.clone()],
                std::slice::from_ref(&d),
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(exhausted_layer(1, 3, 1)),
                    decompiled: true,
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");

        // Shrinking cap sub-closure {A} (capped at 1, boundary 0, not decompiled) merges into region.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            std::slice::from_ref(&a),
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(LayerCoverageState {
                    depth: 1,
                    bounds: RegionCapBounds {
                        core: RegionCapState::CappedAt(1),
                        boundary: RegionCapState::CappedAt(0),
                    },
                }),
                decompiled: false,
                ..ClosureCoverage::default()
            },
        );

        let region = tracker.region_by_id(&rid).unwrap();
        let outgoing = [FocusStrategy::OutgoingCalls { depth: 1 }];
        // Original superset Exhausted bounds and decompiled flag remain intact!
        assert_eq!(region.layers.outgoing, Some(exhausted_layer(1, 3, 1)));
        assert!(region.layers.decompiled);
        assert!(region.satisfies_window(&outgoing, FocusRecoveryMode::CoreClasses, 1, 16, 64));
        // Smaller caps still miss so the superset is never sliced or served over budget.
        assert!(!region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 1, 0));
        assert!(!region.satisfies_window(&outgoing, FocusRecoveryMode::None, 1, 2, 1));
    }

    #[test]
    fn m5_merge_deeper_capped_expansion_replaces_shallower_exhausted_layer() {
        let mut tracker = HotRegionTracker::new(4);
        let a = fake_def(61);
        let b = fake_def(62);
        let c = fake_def(63);
        let d = fake_def(64);

        // Shallow depth=1 exhausted closure {A, B}.
        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&a),
                &[a.clone(), b.clone()],
                &[],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(exhausted_layer(1, 2, 0)),
                    decompiled: true,
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");

        // Deeper depth=2 capped expansion {A, B, C} with frontier {D}, without recovery.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            &[a.clone(), b.clone(), c.clone()],
            std::slice::from_ref(&d),
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(LayerCoverageState {
                    depth: 2,
                    bounds: RegionCapBounds {
                        core: RegionCapState::CappedAt(3),
                        boundary: RegionCapState::Exhausted { peak: 1 },
                    },
                }),
                decompiled: false,
                ..ClosureCoverage::default()
            },
        );

        let region = tracker.region_by_id(&rid).unwrap();
        assert_eq!(
            region.layers.outgoing,
            Some(LayerCoverageState {
                depth: 2,
                bounds: RegionCapBounds {
                    core: RegionCapState::CappedAt(3),
                    boundary: RegionCapState::Exhausted { peak: 1 },
                },
            })
        );
        // Introducing unrecovered core class C resets `decompiled` to false.
        assert!(!region.layers.decompiled);
        assert!(region.satisfies_window(
            &[FocusStrategy::OutgoingCalls { depth: 2 }],
            FocusRecoveryMode::None,
            2,
            3,
            64,
        ));
        assert!(!region.satisfies_window(
            &[FocusStrategy::OutgoingCalls { depth: 2 }],
            FocusRecoveryMode::None,
            2,
            16,
            64,
        ));
        assert!(!region.satisfies_window(
            &[FocusStrategy::OutgoingCalls { depth: 1 }],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
    }

    #[test]
    fn m6_merge_other_seed_covering_prior_core_superset_never_erases_prior_cap() {
        let mut tracker = HotRegionTracker::new(4);
        let alpha = fake_def(71);
        let beta = fake_def(72);
        let gamma = fake_def(73);
        let delta = fake_def(74);

        // Alpha OutgoingCalls(1) capped at max_core=1 puts Beta, Gamma, Delta on boundary.
        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&alpha),
                std::slice::from_ref(&alpha),
                &[beta.clone(), gamma.clone(), delta.clone()],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(LayerCoverageState {
                        depth: 1,
                        bounds: RegionCapBounds {
                            core: RegionCapState::CappedAt(1),
                            boundary: RegionCapState::Exhausted { peak: 3 },
                        },
                    }),
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");

        // Cyclic Beta OutgoingCalls(1) pulls Alpha into core at depth 1 (so prev_core ⊂ new_core),
        // leaving Gamma/Delta on boundary, with prev_seeds_covered == false ({Alpha} ⊄ {Beta}).
        let (rid2, promoted) = tracker
            .observe_closure(
                std::slice::from_ref(&beta),
                &[alpha.clone(), beta.clone()],
                &[gamma.clone(), delta.clone()],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(exhausted_layer(1, 2, 2)),
                    ..ClosureCoverage::default()
                },
            )
            .expect("merged");
        assert_eq!(rid2, rid);
        assert!(promoted);

        let region = tracker.region_by_id(&rid).unwrap();
        assert!(region.seed_classes.contains(&alpha));
        assert!(region.seed_classes.contains(&beta));
        assert_eq!(
            region.layers.outgoing,
            Some(LayerCoverageState {
                depth: 1,
                bounds: RegionCapBounds {
                    core: RegionCapState::CappedAt(1),
                    boundary: RegionCapState::Exhausted { peak: 3 },
                },
            })
        );
        assert!(!region.satisfies_window(
            &[FocusStrategy::OutgoingCalls { depth: 1 }],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
    }

    #[test]
    fn m7_merge_other_seed_with_same_core_never_joins_away_prior_cap() {
        let mut tracker = HotRegionTracker::new(4);
        let alpha = fake_def(81);
        let beta = fake_def(82);
        let gamma = fake_def(83);
        let delta = fake_def(84);

        // Alpha OutgoingCalls(1) capped at max_core=2 yields core {Alpha, Beta}, boundary {Gamma, Delta}.
        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&alpha),
                &[alpha.clone(), beta.clone()],
                &[gamma.clone(), delta.clone()],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(LayerCoverageState {
                        depth: 1,
                        bounds: RegionCapBounds {
                            core: RegionCapState::CappedAt(2),
                            boundary: RegionCapState::Exhausted { peak: 2 },
                        },
                    }),
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");

        // Beta OutgoingCalls(1) yields the exact same core {Alpha, Beta} and Exhausted(2, 2),
        // but prev_seeds_covered == false ({Alpha} ⊄ {Beta}), so it must meet (keep CappedAt(2)), not join!
        let (rid2, _) = tracker
            .observe_closure(
                std::slice::from_ref(&beta),
                &[alpha.clone(), beta.clone()],
                &[gamma.clone(), delta.clone()],
                &[],
                &[],
                ClosureCoverage {
                    outgoing: Some(exhausted_layer(1, 2, 2)),
                    ..ClosureCoverage::default()
                },
            )
            .expect("merged");
        assert_eq!(rid2, rid);

        let region = tracker.region_by_id(&rid).unwrap();
        assert!(region.seed_classes.contains(&alpha));
        assert!(region.seed_classes.contains(&beta));
        assert_eq!(
            region.layers.outgoing,
            Some(LayerCoverageState {
                depth: 1,
                bounds: RegionCapBounds {
                    core: RegionCapState::CappedAt(2),
                    boundary: RegionCapState::Exhausted { peak: 2 },
                },
            })
        );
        assert!(!region.satisfies_window(
            &[FocusStrategy::OutgoingCalls { depth: 1 }],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
    }

    #[test]
    fn m8_all_core_layers_same_class_and_external_invalidate_on_unscanned_core_growth() {
        let mut tracker = HotRegionTracker::new(4);
        let a = fake_def(91);
        let b = fake_def(92);

        // 1) Initial closure covers {A} with same_class_refs + external_symbols.
        let (rid, _) = tracker
            .observe_closure(
                std::slice::from_ref(&a),
                std::slice::from_ref(&a),
                &[],
                &[],
                &[],
                ClosureCoverage {
                    same_class_refs: Some(exhausted_layer(0, 1, 0)),
                    external_symbols: Some(exhausted_layer(0, 1, 0)),
                    ..ClosureCoverage::default()
                },
            )
            .expect("created");
        let region = tracker.region_by_id(&rid).unwrap();
        assert!(region.satisfies_window(
            &[FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));

        // 2) Core grows to {A, B} via OutgoingCalls(1) WITHOUT scanning same_class_refs / external_symbols:
        //    both all-core layers MUST clear to None so B is not skipped on a later request.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            &[a.clone(), b.clone()],
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(exhausted_layer(1, 2, 0)),
                ..ClosureCoverage::default()
            },
        );
        let region = tracker.region_by_id(&rid).unwrap();
        assert!(region.layers.same_class_refs.is_none());
        assert!(region.layers.external_symbols.is_none());
        assert!(!region.satisfies_window(
            &[FocusStrategy::SameClassRefs],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
        assert!(!region.satisfies_window(
            &[FocusStrategy::ExternalSymbols],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));

        // 3) Scanning only subset {A} with same_class_refs does NOT stamp coverage for {A, B}.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            std::slice::from_ref(&a),
            &[],
            &[],
            &[],
            ClosureCoverage {
                same_class_refs: Some(exhausted_layer(0, 1, 0)),
                external_symbols: Some(exhausted_layer(0, 1, 0)),
                ..ClosureCoverage::default()
            },
        );
        let region = tracker.region_by_id(&rid).unwrap();
        assert!(region.layers.same_class_refs.is_none());
        assert!(region.layers.external_symbols.is_none());

        // 4) Scanning the full core {A, B} stamps both layers; subsequent shrinking subset {A}
        //    without those layers preserves them.
        tracker.observe_closure(
            std::slice::from_ref(&a),
            &[a.clone(), b.clone()],
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(exhausted_layer(1, 2, 0)),
                same_class_refs: Some(exhausted_layer(0, 2, 0)),
                external_symbols: Some(exhausted_layer(0, 2, 0)),
                ..ClosureCoverage::default()
            },
        );
        tracker.observe_closure(
            std::slice::from_ref(&a),
            std::slice::from_ref(&a),
            &[],
            &[],
            &[],
            ClosureCoverage {
                outgoing: Some(LayerCoverageState {
                    depth: 1,
                    bounds: RegionCapBounds {
                        core: RegionCapState::CappedAt(1),
                        boundary: RegionCapState::CappedAt(0),
                    },
                }),
                ..ClosureCoverage::default()
            },
        );
        let region = tracker.region_by_id(&rid).unwrap();
        assert_eq!(
            region.layers.same_class_refs,
            Some(exhausted_layer(0, 2, 0))
        );
        assert_eq!(
            region.layers.external_symbols,
            Some(exhausted_layer(0, 2, 0))
        );
        assert!(region.satisfies_window(
            &[
                FocusStrategy::OutgoingCalls { depth: 1 },
                FocusStrategy::SameClassRefs,
                FocusStrategy::ExternalSymbols,
            ],
            FocusRecoveryMode::None,
            1,
            16,
            64,
        ));
    }
}
