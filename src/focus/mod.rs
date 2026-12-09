//! Hot-region focus engine for demand-driven JVM bytecode investigation.
//!
//! Inspired by Atlas's hot-region `Focus` architecture (`HotRegionTracker`, directional
//! `RegionCoverage`, bounded fixed-point closures, method-windowed lazy recovery, and 256-byte
//! zero-false-negative Bloom pre-filtering), adapted to Jarde's explicit-budget, no-implicit-cache
//! JVM analysis contract:
//!
//! - **Explicit & opt-in**: ordinary [`crate::Engine`] entry points remain strictly on-demand and
//!   never allocate a [`FocusSession`] or start background scans. Callers open a [`FocusSession`]
//!   when investigating a JAR interactively or extracting a bounded neighborhood around a seed.
//! - **Core vs. boundary separation**: [`HotRegionTracker`] keeps fully inspected/recovered
//!   `core_classes` strictly disjoint from header-only frontier `boundary_classes` (superclasses,
//!   interfaces, nestmates, direct callees), promoting boundary classes into the same region when
//!   investigation walks across an edge.
//! - **Direction-aware warm hits**: [`RegionCoverage`] records exactly which analytical layers
//!   (`HEADERS`, `HIERARCHY`, `OUTGOING`, `INCOMING`, `DECOMPILED`, `SAME_PACKAGE`,
//!   `SAME_CLASS_REFS`, `EXTERNAL_SYMBOLS`) have been covered so an `OUTGOING`-only warm region
//!   never falsely suppresses an `INCOMING` caller scan, a `SAME_PACKAGE` sibling scan, a
//!   `SAME_CLASS_REFS`/`EXTERNAL_SYMBOLS` request, or a `DECOMPILED` source request.
//! - **Method-windowed lazy recovery**: focusing on specific method(s) inside a large class
//!   recovers only the targeted method(s), skipping unrelated sibling methods.
//! - **Zero-false-negative `CpBloom` pruning**: 256-byte constant-pool Bloom fingerprints skip
//!   non-matching classes in `O(1)` during `IncomingRefs` and [`FocusSession::focus_query`] while
//!   guaranteeing exact item-for-item equivalence with direct [`crate::Engine::query`].

mod hot_region;
mod session;

pub use hot_region::{BoundaryHit, HotRegionSummary, HotRegionTracker, RegionCoverage};
pub use session::FocusSession;

use jarde_java::{EmissionStyle, SourceTarget};
use jarde_jvm::ir::Quality;
use jarde_query::query::QueryReport;
use jarde_reader::model::{
    Diagnostic, ExecutionReport, JvmBytes, PhysicalDefinitionId, PhysicalMethodId, SymbolRef,
};
use serde::{Deserialize, Serialize};

/// Starting point of one focus investigation.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FocusSeed {
    /// Internal JVM binary class name (e.g. `org/apache/commons/lang3/ArrayUtils`).
    ClassName { internal_name: JvmBytes },
    /// Exact physical class definition identity.
    ClassDefinition { definition: PhysicalDefinitionId },
    /// Specific method(s) inside an owner class — activates method-windowed lazy recovery and
    /// method-scoped outgoing call extraction, skipping unrelated sibling methods.
    Method {
        owner: JvmBytes,
        name: JvmBytes,
        /// Optional JVM method descriptor; when `None`, focuses every overload with `name`.
        descriptor: Option<JvmBytes>,
    },
    /// Arbitrary JVM symbol reference (`Class`, `Method`, or `Field`).
    Symbol { symbol: SymbolRef },
}

/// How [`FocusSession::focus`] expands outward from its seed.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FocusStrategy {
    /// Expand superclass, interfaces, `InnerClasses`, `NestHost`/`NestMembers`, and
    /// `PermittedSubclasses` (header-only boundary materialization unless promoted).
    Hierarchy { depth: u32 },
    /// Expand outgoing method/field/type targets referenced by core classes (or focused methods).
    OutgoingCalls { depth: u32 },
    /// Expand incoming callers/referrers across the physical scope, pruned via `CpBloom`.
    IncomingRefs { depth: u32 },
    /// Include same-package sibling classes on the outer boundary.
    SamePackage,
    /// Include same-class self-referencing method calls and field references without re-enqueueing.
    SameClassRefs,
    /// Collect deterministic summaries of references to classes/members external to the snapshot.
    ExternalSymbols,
}

/// How much Java decompilation [`FocusSession::focus`] performs on `core_classes`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusRecoveryMode {
    /// Structure, edges, and hot-region boundaries only (no Java source recovery).
    #[default]
    None,
    /// Recover only the focused method(s) (method-windowed lazy recovery; skips sibling methods).
    CoreMethodsOnly,
    /// Recover full class source for every class in `core_classes` (boundary classes stay header-only).
    CoreClasses,
}

/// Explicit finite expansion limits for one [`FocusWindow`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusWindowBudget {
    pub max_core_classes: usize,
    pub max_boundary_classes: usize,
    pub max_depth: u32,
}

impl Default for FocusWindowBudget {
    fn default() -> Self {
        Self {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 1,
        }
    }
}

/// One focus investigation request: seed, expansion strategies, finite budget, and recovery mode.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusWindow {
    pub seed: FocusSeed,
    pub strategies: Vec<FocusStrategy>,
    pub budget: FocusWindowBudget,
    pub recovery: FocusRecoveryMode,
    pub source_target: SourceTarget,
    pub style: EmissionStyle,
}

impl FocusWindow {
    /// Convenience constructor for a foreground-fast neighborhood (`Hierarchy(1)` +
    /// `OutgoingCalls(1)`, no full-JAR scan) around `seed`.
    pub fn foreground(seed: FocusSeed, source_target: SourceTarget) -> Self {
        Self {
            seed,
            strategies: vec![
                FocusStrategy::Hierarchy { depth: 1 },
                FocusStrategy::OutgoingCalls { depth: 1 },
            ],
            budget: FocusWindowBudget::default(),
            recovery: FocusRecoveryMode::None,
            source_target,
            style: EmissionStyle::Ergonomic,
        }
    }
}

/// Semantic kind of one directed edge discovered in a hot region.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusEdgeKind {
    Extends,
    Implements,
    InnerOrNest,
    Permits,
    Calls,
    ReferencesField,
    ReferencesType,
    IncomingRef,
}

/// One directed typed edge between two physical class definitions inside a snapshot.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Hash, Serialize, Deserialize)]
pub struct FocusEdge {
    pub from: PhysicalDefinitionId,
    pub to: PhysicalDefinitionId,
    pub kind: FocusEdgeKind,
    /// Optional member label (`name:descriptor`) for call/field edges.
    pub member: Option<String>,
}

/// One deterministic summary of a reference from a snapshot class to a class or member external
/// to the snapshot.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Hash, Serialize, Deserialize)]
pub struct FocusExternalSymbol {
    pub from: PhysicalDefinitionId,
    pub target_class: String,
    pub kind: FocusEdgeKind,
    /// Optional member label (`name:descriptor`) for call/field references.
    pub member: Option<String>,
}

/// One method recovered under method-windowed lazy recovery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusMethodSlice {
    pub method: PhysicalMethodId,
    pub name: String,
    pub descriptor: String,
    pub quality: Quality,
    pub has_quote: bool,
    pub text: String,
}

/// One class recovered as part of a hot region's `core_classes`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusClassSlice {
    pub definition: PhysicalDefinitionId,
    pub declared_class: String,
    pub has_quote: bool,
    pub text: String,
}

/// Closure summary materialized by one [`FocusSession::focus`] invocation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusClosure {
    pub region_id: Option<String>,
    pub seed_classes: Vec<PhysicalDefinitionId>,
    pub core_classes: Vec<PhysicalDefinitionId>,
    pub boundary_classes: Vec<PhysicalDefinitionId>,
    pub edges: Vec<FocusEdge>,
    #[serde(default)]
    pub external_symbols: Vec<FocusExternalSymbol>,
    pub depth: u32,
    pub coverage_bits: u8,
    pub coverage_labels: Vec<String>,
}

/// Cumulative measurable telemetry for one [`FocusSession`].
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusStats {
    pub hot_region_hits: u64,
    pub hot_region_misses: u64,
    pub boundary_promotions: u64,
    pub bloom_entries: u64,
    pub bloom_pruned_classes: u64,
    pub bloom_passed_classes: u64,
    pub core_classes_materialized: u64,
    pub boundary_headers_materialized: u64,
    pub methods_recovered: u64,
    pub methods_skipped_by_window: u64,
}

/// Result of one [`FocusSession::focus`] call.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusReport {
    /// `true` when the request was served directly from an already-warm hot region covering the
    /// requested depth, analytical directions, and recovery level.
    pub hot_region_hit: bool,
    /// `true` when at least one seed was promoted from a region's outer `boundary_classes` into
    /// `core_classes`.
    pub promoted_from_boundary: bool,
    pub closure: FocusClosure,
    pub class_slices: Vec<FocusClassSlice>,
    pub method_slices: Vec<FocusMethodSlice>,
    /// Sibling methods skipped inside focused classes during method-windowed lazy recovery.
    pub skipped_sibling_methods: u64,
    pub execution: ExecutionReport,
    pub diagnostics: Vec<Diagnostic>,
    pub stats: FocusStats,
}

/// Result of a `CpBloom`-accelerated [`FocusSession::focus_query`] call.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusQueryReport {
    pub report: QueryReport,
    pub bloom_used: bool,
    pub bloom_pruned_classes: u64,
    pub bloom_passed_classes: u64,
}

/// Result of explicit Tier-0 [`FocusSession::warm_bloom`] warming.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BloomWarmReport {
    pub classes_seen: u64,
    pub blooms_built: u64,
    pub blooms_already_warm: u64,
    pub bloom_bytes_total: u64,
    pub execution: ExecutionReport,
}

/// Result of [`FocusSession::export_hot_region`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusExportReport {
    pub output_dir: String,
    pub manifest_path: Option<String>,
    pub files_written: Vec<String>,
    pub report: FocusReport,
}

fn default_max_pinned_containers() -> usize {
    16
}

/// Configuration bounds for one [`FocusSession`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FocusSessionConfig {
    pub max_regions: usize,
    pub max_bloom_entries: usize,
    pub max_header_entries: usize,
    pub max_recovered_classes: usize,
    pub max_recovered_methods: usize,
    /// When `true`, `focus_query` warms missing `CpBloom` entries on the first scan so subsequent
    /// queries in the same session get O(1) Bloom pruning automatically.
    pub auto_warm_bloom_on_query: bool,
    /// Maximum number of active container directories (`ContainerFactsHandle`) pinned in LRU
    /// order for this session to avoid repeatedly decompressing nested JARs in enterprise WARs.
    #[serde(default = "default_max_pinned_containers")]
    pub max_pinned_containers: usize,
}

impl Default for FocusSessionConfig {
    fn default() -> Self {
        Self {
            max_regions: 16,
            max_bloom_entries: 65_536,
            max_header_entries: 4_096,
            max_recovered_classes: 128,
            max_recovered_methods: 512,
            auto_warm_bloom_on_query: true,
            max_pinned_containers: default_max_pinned_containers(),
        }
    }
}
