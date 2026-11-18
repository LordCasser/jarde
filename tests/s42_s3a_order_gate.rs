//! S3a / A3.5 stage gate (tasks.md 4.8) acceptance probe: the evidence collection for the
//! **ordered-baseline** acceptance clause, taken over the fixed real package
//! (`bcprov-jdk15on-1.52`) under the family-level environment the s38 probe froze
//! ([`tests/s38_bcprov_family_probe.rs`]).
//!
//! The 4.8 acceptance text this probe answers, clause by clause:
//!
//! > 「关闭或拒绝糖化仍有可用完整顺序表示，两问题族/负例/独立保留集及至少一个固定真实包有净恢复收益；
//! > 首个异常、效果轨迹、来源、预算/取消和适用资源门通过，不等待 4.3–4.4，不宣称整个 S3 完成。」
//!
//! | clause | probe section |
//! | --- | --- |
//! | ① 两问题族正例（bcprov 固定真实包） | `two problem families` cells below: per representative, the recovered **statement sequence** is pinned line by line against the bytecode order |
//! | ② 关闭或拒绝糖化仍有可用完整顺序表示 | the same cells assert the pre-4.3/4.4 baseline shape: statement-ized (`ContainsStatements`), structured Java, no fallback, no quoted bytecode, no refused body, no `// jarde:` marker — S3b (4.3/4.4 糖化) is **not implemented yet**, so this *is* the "no sugar" form the clause names, recorded as such |
//! | ③ 负例 | one refusal shape per family, from the committed `p3-compound-lvalue-updates` boundary fixtures: the compound-update claim is not promoted (`+=` absent) and the complete honest statement chain survives with its effects at their bytecode positions |
//! | ④ 独立保留集 | the s39 holdout rule (sorted denominator tail, computed and pinned) selects the classes; three sequential-shape members of those classes are pinned, disjoint from the development set |
//! | ⑤ 首个异常 | statement/segment order keeps the first-throwing operation ahead of the writes and calls it precedes in bytecode (BCI-anchored), on two real-package members |
//! | ⑥ 预算/取消 | zero-body budget and a cancelled token publish no member statements (no half commit), and a real-package budget stop (`Tnaf.tauAdicNaf`) keeps its discarded output discarded |
//! | ⑦ 资源门 | per-class usage rows (`analysis_steps` pinned as the logical cost, `elapsed_millis` guarded, never pinned), JSON written under `JARDE_S42_GATE_OUTPUT` |
//! | ⑧ 净恢复收益 | the honest grid: **coverage data of the ordered shapes over the fixed package** (members walked, complete ordered representations, honest degradations, refusal cells) — *not* a before/after mechanism comparison: this round changes no S3a mechanism, the ordered baseline is the existing capability, and the grid says so |
//!
//! # Development and holdout partition
//!
//! Development cells (problem-family representatives, chosen from the s38 denominator classes
//! named by the gate task — `util/Pack`, `util/Arrays`, `math/ec/Tnaf`,
//! `math/ec/SimpleBigDecimal`):
//!
//! * family 1 (局部更新/赋值值多消费): `Pack.bigEndianToInt([B,I)I` — the `n |= …` read-modify-write
//!   chain over one local, each `off` update statement consumed by the *next* load; and
//!   `Tnaf.approximateDivisionByN(...)` — the long temporary chain where one temporary
//!   (`local8`) is consumed by two later statements and a conditional update (`local12`)
//!   is consumed by the return; and `Arrays.append([B,B)` — one `length` value consumed by
//!   three later statements without re-computation;
//! * family 2 (字段/数组地址/RHS/调用参数顺序): `Pack.intToBigEndian(I,[B,I)V` — four array stores
//!   whose address local is updated *between* the stores, RHS shift order 24/16/8/0; and
//!   `SimpleBigDecimal.<init>(BigInteger,I)V` — two field writes in bytecode order with a
//!   throwing guard ahead of them (this cell also serves ⑤); and
//!   `Pack.bigEndianToLong([B,I)J` — call arguments each evaluated exactly once
//!   (`arg1` plain, `arg1 + 4` computed once).
//!
//! Holdout cells (deterministic rule, independent of this probe's development picks): the
//! ascending byte-lexicographic tail of the 59-class s38 denominator — the same rule and the
//! same pinned eight classes the s39 probe froze. The only sequential-shape members of those
//! classes live in `util/Strings` and `util/Strings$StringListImpl`; three of them are pinned.
//!
//! # Source and conventions
//!
//! The bcprov jar is the same external, read-only file s38/s39 use; `JARDE_S42_BCPROV_JAR`
//! overrides the location. The negative fixtures are the committed patched boundary classes of
//! `tests/fixtures/p3-compound-lvalue-updates/boundaries/patched/`, recovered under the same
//! single-class environment the fixture's own tests use. Run with:
//!
//! ```text
//! cargo test -p jarde --test s42_s3a_order_gate -- --ignored
//! ```

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::collections::BTreeSet;
use std::io::{Cursor, Write};
use std::path::PathBuf;

/// Where the external read-only bcprov jar lives on the probe machine. Overridable with
/// `JARDE_S42_BCPROV_JAR`.
const BCPROV_JAR: &str = "/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar";

// ---------------------------------------------------------------------------------------------
// The s38 denominator universe (the holdout rule's input; family tables copied from the s38/s39
// probes — each probe carries its own input tables).
// ---------------------------------------------------------------------------------------------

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

/// The classes this probe walks: the four development classes and the three holdout classes.
const GATE_CLASSES: &[&str] = &[
    "org/bouncycastle/util/Pack",
    "org/bouncycastle/util/Arrays",
    "org/bouncycastle/math/ec/Tnaf",
    "org/bouncycastle/math/ec/SimpleBigDecimal",
    "org/bouncycastle/util/Strings",
    "org/bouncycastle/util/Strings$StringListImpl",
    "org/bouncycastle/asn1/ASN1InputStream",
];

/// One development cell: (class, member name, raw descriptor, the problem family it carries).
type DevCell = (&'static str, &'static [u8], &'static [u8], &'static str);

/// The development set — one ordered-representation cell per family shape (see the module
/// header). Names and descriptors are the jar's own method-table spellings.
const DEVELOPMENT_CELLS: &[DevCell] = &[
    (
        "org/bouncycastle/util/Pack",
        b"bigEndianToInt",
        b"([BI)I",
        "family-1: local read-modify-write chain + index-update-before-next-load",
    ),
    (
        "org/bouncycastle/util/Pack",
        b"intToBigEndian",
        b"(I[BI)V",
        "family-2: array store order, address updated between stores, RHS shift order",
    ),
    (
        "org/bouncycastle/util/Pack",
        b"bigEndianToLong",
        b"([BI)J",
        "family-2: call arguments each evaluated exactly once",
    ),
    (
        "org/bouncycastle/math/ec/Tnaf",
        b"approximateDivisionByN",
        b"(Ljava/math/BigInteger;Ljava/math/BigInteger;Ljava/math/BigInteger;BII)Lorg/bouncycastle/math/ec/SimpleBigDecimal;",
        "family-1: temporary chain, one temporary consumed twice, conditional update consumed by return",
    ),
    (
        "org/bouncycastle/math/ec/SimpleBigDecimal",
        b"<init>",
        b"(Ljava/math/BigInteger;I)V",
        "family-2: field writes in bytecode order (also the first-exception cell ⑤)",
    ),
    (
        "org/bouncycastle/util/Arrays",
        b"append",
        b"([BB)[B",
        "family-1: one length value consumed three times without re-computation (also ⑤)",
    ),
];

/// The holdout members: (class, member name, raw descriptor). The classes come from the
/// deterministic tail rule below; these are the sequential-shape members of those classes.
const HOLDOUT_CELLS: &[(&str, &[u8], &[u8])] = &[
    (
        "org/bouncycastle/util/Strings",
        b"toLowerCase",
        b"(Ljava/lang/String;)Ljava/lang/String;",
    ),
    (
        "org/bouncycastle/util/Strings",
        b"toByteArray",
        b"(Ljava/lang/String;[BI)I",
    ),
    (
        "org/bouncycastle/util/Strings$StringListImpl",
        b"toStringArray",
        b"()[Ljava/lang/String;",
    ),
];

/// The committed negative fixtures: one refusal shape per family.
const NEGATIVE_FIELD_MULTI_CONSUMER: &[u8] = include_bytes!(
    "../tests/fixtures/p3-compound-lvalue-updates/boundaries/patched/field-multi-consumer/CompoundBoundaryProbe.class"
);
const NEGATIVE_ARRAY_GAP_BEFORE_INDEX: &[u8] = include_bytes!(
    "../tests/fixtures/p3-compound-lvalue-updates/boundaries/patched/array-gap-before-index/CompoundBoundaryProbe.class"
);

/// The frozen platform headers the probe provides (the same table the engine suites pin;
/// `tests/s38_bcprov_family_probe.rs` uses exactly this set for the same environment).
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

// ---------------------------------------------------------------------------------------------
// Environment helpers (the s38 conventions)
// ---------------------------------------------------------------------------------------------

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

/// The single-class environment the negative fixtures' own tests use (`SingleClass` over the
/// one .class snapshot; no helper jar).
fn negative_request(snapshot: &ArtifactSnapshot, class_name: &str) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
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

// ---------------------------------------------------------------------------------------------
// Reading the recovered presentation
// ---------------------------------------------------------------------------------------------

fn member_of<'a>(
    report: &'a ClassSourceReport,
    name: &[u8],
    descriptor: &[u8],
) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0 == name && method.item.descriptor.raw().0 == descriptor
        })
        .unwrap_or_else(|| {
            panic!(
                "member {}{} is in the walked class",
                String::from_utf8_lossy(name),
                String::from_utf8_lossy(descriptor)
            )
        })
}

/// The usage snapshot any execution plane ends with (its own closing counts).
fn usage_of(execution: &ExecutionReport) -> &UsageSnapshot {
    match execution {
        ExecutionReport::Complete { usage }
        | ExecutionReport::Partial { usage, .. }
        | ExecutionReport::Cancelled { usage, .. }
        | ExecutionReport::Failed { usage, .. } => usage,
    }
}

/// The `Recovered` half of one member, or a panic that names the cell.
fn recovered_of(method: &ClassSourceMethod) -> &RecoveryReport {
    match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!(
            "member {}{} did not recover: {:?}",
            String::from_utf8_lossy(&method.item.name.raw().0),
            String::from_utf8_lossy(&method.item.descriptor.raw().0),
            other
        ),
    }
}

/// The recovered body's statement lines: the artifact's envelope comments are dropped, the
/// text between the body braces is kept, trimmed, in order.
fn body_lines(text: &str) -> Vec<&str> {
    let start = text
        .find('{')
        .unwrap_or_else(|| panic!("the recovered artifact has a body block:\n{text}"));
    let end = text
        .rfind('}')
        .unwrap_or_else(|| panic!("the recovered artifact closes its body:\n{text}"));
    text[start + 1..end]
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect()
}

fn line_index(lines: &[&str], needle: &str, cell: &str) -> usize {
    lines
        .iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("{cell}: the statement {needle:?} is in the recovered body"))
}

fn assert_body_is(actual: &[&str], expected: &[&str], cell: &str) {
    assert_eq!(
        actual,
        expected,
        "{cell}: the recovered statement sequence drifted:\n{}",
        actual.join("\n")
    );
}

/// Clause ②'s complete-ordered-representation shape: statement-ized structured Java, no
/// fallback, no quoted bytecode, no refused body, no explanatory marker — the pre-4.3/4.4
/// baseline form (S3b's sugar is not implemented; this probe records the baseline as such).
fn assert_complete_ordered_representation(method: &ClassSourceMethod, cell: &str) {
    let report = recovered_of(method);
    assert_eq!(report.quality, Quality::Structured, "{cell}: quality");
    assert_eq!(
        report.representation,
        Representation::Java,
        "{cell}: representation"
    );
    assert_eq!(
        report.content,
        RecoveryContent::ContainsStatements,
        "{cell}: the artifact holds statements, not only diagnostics/explanations"
    );
    assert_eq!(report.outcome, RecoveryOutcome::Produced, "{cell}: outcome");
    assert!(
        report.fallbacks.is_empty(),
        "{cell}: no fallback kept the shape from the ordered plane: {:?}",
        report.fallbacks
    );
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "{cell}: the member's own run completed: {:?}",
        report.execution
    );
    assert!(
        !method.text.contains("@bytecode"),
        "{cell}: no region is quoted bytecode:\n{}",
        method.text
    );
    assert!(
        !method.text.contains("jarde_refused_body"),
        "{cell}: no refused-body statement:\n{}",
        method.text
    );
    assert!(
        method.markers.is_empty(),
        "{cell}: no `// jarde:` explanation marker stands in for a statement: {:?}",
        method.markers
    );
}

// ---------------------------------------------------------------------------------------------
// The JSON evidence document (JARDE_S42_GATE_OUTPUT)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, serde::Serialize)]
struct CellRow {
    partition: &'static str,
    class: &'static str,
    member: String,
    descriptor: String,
    families: &'static str,
    quality: String,
    representation: String,
    content: String,
    fallbacks: Vec<&'static str>,
    markers: usize,
    statements: usize,
    complete_ordered_representation: bool,
    usage_analysis_steps: u64,
    usage_elapsed_millis: u64,
}

#[derive(Debug, serde::Serialize)]
struct NegativeRow {
    fixture: &'static str,
    member: &'static str,
    compound_sugar_promoted: bool,
    statement_chain: Vec<String>,
    quality: String,
}

#[derive(Debug, serde::Serialize)]
struct FirstExceptionRow {
    class: &'static str,
    member: &'static str,
    order_facts: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
struct ResourceRow {
    class: &'static str,
    request: &'static str,
    analysis_steps: u64,
    method_bodies: u64,
    output_bytes: u64,
    elapsed_millis: u64,
    analysis_steps_pinned: u64,
    elapsed_guard_millis: u64,
}

#[derive(Debug, serde::Serialize)]
struct BenefitSummary {
    statement: &'static str,
    denominator_classes: usize,
    members_walked: u64,
    members_with_bodies: u64,
    members_structured_java: u64,
    members_statement_bearing: u64,
    members_honest_degradation: u64,
    development_cells: usize,
    development_cells_complete_ordered: usize,
    holdout_cells: usize,
    holdout_cells_complete_ordered: usize,
    negative_cells: usize,
    negative_cells_sugar_refused: usize,
}

#[derive(Debug, serde::Serialize)]
struct GateDocument {
    dev_cells: Vec<CellRow>,
    negative_cells: Vec<NegativeRow>,
    holdout_rule: String,
    holdout_sorted_tail: Vec<&'static str>,
    holdout_cells: Vec<CellRow>,
    first_exception_cells: Vec<FirstExceptionRow>,
    budget_cancel: Vec<String>,
    resources: Vec<ResourceRow>,
    benefit: BenefitSummary,
}

// ---------------------------------------------------------------------------------------------
// The probe
// ---------------------------------------------------------------------------------------------

#[test]
#[ignore = "needs the external read-only bcprov jar (see the module header): `cargo test -p jarde --test s42_s3a_order_gate -- --ignored`; the location can be overridden with JARDE_S42_BCPROV_JAR"]
fn s3a_order_gate_records_the_eight_acceptance_cells() {
    let jar_path = std::env::var("JARDE_S42_BCPROV_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR));
    let bcprov_bytes = std::fs::read(&jar_path)
        .expect("the external bcprov jar is readable (see the module header for the location)");
    // The candidate table is probe input, checked against the jar's own entries as in s38/s39.
    let universe: Vec<&'static str> = [
        CONTINUITY_FAMILY,
        GENERIC_CONTAINER_FAMILY,
        UTIL_STATIC_FAMILY,
        MATH_REGION_FAMILY,
        ASN1_BASE_FAMILY,
        EXCEPTION_FAMILY,
    ]
    .iter()
    .flat_map(|family| family.iter().copied())
    .collect();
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
    for name in universe.iter().chain(GATE_CLASSES.iter()) {
        assert!(
            jar_class_entries.contains(&format!("{name}.class")),
            "{name} is not a class entry of the bcprov jar"
        );
    }

    // Clause ④'s deterministic rule, computed and pinned exactly as s39 froze it: ascending
    // byte-lexicographic sort of the 59-class denominator, tail 8.
    let mut sorted = universe.clone();
    sorted.sort();
    let holdout_classes: Vec<&'static str> = sorted[sorted.len() - 8..].to_vec();
    assert_eq!(
        holdout_classes,
        vec![
            "org/bouncycastle/util/StreamParsingException",
            "org/bouncycastle/util/StringList",
            "org/bouncycastle/util/Strings",
            "org/bouncycastle/util/Strings$StringListImpl",
            "org/bouncycastle/util/encoders/DecoderException",
            "org/bouncycastle/util/encoders/EncoderException",
            "org/bouncycastle/util/io/StreamOverflowException",
            "org/bouncycastle/util/test/TestFailedException",
        ],
        "the holdout tail-8 of the sorted 59-class denominator is deterministic"
    );
    for (class, _, _) in HOLDOUT_CELLS {
        assert!(
            holdout_classes.contains(class),
            "{class} must come from the holdout tail"
        );
    }
    // The partitions are disjoint: no development class is a holdout class.
    for (class, _, _, _) in DEVELOPMENT_CELLS {
        assert!(
            !holdout_classes.contains(class),
            "{class} must not sit in both partitions"
        );
    }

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

    // One family-environment walk per gate class; every clause below reads these reports. The
    // walk asks for the complete evidence selection so the per-instruction records (the BCI
    // -ordered field table clause ⑤ cross-checks) are carried beside the same text — the
    // selection changes no text, which the p3 compound-update suite pins for the same path.
    let mut reports: Vec<(&'static str, ClassSourceReport)> = Vec::new();
    for name in GATE_CLASSES {
        let request = class_request(&content, name);
        let mut budget = task_budget(&[]).expect("the task defaults are a bounded budget");
        let answered = engine.class_source_with_evidence(
            &content,
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        );
        let report = match answered {
            Ok(OperationOutcome::Performed(report)) => report,
            other => panic!("{name}: the gate walk must answer with a report, got {other:?}"),
        };
        reports.push((name, report));
    }
    let report_of = |class: &str| -> &ClassSourceReport {
        &reports
            .iter()
            .find(|(name, _)| *name == class)
            .expect("the class was walked")
            .1
    };

    let mut document = GateDocument {
        dev_cells: Vec::new(),
        negative_cells: Vec::new(),
        holdout_rule: "ascending byte-lexicographic sort of the 59-class s38 denominator, tail 8"
            .to_owned(),
        holdout_sorted_tail: holdout_classes.clone(),
        holdout_cells: Vec::new(),
        first_exception_cells: Vec::new(),
        budget_cancel: Vec::new(),
        resources: Vec::new(),
        benefit: BenefitSummary {
            statement: "coverage data of the ordered shapes over the fixed package, not a \
                        before/after mechanism comparison: this round changes no S3a mechanism; \
                        the ordered baseline is the existing capability and the s38 quality \
                        record is its reference denominator",
            denominator_classes: GATE_CLASSES.len(),
            members_walked: 0,
            members_with_bodies: 0,
            members_structured_java: 0,
            members_statement_bearing: 0,
            members_honest_degradation: 0,
            development_cells: DEVELOPMENT_CELLS.len(),
            development_cells_complete_ordered: 0,
            holdout_cells: HOLDOUT_CELLS.len(),
            holdout_cells_complete_ordered: 0,
            negative_cells: 0,
            negative_cells_sugar_refused: 0,
        },
    };

    // ------------------------------------------------------------------
    // ① + ② The two problem families: the recovered statement sequence is
    // pinned line by line against the bytecode order, and every cell is a
    // complete ordered representation in the pre-4.3/4.4 baseline form.
    // ------------------------------------------------------------------

    for &(class, name, descriptor, _families) in DEVELOPMENT_CELLS {
        let method = member_of(report_of(class), name, descriptor);
        assert_complete_ordered_representation(
            method,
            &format!("{class}::{}", String::from_utf8_lossy(name)),
        );
    }

    // `Pack.bigEndianToInt([B,I)I` — family 1. Bytecode: `n = bs[off] << 24`; three
    // `off = off + 1` updates each consumed by the *next* element load; three
    // `n = n | …` updates (old value on the left of `|`, new value consumed by the next
    // statement and finally by the return); the mask/shift order 24/16/8/none.
    let lines = body_lines(
        &recovered_of(member_of(
            report_of("org/bouncycastle/util/Pack"),
            b"bigEndianToInt",
            b"([BI)I",
        ))
        .text,
    );
    assert_body_is(
        &lines,
        &[
            "int local2 = arg0[arg1] << 24;",
            "arg1 = arg1 + 1;",
            "local2 = local2 | (arg0[arg1] & 255) << 16;",
            "arg1 = arg1 + 1;",
            "local2 = local2 | (arg0[arg1] & 255) << 8;",
            "arg1 = arg1 + 1;",
            "local2 = local2 | arg0[arg1] & 255;",
            "return local2;",
        ],
        "Pack.bigEndianToInt([BI)I",
    );
    // The index update stands *between* the loads that read the old and the new offset — the
    // read-modify-write order, not merely three update statements somewhere in the body.
    assert!(
        line_index(&lines, "int local2 = arg0[arg1] << 24;", "bigEndianToInt")
            < line_index(&lines, "arg1 = arg1 + 1;", "bigEndianToInt")
            && line_index(&lines, "arg1 = arg1 + 1;", "bigEndianToInt")
                < line_index(&lines, "<< 16", "bigEndianToInt"),
        "bigEndianToInt: the first index update precedes the shifted load that consumes it"
    );
    // Each element load is spelled once per statement: four loads, three updates, one return —
    // the temporaries are named, never re-evaluated.
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("arg0[arg1]"))
            .count(),
        4,
        "bigEndianToInt: exactly one element load per consumption site"
    );

    // `Pack.intToBigEndian(I,[B,I)V` — family 2. Four stores; the address local is updated
    // *between* the stores (bytecode `iinc 2,1` after each `bastore`); the RHS shifts follow
    // the bytecode order 24/16/8/none with the narrowing cast.
    let lines = body_lines(
        &recovered_of(member_of(
            report_of("org/bouncycastle/util/Pack"),
            b"intToBigEndian",
            b"(I[BI)V",
        ))
        .text,
    );
    assert_body_is(
        &lines,
        &[
            "arg1[arg2] = (byte) (arg0 >>> 24);",
            "arg2 = arg2 + 1;",
            "arg1[arg2] = (byte) (arg0 >>> 16);",
            "arg2 = arg2 + 1;",
            "arg1[arg2] = (byte) (arg0 >>> 8);",
            "arg2 = arg2 + 1;",
            "arg1[arg2] = (byte) arg0;",
            "return;",
        ],
        "Pack.intToBigEndian(I[BI)V",
    );
    let store_positions: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("arg1[arg2] = "))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        store_positions,
        vec![0, 2, 4, 6],
        "intToBigEndian: the four stores alternate with the address updates at 1/3/5"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("arg2 = arg2 + 1;"))
            .count(),
        3,
        "intToBigEndian: each address update stands once, between two stores"
    );

    // `Pack.bigEndianToLong([B,I)J` — family 2, call arguments. Each call site appears exactly
    // once; the second argument (`arg1 + 4`) is computed once, not duplicated.
    let lines = body_lines(
        &recovered_of(member_of(
            report_of("org/bouncycastle/util/Pack"),
            b"bigEndianToLong",
            b"([BI)J",
        ))
        .text,
    );
    assert_body_is(
        &lines,
        &[
            "int local2 = bigEndianToInt(arg0, arg1);",
            "int local3 = bigEndianToInt(arg0, arg1 + 4);",
            "return ((long) local2 & 4294967295L) << 32 | (long) local3 & 4294967295L;",
        ],
        "Pack.bigEndianToLong([BI)J",
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("bigEndianToInt(arg0, arg1 + 4)"))
            .count(),
        1,
        "bigEndianToLong: the offset argument expression is evaluated once"
    );
    assert!(
        line_index(&lines, "bigEndianToInt(arg0, arg1)", "bigEndianToLong")
            < line_index(&lines, "bigEndianToInt(arg0, arg1 + 4)", "bigEndianToLong"),
        "bigEndianToLong: the two calls keep their bytecode order"
    );

    // `Tnaf.approximateDivisionByN(...)` — family 1. The temporary chain keeps its order; one
    // temporary (`local8`) is consumed by two later statements (both by name — the product is
    // never re-computed); the conditional update of `local12` is consumed by the return.
    let lines = body_lines(&recovered_of(member_of(
        report_of("org/bouncycastle/math/ec/Tnaf"),
        b"approximateDivisionByN",
        b"(Ljava/math/BigInteger;Ljava/math/BigInteger;Ljava/math/BigInteger;BII)Lorg/bouncycastle/math/ec/SimpleBigDecimal;",
    ))
    .text);
    assert_body_is(
        &lines,
        &[
            "java.math.BigInteger local12;",
            "int local6 = (arg4 + 5) / 2 + arg5;",
            "java.math.BigInteger local7 = arg0.shiftRight(arg4 - local6 - 2 + arg3);",
            "java.math.BigInteger local8 = arg1.multiply(local7);",
            "java.math.BigInteger local9 = local8.shiftRight(arg4);",
            "java.math.BigInteger local10 = arg2.multiply(local9);",
            "java.math.BigInteger local11 = local8.add(local10);",
            "local12 = local11.shiftRight(local6 - arg5);",
            "if (local11.testBit(local6 - arg5 - 1)) {",
            "local12 = local12.add(org.bouncycastle.math.ec.ECConstants.ONE);",
            "}",
            "return new org.bouncycastle.math.ec.SimpleBigDecimal(local12, arg5);",
        ],
        "Tnaf.approximateDivisionByN(...)",
    );
    assert_eq!(
        lines.iter().filter(|line| line.contains("local8")).count(),
        3,
        "approximateDivisionByN: the product temporary is spelled once and consumed twice by name"
    );
    assert!(
        line_index(&lines, "local12 = local12.add", "approximateDivisionByN")
            < line_index(&lines, "return new", "approximateDivisionByN"),
        "approximateDivisionByN: the conditional update precedes the return that consumes it"
    );

    // `SimpleBigDecimal.<init>(BigInteger,I)V` — family 2, field lvalues, and clause ⑤'s
    // first-exception cell. Bytecode: `super()` @1, `ifge 18` @5 (the scale guard), `athrow`
    // @17, `putfield bigInt` @20, `putfield scale` @25. The guard's throw precedes both field
    // writes in the statement order, and the two writes keep their bytecode order — cross-checked
    // against the run's own BCI-ordered field records and the segment table.
    let method = member_of(
        report_of("org/bouncycastle/math/ec/SimpleBigDecimal"),
        b"<init>",
        b"(Ljava/math/BigInteger;I)V",
    );
    let recovery = recovered_of(method);
    let lines = body_lines(&recovery.text);
    assert_body_is(
        &lines,
        &[
            "super();",
            "if (arg2 < 0) {",
            "throw new java.lang.IllegalArgumentException(\"scale may not be negative\");",
            "} else {",
            "this.bigInt = arg1;",
            "this.scale = arg2;",
            "return;",
            "}",
        ],
        "SimpleBigDecimal.<init>(BigInteger,I)V",
    );
    assert!(
        line_index(&lines, "throw new", "SimpleBigDecimal <init>")
            < line_index(&lines, "this.bigInt = arg1;", "SimpleBigDecimal <init>")
            && line_index(&lines, "this.bigInt = arg1;", "SimpleBigDecimal <init>")
                < line_index(&lines, "this.scale = arg2;", "SimpleBigDecimal <init>"),
        "SimpleBigDecimal <init>: throw precedes the writes; the writes keep their order"
    );
    let field_write = |bci: u32, name: &str| {
        recovery.fields.iter().any(|field| {
            field.bci == bci && field.access == "write" && field.name == name && field.presented
        })
    };
    assert!(
        field_write(20, "bigInt") && field_write(25, "scale"),
        "SimpleBigDecimal <init>: the run's own field records state the writes at BCI 20 and 25: {:?}",
        recovery.fields
    );
    // Segment-order cross-check: the throw's segments start ahead of the writes' segments.
    let segment_start = |bci: u32| -> usize {
        recovery
            .source_map
            .of_bci(bci)
            .iter()
            .map(|segment| segment.start())
            .min()
            .unwrap_or_else(|| panic!("BCI {bci} has a mapped segment"))
    };
    assert!(
        segment_start(17) < segment_start(20) && segment_start(20) < segment_start(25),
        "SimpleBigDecimal <init>: the mapped text of throw@17 precedes write@20 precedes write@25"
    );
    document.first_exception_cells.push(FirstExceptionRow {
        class: "org/bouncycastle/math/ec/SimpleBigDecimal",
        member: "<init>(Ljava/math/BigInteger;I)V",
        order_facts: vec![
            "throw@17 precedes putfield bigInt@20 and putfield scale@25 in text and segments"
                .to_owned(),
            "field records: write bigInt@20, write scale@25, both presented".to_owned(),
        ],
    });

    // `Arrays.append([B,B)[B` — family 1, one value consumed three times, and clause ⑤'s
    // second cell. Bytecode: `ifnonnull 12` @1 (null branch first), `arraylength` @13,
    // `arraycopy` @26, `bastore` @32, `areturn` @34. The null-check branch precedes the
    // `.length` dereference it guards; the store follows the copy; the `length` value is
    // consumed three times by name, never re-computed.
    let method = member_of(
        report_of("org/bouncycastle/util/Arrays"),
        b"append",
        b"([BB)[B",
    );
    let recovery = recovered_of(method);
    let lines = body_lines(&recovery.text);
    assert_body_is(
        &lines,
        &[
            "if (arg0 == null) {",
            "return new byte[]{arg1};",
            "} else {",
            "int local2 = arg0.length;",
            "byte[] local3 = new byte[local2 + 1];",
            "java.lang.System.arraycopy((java.lang.Object) arg0, 0, (java.lang.Object) local3, 0, local2);",
            "local3[local2] = arg1;",
            "return local3;",
            "}",
        ],
        "Arrays.append([BB)[B",
    );
    assert!(
        line_index(&lines, "arg0 == null", "append") < line_index(&lines, "arg0.length", "append"),
        "append: the null branch precedes the length dereference it guards (first-exception order)"
    );
    assert!(
        line_index(&lines, "System.arraycopy", "append")
            < line_index(&lines, "local3[local2] = arg1;", "append"),
        "append: the copy precedes the store, as the bytecode orders them"
    );
    assert_eq!(
        lines.iter().filter(|line| line.contains("local2")).count(),
        4,
        "append: one declaration and three consumptions of the length value, each spelled once"
    );
    for bci in [1, 13, 26, 32] {
        assert!(
            !recovery.source_map.of_bci(bci).is_empty(),
            "append: BCI {bci} keeps its mapped text"
        );
    }
    document.first_exception_cells.push(FirstExceptionRow {
        class: "org/bouncycastle/util/Arrays",
        member: "append([BB)[B",
        order_facts: vec![
            "null branch @1 precedes arraylength @13 (text and segments)".to_owned(),
            "arraycopy @26 precedes bastore @32; length value consumed three times by name"
                .to_owned(),
        ],
    });

    for (class, name, descriptor, families) in DEVELOPMENT_CELLS {
        let method = member_of(report_of(class), name, descriptor);
        let recovery = recovered_of(method);
        document.dev_cells.push(CellRow {
            partition: "development",
            class,
            member: String::from_utf8_lossy(name).into_owned(),
            descriptor: String::from_utf8_lossy(descriptor).into_owned(),
            families,
            quality: format!("{:?}", recovery.quality),
            representation: format!("{:?}", recovery.representation),
            content: format!("{:?}", recovery.content),
            fallbacks: recovery.fallbacks.clone(),
            markers: method.markers.len(),
            statements: body_lines(&recovery.text).len(),
            complete_ordered_representation: true,
            usage_analysis_steps: usage_of(&recovery.execution).analysis_steps,
            usage_elapsed_millis: usage_of(&recovery.execution).elapsed_millis,
        });
    }
    document.benefit.development_cells_complete_ordered = document
        .dev_cells
        .iter()
        .filter(|row| row.complete_ordered_representation)
        .count();

    // ------------------------------------------------------------------
    // ③ The negative cells: one refusal shape per family, from the
    // committed boundary fixtures. The compound-update claim is not
    // promoted; the honest statement chain survives with every effect at
    // its bytecode position.
    // ------------------------------------------------------------------

    let mut negative_cell =
        |fixture: &'static str, bytes: &[u8], member: &'static str| -> NegativeRow {
            let snapshot = engine
                .open(ArtifactInput::bytes(bytes.to_vec()), &mut open_budget)
                .expect("the negative fixture opens as a standalone CLASS");
            let single = vec![snapshot.clone()];
            let mut budget = task_budget(&[]).expect("the task defaults are a bounded budget");
            let answered = engine.class_source(
                &single,
                &negative_request(&snapshot, "CompoundBoundaryProbe"),
                &mut budget,
            );
            let report = match answered {
                Ok(OperationOutcome::Performed(report)) => report,
                other => panic!("{fixture}: the negative fixture must answer, got {other:?}"),
            };
            let method = member_of(&report, member.as_bytes(), b"()V");
            let recovery = recovered_of(method);
            assert!(
                !method.text.contains("+= "),
                "{fixture}: the compound-update claim must not be promoted:\n{}",
                method.text
            );
            assert_complete_ordered_representation(method, &format!("{fixture}::{member}"));
            NegativeRow {
                fixture,
                member,
                compound_sugar_promoted: false,
                statement_chain: body_lines(&recovery.text)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                quality: format!("{:?}", recovery.quality),
            }
        };

    // Family 1's refusal shape: an extra consumer of the retained old value crosses the update
    // value flow (`dup; dup; observeReceiver; getfield; rhs; iadd; putfield`). The receiver is
    // saved once, the observer consumes it *before* the update, and the update is spelled as
    // statements — old value on the right, write on the left — never as `+=`.
    let row = negative_cell(
        "field-multi-consumer",
        NEGATIVE_FIELD_MULTI_CONSUMER,
        "fieldMultiConsumer",
    );
    assert_eq!(
        row.statement_chain,
        vec![
            "BoundaryBox saved0 = receiver();",
            "observeReceiver(saved0);",
            "saved0.value = saved0.value + rhs(2);",
            "return;",
        ],
        "field-multi-consumer: the honest chain, effects in bytecode order"
    );
    assert!(
        line_index(
            &row.statement_chain
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            "observeReceiver(saved0);",
            "field-multi-consumer"
        ) < line_index(
            &row.statement_chain
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            "saved0.value = saved0.value",
            "field-multi-consumer"
        ),
        "field-multi-consumer: the extra old-value consumer precedes the update"
    );
    document.negative_cells.push(row);

    // Family 2's refusal shape: an observable effect crosses the array address and the index
    // evaluation (`getstatic data; rhs(0); pop; index(); dup2; iaload; …; iastore`). The
    // address, the effect and the index are separate statements in bytecode order; the store
    // reads both saved temporaries; never `+=`.
    let row = negative_cell(
        "array-gap-before-index",
        NEGATIVE_ARRAY_GAP_BEFORE_INDEX,
        "arraySnapshot",
    );
    assert_eq!(
        row.statement_chain,
        vec![
            "int[] saved0 = CompoundBoundaryProbe.data;",
            "rhs(0);",
            "int saved1 = index();",
            "saved0[saved1] = saved0[saved1] + rhsArrayMutation();",
            "return;",
        ],
        "array-gap-before-index: the honest chain, effects in bytecode order"
    );
    assert!(
        line_index(
            &row.statement_chain
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            "rhs(0);",
            "array-gap-before-index"
        ) < line_index(
            &row.statement_chain
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            "int saved1 = index();",
            "array-gap-before-index"
        ),
        "array-gap-before-index: the crossing effect stands between the address and the index"
    );
    document.negative_cells.push(row);
    document.benefit.negative_cells = document.negative_cells.len();
    document.benefit.negative_cells_sugar_refused = document
        .negative_cells
        .iter()
        .filter(|row| !row.compound_sugar_promoted)
        .count();

    // ------------------------------------------------------------------
    // ④ The independent holdout: the tail classes computed above, three
    // sequential-shape members, each a complete ordered representation and
    // never merged into the development numbers.
    // ------------------------------------------------------------------

    for &(class, name, descriptor) in HOLDOUT_CELLS {
        let method = member_of(report_of(class), name, descriptor);
        assert_complete_ordered_representation(
            method,
            &format!("holdout {class}::{}", String::from_utf8_lossy(name)),
        );
        let recovery = recovered_of(method);
        let lines = body_lines(&recovery.text);
        // The holdout members carry the family shapes themselves; the shape-bearing statements
        // are pinned where they stand.
        if class == "org/bouncycastle/util/Strings" && name == b"toLowerCase".as_slice() {
            assert_body_is(
                &lines,
                &[
                    "int local1;",
                    "char[] local2;",
                    "int local3;",
                    "local1 = 0;",
                    "local2 = arg0.toCharArray();",
                    "for (local3 = 0; local3 != local2.length; local3 = local3 + 1) {",
                    "char local4 = local2[local3];",
                    "if (65 <= local4) {",
                    "if (90 >= local4) {",
                    "local1 = 1;",
                    "local2[local3] = (char) (local4 - 65 + 97);",
                    "}",
                    "}",
                    "}",
                    "if (local1 != 0) {",
                    "return new java.lang.String(local2);",
                    "} else {",
                    "return arg0;",
                    "}",
                ],
                "holdout Strings.toLowerCase(String)",
            );
        }
        if class == "org/bouncycastle/util/Strings" && name == b"toByteArray".as_slice() {
            assert_body_is(
                &lines,
                &[
                    "int local3;",
                    "int local4;",
                    "local3 = arg0.length();",
                    "for (local4 = 0; local4 < local3; local4 = local4 + 1) {",
                    "char local5 = arg0.charAt(local4);",
                    "arg1[arg2 + local4] = (byte) local5;",
                    "}",
                    "return local3;",
                ],
                "holdout Strings.toByteArray(String,[B,I)",
            );
        }
        if class == "org/bouncycastle/util/Strings$StringListImpl" {
            assert_body_is(
                &lines,
                &[
                    "java.lang.String[] local1;",
                    "int local2;",
                    "local1 = new java.lang.String[this.size()];",
                    "for (local2 = 0; local2 != local1.length; local2 = local2 + 1) {",
                    "local1[local2] = (java.lang.String) this.get(local2);",
                    "}",
                    "return local1;",
                ],
                "holdout Strings$StringListImpl.toStringArray()",
            );
        }
        document.holdout_cells.push(CellRow {
            partition: "holdout",
            class,
            member: String::from_utf8_lossy(name).into_owned(),
            descriptor: String::from_utf8_lossy(descriptor).into_owned(),
            families: "sequential shapes over array element stores and local updates",
            quality: format!("{:?}", recovery.quality),
            representation: format!("{:?}", recovery.representation),
            content: format!("{:?}", recovery.content),
            fallbacks: recovery.fallbacks.clone(),
            markers: method.markers.len(),
            statements: lines.len(),
            complete_ordered_representation: true,
            usage_analysis_steps: usage_of(&recovery.execution).analysis_steps,
            usage_elapsed_millis: usage_of(&recovery.execution).elapsed_millis,
        });
    }
    document.benefit.holdout_cells_complete_ordered = document
        .holdout_cells
        .iter()
        .filter(|row| row.complete_ordered_representation)
        .count();

    // ------------------------------------------------------------------
    // ⑥ Budget and cancellation: no partial member text is ever published.
    // ------------------------------------------------------------------

    // The real-package budget stop under the task defaults: `Tnaf.tauAdicNaf`'s family walk
    // exhausts the archive-entry dimension and the member's output is discarded whole —
    // stopped, no statements, no half-published text.
    let tnaf = report_of("org/bouncycastle/math/ec/Tnaf");
    let tau_adic_naf = member_of(
        tnaf,
        b"tauAdicNaf",
        b"(BLorg/bouncycastle/math/ec/ZTauElement;)[B",
    );
    match &tau_adic_naf.outcome {
        ClassSourceOutcome::Recovered { report, .. } => {
            assert!(
                !matches!(report.outcome, RecoveryOutcome::Produced),
                "tauAdicNaf: the recorded real-package stop must not pretend a produced artifact: {:?}",
                report.outcome
            );
            assert!(
                report.text.is_empty(),
                "tauAdicNaf: a stopped run publishes no text"
            );
            document.budget_cancel.push(format!(
                "tauAdicNaf: stopped with {:?}, content {:?}, text empty",
                report.execution, report.content
            ));
        }
        other => {
            document.budget_cancel.push(format!(
                "tauAdicNaf: member outcome {other:?} — also an honest, non-published stop"
            ));
        }
    }

    // A zero-body budget (the `task_operations` convention: the task-default dimensions stay
    // open, `method_bodies` alone is zeroed): the class declaration still spells, every body
    // attempt is the member's own refusal, and no recovered statement exists anywhere.
    let pack_request = class_request(&content, "org/bouncycastle/util/Pack");
    let mut limits = task_budget(&[])
        .expect("the task defaults are a bounded budget")
        .limits()
        .clone();
    limits.method_bodies = 0;
    limits.elapsed_millis = u64::MAX;
    let mut zero_budget = Budget::new(limits);
    let zero_pack = engine.class_source(&content, &pack_request, &mut zero_budget);
    let zero_pack = match zero_pack {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("the zero-body Pack walk must retain the class report, got {other:?}"),
    };
    assert!(
        zero_pack.declaration.is_some(),
        "zero-body budget: the class declaration still spells"
    );
    let mut unpublished_members = 0u64;
    for method in &zero_pack.methods {
        if method.no_body_kind.is_some() {
            continue;
        }
        match &method.outcome {
            ClassSourceOutcome::Refused { .. } => unpublished_members += 1,
            // A member whose run was interrupted by the budget answers with its own stopped
            // report — the run's record, and no text: the honest "nothing published" shape.
            ClassSourceOutcome::Recovered { report, .. } => {
                assert!(
                    !matches!(report.outcome, RecoveryOutcome::Produced),
                    "zero-body budget: member {}{} must not pretend a produced artifact: {:?}",
                    String::from_utf8_lossy(&method.item.name.raw().0),
                    String::from_utf8_lossy(&method.item.descriptor.raw().0),
                    report.outcome
                );
                assert!(
                    report.text.is_empty(),
                    "zero-body budget: a stopped member publishes no text"
                );
                unpublished_members += 1;
            }
            other => panic!(
                "zero-body budget: every body member ends without published statements, got \
                 {other:?} for {}{}",
                String::from_utf8_lossy(&method.item.name.raw().0),
                String::from_utf8_lossy(&method.item.descriptor.raw().0)
            ),
        }
    }
    assert_eq!(
        unpublished_members,
        zero_pack
            .methods
            .iter()
            .filter(|m| m.no_body_kind.is_none())
            .count() as u64,
        "zero-body budget: every body member is refused or stopped whole"
    );
    assert!(
        !zero_pack.text.contains(" = "),
        "zero-body budget: no recovered statement leaked into the assembled class text"
    );
    assert!(
        matches!(
            zero_pack.execution,
            ExecutionReport::Partial { .. } | ExecutionReport::Failed { .. }
        ),
        "zero-body budget: the request's own execution plane records the stop: {:?}",
        zero_pack.execution
    );
    document.budget_cancel.push(format!(
        "zero-body Pack: declaration kept, {unpublished_members} body members end without \
         published statements, no statements anywhere"
    ));

    // A cancelled token before the request: the walk ends `Incomplete`/`Cancelled`, no text.
    let token = CancellationToken::new();
    token.cancel();
    let limits = task_budget(&[])
        .expect("the task defaults are a bounded budget")
        .limits()
        .clone();
    let mut cancelled = Budget::with_cancellation_token(limits, token);
    let cancelled_pack = engine.class_source(&content, &pack_request, &mut cancelled);
    match cancelled_pack {
        Ok(OperationOutcome::Incomplete(selection)) => assert!(
            matches!(selection.execution, ExecutionReport::Cancelled { .. }),
            "cancellation: the request ends in the cancelled execution state: {:?}",
            selection.execution
        ),
        other => panic!("cancellation: the walk must end incomplete, got {other:?}"),
    }
    document.budget_cancel.push(
        "cancelled token: Incomplete with Cancelled execution, no member text published".to_owned(),
    );

    // ------------------------------------------------------------------
    // ⑦ + ⑧ The resource gate and the benefit grid: per-class usage rows
    // (logical cost pinned, elapsed guarded, never pinned), the coverage
    // data over the walked denominator, and the honest framing statement.
    // ------------------------------------------------------------------

    // The logical cost is pinned per walked class (deterministic work, measured under this
    // probe's environment); the wall clock is only guarded.
    const PINNED_STEPS: &[(&str, u64, u64)] = &[
        // (class, analysis_steps, method_bodies) measured at baseline a41c30c3, refreshed for
        // the S4 account gate's per-method A4.1 proof pass (+0.1-0.3% per class, all other
        // dimensions unchanged; tests/p5_bulk_corpus.rs pins the same delta shape).
        ("org/bouncycastle/util/Pack", 37368, 26),
        ("org/bouncycastle/util/Arrays", 323136, 59),
        ("org/bouncycastle/math/ec/Tnaf", 83077, 6),
        ("org/bouncycastle/math/ec/SimpleBigDecimal", 87052, 24),
        ("org/bouncycastle/util/Strings", 135153, 14),
        ("org/bouncycastle/util/Strings$StringListImpl", 237511, 10),
        ("org/bouncycastle/asn1/ASN1InputStream", 266015, 18),
    ];
    for (class, steps, bodies) in PINNED_STEPS {
        let report = report_of(class);
        assert_eq!(
            report.usage.analysis_steps, *steps,
            "{class}: the pinned logical cost drifted (a mechanism or environment change moved it)"
        );
        assert_eq!(
            report.usage.method_bodies, *bodies,
            "{class}: the walked body count drifted"
        );
        assert!(
            report.usage.elapsed_millis < 2000,
            "{class}: the elapsed guardrail ({} ms) is exceeded — report it, never pin it",
            report.usage.elapsed_millis
        );
        let request_state = match &report.execution {
            ExecutionReport::Complete { .. } => "complete",
            ExecutionReport::Partial { .. } => "partial (recorded stop)",
            ExecutionReport::Cancelled { .. } => "cancelled",
            ExecutionReport::Failed { .. } => "failed",
        };
        document.resources.push(ResourceRow {
            class,
            request: request_state,
            analysis_steps: report.usage.analysis_steps,
            method_bodies: report.usage.method_bodies,
            output_bytes: report.usage.output_bytes,
            elapsed_millis: report.usage.elapsed_millis,
            analysis_steps_pinned: *steps,
            elapsed_guard_millis: 2000,
        });
    }

    // The coverage grid over the walked denominator: engine-stated planes only. "Structured
    // Java" counts `Structured` quality over `Java` representation members with bodies;
    // "statement-bearing" counts `ContainsStatements`; the honest-degradation column counts
    // members that kept a fallback, quoted bytecode or a refused body instead.
    for (_, report) in &reports {
        for method in &report.methods {
            if method.no_body_kind.is_some() {
                continue;
            }
            document.benefit.members_walked += 1;
            match &method.outcome {
                ClassSourceOutcome::Recovered { report, .. } => {
                    if matches!(report.outcome, RecoveryOutcome::Produced)
                        && report.quality == Quality::Structured
                        && report.representation == Representation::Java
                    {
                        document.benefit.members_structured_java += 1;
                    }
                    if report.content == RecoveryContent::ContainsStatements {
                        document.benefit.members_statement_bearing += 1;
                    }
                    if !report.fallbacks.is_empty()
                        || method.text.contains("@bytecode")
                        || method.text.contains("jarde_refused_body")
                    {
                        document.benefit.members_honest_degradation += 1;
                    }
                }
                ClassSourceOutcome::NoBody | ClassSourceOutcome::Unspelled => {}
                ClassSourceOutcome::Refused { .. } => {
                    document.benefit.members_honest_degradation += 1;
                }
            }
        }
    }
    document.benefit.members_with_bodies = reports
        .iter()
        .map(|(_, report)| {
            report
                .methods
                .iter()
                .filter(|method| method.no_body_kind.is_none())
                .count() as u64
        })
        .sum();

    // The walked denominator is real: at least the development and holdout cells' members.
    assert!(
        document.benefit.members_with_bodies >= 130,
        "the walked denominator carries the seven classes' body members: {}",
        document.benefit.members_with_bodies
    );
    assert!(
        document.benefit.members_structured_java
            >= (document.benefit.development_cells + document.benefit.holdout_cells) as u64,
        "the complete ordered representations of the pinned cells stand inside the walked grid: \
         structured-java={} cells={}",
        document.benefit.members_structured_java,
        document.benefit.development_cells + document.benefit.holdout_cells
    );

    if let Ok(output) = std::env::var("JARDE_S42_GATE_OUTPUT") {
        std::fs::write(
            output,
            serde_json::to_vec_pretty(&document).expect("the gate document serializes"),
        )
        .expect("the gate output file is written");
    }
}
