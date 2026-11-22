//! S3a-4.8 acceptance gate, the resource plane of the fixed-real-package layer (design.md D9
//! item 3: 「资源与按需：……类级恢复……各自测读取/Body/IR 次数、时间、RSS、预算与取消」，and
//! the gate's standing requirement that the logical cost and the actual cost be reported as
//! separate columns). The s38 probe froze the quality denominator over the 59 classes / 610
//! methods of the family-level environment; s39 turned two families plus the holdout into a
//! compile-and-run matrix. This probe collects the **recovery phase's resource evidence** over
//! the same denominator:
//!
//! * every candidate class is recovered once through the public [`Engine::class_source`] entry,
//!   under its **own default task budget** (`task_budget(&[])`) and its **own measurement**: the
//!   budget's [`Budget::usage`] snapshot after the call is the class's row;
//! * the row splits the usage snapshot into the **logical cost** columns (the billing
//!   dimensions: `analysis_steps`, `ir_items`, `output_bytes`, `method_bodies`, `class_headers`,
//!   ...) and the **actual time** column (`elapsed_millis`, which `usage()` observes live) — the
//!   two planes design.md requires to be kept apart, because the billing dimensions are
//!   deterministic work counters while the clock is machine-relative;
//! * the logical totals are pinned exactly (deterministic data), the elapsed side gets a wide
//!   guard rail only — no absolute time is pinned (D9: thresholds are frozen from repeated
//!   baselines, not invented; this probe records the baseline it saw and states the guard's
//!   margin basis);
//! * the **holdout keeps its own partition**: the s39 rule (ascending byte-lexicographic sort of
//!   the 59 internal names, tail 8) computes the 8 holdout classes, and their resource rows and
//!   totals are reported and pinned separately from the development set — never merged. A class
//!   named by both a development family and the holdout (`org/bouncycastle/util/StringList`,
//!   exactly as in s39) reports its one measurement under the holdout partition, so a holdout
//!   number cannot leak into a development total.
//!
//! # RSS: not collected, the S0 RSS gate keeps its original record
//!
//! The repository has **no RSS collection facility to reuse**: the budget/usage dimensions are
//! billing counters, not memory (docs/support-matrix.md:「内存代理不是 RSS」…「真峰值 RSS 今天
//! 没有第二条路径（无 allocator 仪表）」; README:「限制不承诺进程 RSS 或硬实时中断」), and no
//! `getrusage`/allocator instrumentation exists anywhere in the tree. This slice therefore
//! invents no collection mechanism: the output records `rss.collected = false`, and the S0 RSS
//! gate keeps its original record.
//!
//! # Source and portability of the jar
//!
//! The bcprov jar is an **external, read-only** file of the local workspace, not a repository
//! fixture (2.9 MB — deliberately not vendored here). The location is the same constant the
//! s38/s39 probes pin and can be overridden with `JARDE_S40_BCPROV_JAR`.
//!
//! Run with:
//!
//! ```text
//! cargo test -p jarde --test s40_bcprov_resource_gate -- --ignored
//! ```
//!
//! Setting `JARDE_S40_RESOURCE_OUTPUT=<file>` additionally writes the whole resource table —
//! budget defaults, per-partition totals and pins, the elapsed guard with its observed values,
//! the RSS record, and the per-class rows — as one JSON document (the s38 `JARDE_S38_PROBE_OUTPUT`
//! convention). Determinism is not asserted in-test; it is the convention of running the probe
//! twice and comparing the two JSON documents **after stripping the elapsed fields**
//! (`rows[*].elapsed_millis` and `*.observed_*_millis`), which are the only machine-relative
//! values in the document. Every logical field must compare byte for byte.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::collections::BTreeSet;
use std::io::{Cursor, Write};
use std::path::PathBuf;

/// Where the external read-only bcprov jar lives on the probe machine (source of the candidate
/// classes; see the module header). Overridable with `JARDE_S40_BCPROV_JAR`.
const BCPROV_JAR: &str = "/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar";

/// The s38 candidate table, verbatim (family order fixed): the resource gate runs over the same
/// denominator the quality probe froze, so the resource rows line up with the quality rows
/// class for class. Names were verified against the jar's entries in s38/s39 and are re-verified
/// here before any measurement is taken.
const CONTINUITY_FAMILY: &[&str] = &[
    "org/bouncycastle/jcajce/PKIXCertStore",
    "org/bouncycastle/jcajce/PKIXCertStoreSelector",
    "org/bouncycastle/jcajce/PKIXCertStoreSelector$1",
    "org/bouncycastle/jcajce/PKIXCertStoreSelector$Builder",
    "org/bouncycastle/jcajce/PKIXCRLStore",
    "org/bouncycastle/jcajce/PKIXCRLStoreSelector",
    "org/bouncycastle/jcajce/PKIXCRLStoreSelector$1",
    "org/bouncycastle/jcajce/PKIXCRLStoreSelector$Builder",
    "org/bouncycastle/jce/provider/PKIXNameConstraintValidator",
    "org/bouncycastle/jce/provider/PKIXNameConstraintValidatorException",
    "org/bouncycastle/math/ec/LongArray",
];

const GENERIC_CONTAINER_FAMILY: &[&str] = &[
    "org/bouncycastle/util/Store",
    "org/bouncycastle/util/Selector",
    "org/bouncycastle/util/Iterable",
    "org/bouncycastle/util/CollectionStore",
    "org/bouncycastle/util/StringList",
    "org/bouncycastle/util/StreamParser",
    "org/bouncycastle/util/Memoable",
    "org/bouncycastle/util/Encodable",
];

const UTIL_STATIC_FAMILY: &[&str] = &[
    "org/bouncycastle/util/Arrays",
    "org/bouncycastle/util/Arrays$Iterator",
    "org/bouncycastle/util/Strings",
    "org/bouncycastle/util/Strings$StringListImpl",
    "org/bouncycastle/util/Pack",
    "org/bouncycastle/util/BigIntegers",
    "org/bouncycastle/util/IPAddress",
];

const MATH_REGION_FAMILY: &[&str] = &[
    "org/bouncycastle/math/ec/SimpleBigDecimal",
    "org/bouncycastle/math/ec/Tnaf",
    "org/bouncycastle/math/ec/WNafUtil",
    "org/bouncycastle/math/ec/ECPoint",
    "org/bouncycastle/math/ec/ECCurve",
    "org/bouncycastle/math/ec/ECFieldElement",
    "org/bouncycastle/math/ec/AbstractECMultiplier",
    "org/bouncycastle/math/ec/ECMultiplier",
    "org/bouncycastle/math/ec/ECConstants",
    "org/bouncycastle/math/ec/PreCompInfo",
];

const ASN1_BASE_FAMILY: &[&str] = &[
    "org/bouncycastle/asn1/ASN1Object",
    "org/bouncycastle/asn1/ASN1EncodableVector",
    "org/bouncycastle/asn1/ASN1Integer",
    "org/bouncycastle/asn1/ASN1Boolean",
    "org/bouncycastle/asn1/ASN1Null",
    "org/bouncycastle/asn1/ASN1Sequence",
    "org/bouncycastle/asn1/ASN1ObjectIdentifier",
    "org/bouncycastle/asn1/OIDTokenizer",
    "org/bouncycastle/asn1/ASN1TaggedObject",
    "org/bouncycastle/asn1/ASN1InputStream",
    "org/bouncycastle/asn1/DERIA5String",
    "org/bouncycastle/asn1/DERBoolean",
    "org/bouncycastle/asn1/DERInteger",
    "org/bouncycastle/asn1/DERSequence",
];

const EXCEPTION_FAMILY: &[&str] = &[
    "org/bouncycastle/util/MemoableResetException",
    "org/bouncycastle/util/StoreException",
    "org/bouncycastle/util/StreamParsingException",
    "org/bouncycastle/util/io/StreamOverflowException",
    "org/bouncycastle/util/encoders/DecoderException",
    "org/bouncycastle/util/encoders/EncoderException",
    "org/bouncycastle/asn1/ASN1Exception",
    "org/bouncycastle/asn1/ASN1ParsingException",
    "org/bouncycastle/util/test/TestFailedException",
];

/// The families with their recorded labels (11 + 8 + 7 + 10 + 14 + 9 = 59). The label travels on
/// the resource row so a partition's table can be read family by family.
const FAMILY_LABELS: &[(&str, &[&str])] = &[
    ("continuity", CONTINUITY_FAMILY),
    ("generic-container", GENERIC_CONTAINER_FAMILY),
    ("util-static", UTIL_STATIC_FAMILY),
    ("math-region", MATH_REGION_FAMILY),
    ("asn1-base", ASN1_BASE_FAMILY),
    ("exception", EXCEPTION_FAMILY),
];

/// The whole denominator universe as `(family, internal name)` pairs, family order fixed.
fn denominator_universe() -> Vec<(&'static str, &'static str)> {
    FAMILY_LABELS
        .iter()
        .flat_map(|(family, names)| names.iter().map(move |name| (*family, *name)))
        .collect()
}

/// The holdout: the s39 rule — all 59 internal names sorted ascending byte-lexicographically,
/// tail 8 — computed here so the partition stays executable, and pinned against the names s39
/// recorded so a table drift cannot move the holdout silently.
fn holdout_tail8(universe: &[(&'static str, &'static str)]) -> BTreeSet<&'static str> {
    let mut sorted: Vec<&str> = universe.iter().map(|(_, name)| *name).collect();
    sorted.sort_unstable();
    assert_eq!(
        sorted.len(),
        59,
        "the denominator universe is the s38 table"
    );
    sorted[sorted.len() - 8..]
        .iter()
        .copied()
        .collect::<BTreeSet<&str>>()
}

// ---------------------------------------------------------------------------------------------
// The pinned values
// ---------------------------------------------------------------------------------------------

/// The pinned exact logical-cost totals, per partition (deterministic billing data, measured by
/// the probe's own runs; the double-run convention in the module header is what keeps them
/// honest). The elapsed side has no pin — only the guard below.
///
/// The development totals were refreshed when the Selector-shape projection (`516ad360`)
/// recovered three more class headers on this denominator: a controlled pre/post measurement at
/// `516ad360~1` shows the whole drift is that flip's own cells — `PKIXCertStoreSelector` +11
/// AnalysisSteps, `PKIXCRLStoreSelector` +11, `CollectionStore` +1305 steps and +39 IrItems,
/// every other class's billing byte-identical, holdout untouched. The same measurement is the
/// gate's evidence that the new projection path bills into the same dimensions as the work it
/// performs. The S4 account gate (A4.1, `jre_region_summary_account_mismatch`) later added its
/// own per-method proof pass on top: +8,104 AnalysisSteps over the 59-class development
/// partition (~+0.16%), holdout billed the same way, every other dimension byte-identical.
///
/// The S4-5.6 refresh accounts two later flips, measured the same controlled way:
///
/// * `2c29160e` (S4-5.2, loop-break-body published-account composition):
///   `org/bouncycastle/math/ec/WNafUtil` +66 AnalysisSteps (+0 IrItems), from
///   `summaries_of`/`composed_account` on candidate routes;
/// * `20ae9897` (S4-5.4, unified trial rollback + acceptance-domain predicate replacement):
///   6 development classes +1,190 AnalysisSteps and +106 IrItems — `PKIXNameConstraintValidator`
///   +630 steps / +88 IrItems, `LongArray` +356 / +0, `ASN1ObjectIdentifier` +160 / +4,
///   `ASN1TaggedObject` +20 / +2, `ASN1Sequence` +12 / +6, `ECFieldElement` +12 / +6 — from
///   `contains_guard_or_nested_try` + `summaries_of` acceptance accounting and clean rollback
///   of previously visited-polluted continuation trials. All 44 other development classes, all
///   8 holdout classes, and all 15 other billing dimensions (`output_bytes`, `ir_edges`,
///   `method_bodies`, …) are byte-identical (`0` delta), and `s38_bcprov_family_probe` across
///   all 59 classes / 610 methods is byte-identical.
const DEVELOPMENT_TOTAL_ANALYSIS_STEPS: u64 = 4_981_431;
const DEVELOPMENT_TOTAL_IR_ITEMS: u64 = 4_965_645;
const HOLDOUT_TOTAL_ANALYSIS_STEPS: u64 = 388_268;
const HOLDOUT_TOTAL_IR_ITEMS: u64 = 68_942;

/// The elapsed guard rail: the sum of all 59 per-class `elapsed_millis` readings must stay under
/// it. The basis (stated in the output too) is the probe's own observed whole-table time with a
/// several-fold margin — a machine-relative guard, never a pinned absolute time.
const ELAPSED_GUARD_MILLIS: u64 = 60_000;
const ELAPSED_GUARD_BASIS: &str = "the probe's own runs observed a whole-table elapsed sum of \
~6.5 s (s38/s39 measured the same 59-class recovery at ~6-8 s wall); 60 s is that observation \
with a roughly nine-fold margin on the probe machine and still a roughly three-fold margin on a \
machine three times slower. Machine-relative guard rail, not an absolute time promise (D9 \
freezes thresholds from repeated baselines; this probe records the baseline it observed \
alongside)";

// ---------------------------------------------------------------------------------------------
// The collected resource data
// ---------------------------------------------------------------------------------------------

/// The logical-cost columns of one `budget.usage()` reading: every `UsageSnapshot` billing
/// dimension, under its own field name, **without** `elapsed_millis` — the clock is the row's
/// separate column, so the deterministic fields stay byte-comparable across runs.
#[derive(Debug, Default, serde::Serialize)]
struct UsageLogical {
    input_bytes: u64,
    archive_entries: u64,
    entry_bytes: u64,
    read_bytes: u64,
    class_bytes: u64,
    attribute_bytes: u64,
    code_bytes: u64,
    result_items: u64,
    output_bytes: u64,
    class_headers: u64,
    method_bodies: u64,
    ir_items: u64,
    ir_edges: u64,
    analysis_steps: u64,
    normalization_clones: u64,
    nested_depth: u64,
    dependency_depth: u64,
}

impl UsageLogical {
    fn of(usage: &UsageSnapshot) -> Self {
        Self {
            input_bytes: usage.input_bytes,
            archive_entries: usage.archive_entries,
            entry_bytes: usage.entry_bytes,
            read_bytes: usage.read_bytes,
            class_bytes: usage.class_bytes,
            attribute_bytes: usage.attribute_bytes,
            code_bytes: usage.code_bytes,
            result_items: usage.result_items,
            output_bytes: usage.output_bytes,
            class_headers: usage.class_headers,
            method_bodies: usage.method_bodies,
            ir_items: usage.ir_items,
            ir_edges: usage.ir_edges,
            analysis_steps: usage.analysis_steps,
            normalization_clones: usage.normalization_clones,
            nested_depth: usage.nested_depth,
            dependency_depth: usage.dependency_depth,
        }
    }

    fn add(&mut self, other: &Self) {
        self.input_bytes += other.input_bytes;
        self.archive_entries += other.archive_entries;
        self.entry_bytes += other.entry_bytes;
        self.read_bytes += other.read_bytes;
        self.class_bytes += other.class_bytes;
        self.attribute_bytes += other.attribute_bytes;
        self.code_bytes += other.code_bytes;
        self.result_items += other.result_items;
        self.output_bytes += other.output_bytes;
        self.class_headers += other.class_headers;
        self.method_bodies += other.method_bodies;
        self.ir_items += other.ir_items;
        self.ir_edges += other.ir_edges;
        self.analysis_steps += other.analysis_steps;
        self.normalization_clones += other.normalization_clones;
        self.nested_depth = self.nested_depth.max(other.nested_depth);
        self.dependency_depth = self.dependency_depth.max(other.dependency_depth);
    }
}

/// One class's resource row: the outcome, the logical cost columns, and the actual time column.
#[derive(Debug, serde::Serialize)]
struct ClassResourceRow {
    class: &'static str,
    family: &'static str,
    /// `development` or `holdout` — the s39 partition rule; the partitions' totals never merge.
    partition: &'static str,
    /// `performed`, `ambiguous`, `incomplete` or `error` — the public entry's own outcome.
    request: &'static str,
    detail: Option<String>,
    /// The logical cost columns of this class's own default budget after the call.
    usage: UsageLogical,
    /// The actual time the class's own budget observed (`usage().elapsed_millis`, live at the
    /// call) — machine-relative, single column, never pinned.
    elapsed_millis: u64,
}

/// One partition's totals: the logical sums (with the exact pins the test asserts) and the
/// observed elapsed side, which floats.
#[derive(Debug, serde::Serialize)]
struct PartitionBlock {
    partition: &'static str,
    classes: usize,
    totals: UsageLogical,
    pinned_total_analysis_steps: u64,
    pinned_total_ir_items: u64,
    observed_elapsed_millis: u64,
}

/// The default task budget the probe runs each class under (`task_budget(&[])`), as recorded
/// data — the resource gate's per-request ceilings are part of the evidence.
#[derive(Debug, serde::Serialize)]
struct BudgetDefaults {
    analysis_steps: u64,
    ir_items: u64,
    ir_edges: u64,
    normalization_clones: u64,
    output_bytes: u64,
    class_headers: u64,
    method_bodies: u64,
    elapsed_millis: u64,
}

impl BudgetDefaults {
    fn of(limits: &Limits) -> Self {
        Self {
            analysis_steps: limits.analysis_steps,
            ir_items: limits.ir_items,
            ir_edges: limits.ir_edges,
            normalization_clones: limits.normalization_clones,
            output_bytes: limits.output_bytes,
            class_headers: limits.class_headers,
            method_bodies: limits.method_bodies,
            elapsed_millis: limits.elapsed_millis,
        }
    }
}

/// The elapsed guard rail as recorded output: the limit, its stated basis, and the values the
/// run observed (floating, machine-relative — the guard is asserted, the observations are not).
#[derive(Debug, serde::Serialize)]
struct ElapsedGuard {
    limit_millis: u64,
    basis: &'static str,
    observed_sum_millis: u64,
    observed_max_millis: u64,
}

/// The RSS record: the gate's RSS question, answered honestly for this slice.
#[derive(Debug, serde::Serialize)]
struct RssRecord {
    collected: bool,
    /// Why there is nothing to collect: the tree has no RSS facility to reuse (the usage
    /// dimensions are billing counters, not memory; no allocator instrumentation exists), and
    /// this slice invents no collection mechanism. The S0 RSS gate keeps its original record.
    note: &'static str,
}

#[derive(Debug, serde::Serialize)]
struct S40Output {
    budget_defaults: BudgetDefaults,
    development: PartitionBlock,
    holdout: PartitionBlock,
    elapsed_guard: ElapsedGuard,
    rss: RssRecord,
    rows: Vec<ClassResourceRow>,
}

// ---------------------------------------------------------------------------------------------
// The environment: the s38/s39 family-level assembly (the whole jar as the application domain's
// one root, the frozen platform headers as the parent boot domain), through the public entry.
// ---------------------------------------------------------------------------------------------

/// The platform headers the probe provides, exactly the frozen Java 8 headers the engine suites
/// pin (`tests/s38_bcprov_family_probe.rs` uses the same table).
const PLATFORM_CLASSES: &[(&[u8], &[u8])] = &[
    (
        b"java/io/Serializable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/io/Serializable.class"
        ),
    ),
    (
        b"java/lang/CharSequence.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/CharSequence.class"
        ),
    ),
    (
        b"java/lang/Cloneable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Cloneable.class"
        ),
    ),
    (
        b"java/lang/Comparable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Comparable.class"
        ),
    ),
    (
        b"java/lang/Iterable.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Iterable.class"
        ),
    ),
    (
        b"java/lang/Object.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/Object.class"
        ),
    ),
    (
        b"java/lang/String.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/lang/String.class"
        ),
    ),
    (
        b"java/util/AbstractCollection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractCollection.class"
        ),
    ),
    (
        b"java/util/AbstractList.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/AbstractList.class"
        ),
    ),
    (
        b"java/util/ArrayList.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/ArrayList.class"
        ),
    ),
    (
        b"java/util/Collection.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/Collection.class"
        ),
    ),
    (
        b"java/util/List.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/List.class"
        ),
    ),
    (
        b"java/util/RandomAccess.class",
        include_bytes!(
            "../crates/jarde-java/tests/fixtures/s2b-declared-local-consumer-r5/platform/java/util/RandomAccess.class"
        ),
    ),
];

fn class_request(content: &[ArtifactSnapshot], class_name: &str) -> ClassSourceRequest {
    let container = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
        origin: ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".to_owned()),
            steps: Vec::new(),
        },
        prefix: ArchiveNameBytes(Vec::new()),
    };
    let app = LoaderId("app".to_owned());
    let boot = LoaderId("boot".to_owned());
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: EnvironmentRequest {
            snapshot: content[0].id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::ExplicitDomains {
                domains: vec![
                    LoadDomain {
                        loader: app.clone(),
                        parent_loader: Some(boot.clone()),
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![container(&content[0])],
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                    LoadDomain {
                        loader: boot,
                        parent_loader: None,
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![container(&content[1])],
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                ],
                providers: Vec::new(),
            },
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: app,
        },
    }
}

fn jar_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("the platform entry starts");
            let mut writer = config.wrap(&mut entry);
            writer
                .write_all(bytes)
                .expect("the platform bytes are written");
            let (_, descriptor) = writer.finish().expect("the platform entry closes");
            entry
                .finish(descriptor)
                .expect("the platform entry finishes");
        }
        archive.finish().expect("the platform archive finishes");
    }
    output.into_inner()
}

/// One partition's totals from the rows: the logical sums, the exact pins (recorded beside the
/// sums they must equal), and the observed elapsed side.
fn partition_block(rows: &[ClassResourceRow], partition: &'static str) -> PartitionBlock {
    let members: Vec<&ClassResourceRow> = rows
        .iter()
        .filter(|row| row.partition == partition)
        .collect();
    let mut totals = UsageLogical::default();
    for row in &members {
        totals.add(&row.usage);
    }
    PartitionBlock {
        partition,
        classes: members.len(),
        pinned_total_analysis_steps: match partition {
            "development" => DEVELOPMENT_TOTAL_ANALYSIS_STEPS,
            _ => HOLDOUT_TOTAL_ANALYSIS_STEPS,
        },
        pinned_total_ir_items: match partition {
            "development" => DEVELOPMENT_TOTAL_IR_ITEMS,
            _ => HOLDOUT_TOTAL_IR_ITEMS,
        },
        observed_elapsed_millis: members.iter().map(|row| row.elapsed_millis).sum(),
        totals,
    }
}

#[test]
#[ignore = "needs the external read-only bcprov jar (see the module header): `cargo test -p jarde --test s40_bcprov_resource_gate -- --ignored`; the location can be overridden with JARDE_S40_BCPROV_JAR"]
fn bcprov_resource_gate_records_per_class_recovery_costs() {
    let jar_path = std::env::var("JARDE_S40_BCPROV_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR));
    let bcprov_bytes = std::fs::read(&jar_path)
        .expect("the external bcprov jar is readable (see the module header for the location)");
    // The candidate table is probe input, so it is checked against the jar's own entries, as in
    // s38/s39: a mistyped internal name must fail loudly instead of producing a phantom row.
    let universe = denominator_universe();
    let jar_class_entries: BTreeSet<String> = rawzip::ZipArchive::from_slice(&bcprov_bytes)
        .expect("the bcprov jar reads as a zip")
        .entries()
        .filter_map(|entry| {
            let path = entry
                .expect("the bcprov entry header reads")
                .file_path()
                .try_normalize()
                .expect("the bcprov entry path normalizes")
                .as_ref()
                .to_owned();
            path.ends_with(".class").then_some(path)
        })
        .collect();
    for (_, name) in &universe {
        assert!(
            jar_class_entries.contains(&format!("{name}.class")),
            "{name} is not a class entry of the bcprov jar"
        );
    }

    // The holdout partition, computed and pinned (the s39 rule and its recorded tail).
    let holdout = holdout_tail8(&universe);
    assert_eq!(
        holdout,
        BTreeSet::from([
            "org/bouncycastle/util/StreamParsingException",
            "org/bouncycastle/util/StringList",
            "org/bouncycastle/util/Strings",
            "org/bouncycastle/util/Strings$StringListImpl",
            "org/bouncycastle/util/encoders/DecoderException",
            "org/bouncycastle/util/encoders/EncoderException",
            "org/bouncycastle/util/io/StreamOverflowException",
            "org/bouncycastle/util/test/TestFailedException",
        ]),
        "the holdout tail-8 of the sorted 59-class denominator is deterministic"
    );

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("the task defaults are a bounded budget");
    let bcprov = engine
        .open(ArtifactInput::bytes(bcprov_bytes), &mut open_budget)
        .expect("the bcprov jar opens as one snapshot");
    let platform = engine
        .open(
            ArtifactInput::bytes(jar_of(PLATFORM_CLASSES)),
            &mut open_budget,
        )
        .expect("the platform header jar opens as one snapshot");
    let content = vec![bcprov.clone(), platform.clone()];

    // ------------------------------------------------------------------
    // The measurement: one default-budget request and one usage reading
    // per class, universe order fixed. Nothing is retried: a budget
    // overrun or cancellation would surface as the row's own outcome and
    // fail the performed assertion below, exactly like s38's convention.
    // ------------------------------------------------------------------
    let mut rows: Vec<ClassResourceRow> = Vec::new();
    for (family, name) in &universe {
        let request = class_request(&content, name);
        let mut budget = task_budget(&[]).expect("the task defaults are a bounded budget");
        let answered = engine.class_source(&content, &request, &mut budget);
        let usage = budget.usage();
        let mut row = ClassResourceRow {
            class: name,
            family,
            partition: if holdout.contains(name) {
                "holdout"
            } else {
                "development"
            },
            request: "error",
            detail: None,
            usage: UsageLogical::of(&usage),
            elapsed_millis: usage.elapsed_millis,
        };
        match answered {
            Ok(OperationOutcome::Performed(_)) => row.request = "performed",
            Ok(OperationOutcome::Ambiguous(candidates)) => {
                row.request = "ambiguous";
                row.detail = Some(format!(
                    "{} candidate(s) bound",
                    candidates.candidates.len()
                ));
            }
            Ok(OperationOutcome::Incomplete(candidates)) => {
                row.request = "incomplete";
                row.detail = Some(format!(
                    "{} candidate(s) confirmed; stop: {:?}",
                    candidates.candidates.len(),
                    candidates.execution
                ));
            }
            Err(error) => row.detail = Some(error.to_string()),
        }
        rows.push(row);
    }

    // ------------------------------------------------------------------
    // The resource gate assertions: structural forms over the whole
    // denominator — no absolute time is promised. Logical costs are exact
    // pins (deterministic billing data); the clock gets a wide guard rail
    // with a stated basis.
    // ------------------------------------------------------------------
    assert_eq!(rows.len(), 59, "the denominator is the s38 table");
    for row in &rows {
        assert_eq!(
            row.request, "performed",
            "{}: the resource gate measures complete class recovery, got {:?}",
            row.class, row.detail
        );
    }

    let development = partition_block(&rows, "development");
    let holdout_block = partition_block(&rows, "holdout");
    assert_eq!(
        development.classes + holdout_block.classes,
        59,
        "every class reports in exactly one partition"
    );
    assert_eq!(development.classes, 51);
    assert_eq!(holdout_block.classes, 8);

    // The exact logical-cost pins, per partition — the deterministic columns.
    assert_eq!(
        development.pinned_total_analysis_steps, development.totals.analysis_steps,
        "the development partition's total AnalysisSteps is pinned"
    );
    assert_eq!(
        development.pinned_total_ir_items, development.totals.ir_items,
        "the development partition's total IrItems is pinned"
    );
    assert_eq!(
        holdout_block.pinned_total_analysis_steps, holdout_block.totals.analysis_steps,
        "the holdout partition's total AnalysisSteps is pinned"
    );
    assert_eq!(
        holdout_block.pinned_total_ir_items, holdout_block.totals.ir_items,
        "the holdout partition's total IrItems is pinned"
    );

    // The elapsed guard rail over the whole table's readings (see ELAPSED_GUARD_BASIS).
    let observed_sum: u64 = rows.iter().map(|row| row.elapsed_millis).sum();
    let observed_max = rows
        .iter()
        .map(|row| row.elapsed_millis)
        .max()
        .expect("the table is non-empty");
    assert!(
        observed_sum < ELAPSED_GUARD_MILLIS,
        "the whole-table elapsed guard rail holds: {observed_sum} ms < {ELAPSED_GUARD_MILLIS} ms"
    );

    if let Ok(output) = std::env::var("JARDE_S40_RESOURCE_OUTPUT") {
        let defaults_budget = task_budget(&[]).expect("the task defaults are a bounded budget");
        let document = S40Output {
            budget_defaults: BudgetDefaults::of(defaults_budget.limits()),
            development,
            holdout: holdout_block,
            elapsed_guard: ElapsedGuard {
                limit_millis: ELAPSED_GUARD_MILLIS,
                basis: ELAPSED_GUARD_BASIS,
                observed_sum_millis: observed_sum,
                observed_max_millis: observed_max,
            },
            rss: RssRecord {
                collected: false,
                note: "no RSS collection facility exists in the tree (the usage dimensions are \
                       billing counters, not memory; docs/support-matrix.md:'真峰值 RSS 今天没有\
                       第二条路径（无 allocator 仪表）'); this slice invents no collection \
                       mechanism and the S0 RSS gate keeps its original record",
            },
            rows,
        };
        std::fs::write(
            output,
            serde_json::to_vec_pretty(&document).expect("the resource document serializes"),
        )
        .expect("the resource output file is written");
    }
}
