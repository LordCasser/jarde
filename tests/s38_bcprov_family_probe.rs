//! S3a-4.8 acceptance gate: the bcprov family-level environment-recovery probe — step one
//! (the `Store<T>` projection control) and step two (the denominator rebuild over the
//! historical regions) in one shared environment and collection.
//!
//! The denominator rebuild needs real-package data: the candidate classes of
//! `bcprov-jdk15on-1.52` analyzed under a **family-level** environment — the whole jar as one
//! [`ArtifactInput`] snapshot, so every other bcprov class (`org/bouncycastle/util/Store`,
//! `Selector`, ...) is a resolvable dependency — instead of the single-class policy where the
//! class-source environment stops at the analyzed class and class signatures are not projected
//! (`EnvironmentPolicy::SingleClass` short-circuits header-parent proofs to `Unresolved`).
//!
//! This is a probe, not a fix: it pins what the public [`Engine::class_source`] entry answers
//! today, per candidate class:
//!
//! * the class `Signature` projection state (raw attribute, refusal, projected header);
//! * the member quality distribution (`Structured`/`Conservative`/`Fallback` ×
//!   `Java`/`Mixed`/`Bytecode`) and the outcome distribution of the member walks;
//! * how many member texts are quoted bytecode (`@bytecode`) or refused bodies
//!   (`jarde_refused_body`);
//! * the distinct kinds of the `// jarde:` markers each member carries.
//!
//! The key control cells are the two generic interfaces implementing `Store<T>`
//! (`PKIXCertStore`, `PKIXCRLStore`): under the family environment their class signatures
//! (`<T:Ljava/security/cert/Certificate;>Ljava/lang/Object;Lorg/bouncycastle/util/Store<TT;>;`,
//! resp. `CRL`) must be projected — the direct evidence that family-level recovery reaches the
//! interface definition the projection proof reads. The single-class policy cannot do this; the
//! previous probe recorded that boundary.
//!
//! # Source and portability of the jar
//!
//! The bcprov jar is an **external, read-only** file of the local workspace, not a repository
//! fixture (2.9 MB — deliberately not vendored here). The bytes are only ever read; the
//! snapshot opens from the in-memory copy. The location is the constant below and can be
//! overridden with `JARDE_S38_BCPROV_JAR`.
//!
//! Run with:
//!
//! ```text
//! cargo test -p jarde --test s38_bcprov_family_probe -- --ignored
//! ```
//!
//! Setting `JARDE_S38_PROBE_OUTPUT=<file>` additionally writes the collected per-class
//! denominator data as one JSON document (the same convention
//! `JARDE_TRUST_PROBE_OUTPUT` uses in `tests/s1_recovery_input_origin.rs`).
//!
//! # Step two: the denominator rebuild over the historical regions
//!
//! The first probe cut was the 11-class PKIX/`LongArray` continuity set. This probe now carries
//! the acceptance gate's **second step**: the candidate table extends across bcprov's historical
//! key regions until the collected method denominator reaches the scale of the frozen
//! 12-class/363-method record, so the quality distribution that the denominator freeze will
//! cite is measured over the regions that produced it:
//!
//! * the generic-container family itself (`Store`, `Selector`, `Iterable`, `CollectionStore`,
//!   `StringList`) — the projection surface the first probe proved through its `PKIX*` clients;
//! * the `math/ec` array/bit region around `LongArray` (`SimpleBigDecimal`, `Tnaf`, `WNafUtil`,
//!   the `EC*` hierarchy) — bcprov 1.52 has no `IntArray`, so `Pack`'s static int/long bit ops
//!   and the region's other classes carry that structural dimension;
//! * the ASN.1 base family (`ASN1Integer`, `ASN1Boolean`, the `DER*` shells, the input stream's
//!   tag-dispatch switch) — constants, string tables, switch structures;
//! * the simple exception family — bcprov has no `RuntimeSQLException`; the constructors-only
//!   exceptions of `util`, `util/encoders`, `util/io`, `asn1` and `util/test` carry that cell.
//!
//! Assertion strategy is the step-one one: exact pins for the cells whose facts define the
//! boundary (the interface projections, the own-type-variable refusal, the fully-structured
//! exceptions), structural forms (`at least`/`performed or honest stop`) for the long tail, and
//! the whole per-class table in the probe output. Per-class budget overruns are recorded as
//! the entry's own non-performed stop and never retried. Determinism is not asserted in-test:
//! it is the convention of running the probe twice and comparing the two JSON documents
//! byte for byte.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Write};
use std::path::PathBuf;

/// Where the external read-only bcprov jar lives on the probe machine (source of the candidate
/// classes; see the module header). Overridable with `JARDE_S38_BCPROV_JAR`.
const BCPROV_JAR: &str = "/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar";

/// The candidate classes, as internal binary names, in five families. Every name was verified
/// against the jar's entries before inclusion (`unzip -l` during assembly, and the in-test
/// entry check below); the structural dimension a class carries is stated on its line.
///
/// Family one is the previous probe's continuity set (nested members included), kept verbatim.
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

/// Family two is the generic-container surface itself — the definitions the step-one clients
/// project through, now analyzed as cells of their own:
const GENERIC_CONTAINER_FAMILY: &[&str] = &[
    // the generic interface the whole store/selector family projects through (`<T:...>Ljava/lang/Object;`).
    "org/bouncycastle/util/Store",
    // the second projection surface: own variable + `Cloneable` parent.
    "org/bouncycastle/util/Selector",
    // own variable + **parameterized platform** parent (`java/lang/Iterable<TT;>`), and the
    // class name shadows the platform type of the boot domain.
    "org/bouncycastle/util/Iterable",
    // one class handing its own variable to *two* parameterized own interfaces
    // (`Store<TT;>` + `Iterable<TT;>`) — the same shape the Selector refusal recorded.
    "org/bouncycastle/util/CollectionStore",
    // no own variable, extending a parameterized own interface with a concrete argument
    // (`Iterable<Ljava/lang/String;>`).
    "org/bouncycastle/util/StringList",
    // plain interfaces without a Signature attribute (the no-projection interface cells).
    "org/bouncycastle/util/StreamParser",
    "org/bouncycastle/util/Memoable",
    "org/bouncycastle/util/Encodable",
];

/// Family three is the util static-utility region: method-rich static utilities (array and
/// hex string work), the parameterized inner implementations, and the bit-operation cell of
/// the array family (`IntArray` does not exist in bcprov 1.52 — `Pack`'s static int/long
/// shifts carry that dimension beside `LongArray`).
const UTIL_STATIC_FAMILY: &[&str] = &[
    // ~55-member static array utility: equality, sorting, constant-time comparisons.
    "org/bouncycastle/util/Arrays",
    // inner class implementing the parameterized `java/util/Iterator` contract over `Object[]`.
    "org/bouncycastle/util/Arrays$Iterator",
    // static char/byte hex conversion (string constants and table loops), with the
    // parameterized `StringList` implementation as an inner class.
    "org/bouncycastle/util/Strings",
    "org/bouncycastle/util/Strings$StringListImpl",
    // pure static int/long bit operations (the LongArray-adjacent bit-op cell).
    "org/bouncycastle/util/Pack",
    // thin static BigInteger helpers (null-check guard style).
    "org/bouncycastle/util/BigIntegers",
    // string-mask parsing: `contains`/`switch`/char arithmetic.
    "org/bouncycastle/util/IPAddress",
];

/// Family four is the `math/ec` region around `LongArray`: the numeric/array classes that
/// share its working style (int-array tables, bit loops, fixed-scale arithmetic) plus the
/// region's interface cells.
const MATH_REGION_FAMILY: &[&str] = &[
    // fixed-scale decimal arithmetic over long/int values (the numeric style of the region).
    "org/bouncycastle/math/ec/SimpleBigDecimal",
    // static `int[][]` tables, bit operations and switch dispatch.
    "org/bouncycastle/math/ec/Tnaf",
    // static window-NAF computation over int arrays.
    "org/bouncycastle/math/ec/WNafUtil",
    // abstract hierarchy of the region: point arithmetic, curve, field element.
    "org/bouncycastle/math/ec/ECPoint",
    "org/bouncycastle/math/ec/ECCurve",
    "org/bouncycastle/math/ec/ECFieldElement",
    // template-method abstract implementation.
    "org/bouncycastle/math/ec/AbstractECMultiplier",
    // interface cells: one with a method, one constants interface (its single member is the
    // `<clinit>` that carries the constants), one 0-method marker.
    "org/bouncycastle/math/ec/ECMultiplier",
    "org/bouncycastle/math/ec/ECConstants",
    "org/bouncycastle/math/ec/PreCompInfo",
];

/// Family five is the ASN.1 base family — constants, string/char structures, switch dispatch
/// and the tiny `DER*` shells over the abstract bases.
const ASN1_BASE_FAMILY: &[&str] = &[
    // abstract base (equals/hashCode/clone/encodeTo) and the vector accumulator (array-grow loop).
    "org/bouncycastle/asn1/ASN1Object",
    "org/bouncycastle/asn1/ASN1EncodableVector",
    // constants (`ZERO`/`ONE`/`TEN`), byte-array magnitude loops, string conversion.
    "org/bouncycastle/asn1/ASN1Integer",
    // singleton constants with `getInstance` branches over tagged objects.
    "org/bouncycastle/asn1/ASN1Boolean",
    "org/bouncycastle/asn1/ASN1Null",
    // sequence base with `getInstance` overloads and enumeration loops.
    "org/bouncycastle/asn1/ASN1Sequence",
    // OID parsing: tokenizing, char scanning, hash loops.
    "org/bouncycastle/asn1/ASN1ObjectIdentifier",
    "org/bouncycastle/asn1/OIDTokenizer",
    // tagged-object branch parsing.
    "org/bouncycastle/asn1/ASN1TaggedObject",
    // the read path: the tag-dispatch switch — the largest cell, where an honest budget stop
    // would surface if the default task budget cannot carry it (recorded, never retried).
    "org/bouncycastle/asn1/ASN1InputStream",
    // string type with the per-character validation loop (`getInstance` + range checks).
    "org/bouncycastle/asn1/DERIA5String",
    // tiny legacy shells over the abstract bases (subclass-of-base cells).
    "org/bouncycastle/asn1/DERBoolean",
    "org/bouncycastle/asn1/DERInteger",
    "org/bouncycastle/asn1/DERSequence",
];

/// Family six is the simple exception family — constructors-only bodies over platform
/// throwable bases (bcprov 1.52 has no `RuntimeSQLException`; these nine carry the cell).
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

/// The whole candidate table, family order fixed (the JSON rows follow it).
const CANDIDATE_FAMILIES: &[&[&str]] = &[
    CONTINUITY_FAMILY,
    GENERIC_CONTAINER_FAMILY,
    UTIL_STATIC_FAMILY,
    MATH_REGION_FAMILY,
    ASN1_BASE_FAMILY,
    EXCEPTION_FAMILY,
];

/// The platform headers the probe provides, exactly the frozen Java 8 headers the engine suites
/// already pin (`tests/s36_declared_types_cause.rs` uses the same table). `java.util.List` and
/// the other recovery-facing platform types come from here; the boot loader domain serves them
/// parent-first behind the bcprov domain. The generic bounds the candidate signatures name
/// (`java/security/cert/Certificate`, `java/security/cert/CRL`) are **not** provided and are not
/// needed by the projection path: a bound is spelled from the signature attribute itself, and a
/// member body that really needs such a header records the honest unresolved dependency — that
/// recording is part of the denominator data, not a probe defect.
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
// The collected per-class denominator data
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default, serde::Serialize)]
struct MemberPlanes {
    structured: u64,
    conservative: u64,
    fallback: u64,
    java: u64,
    mixed: u64,
    bytecode: u64,
}

#[derive(Debug, Default, serde::Serialize)]
struct MemberOutcomes {
    recovered: u64,
    no_body: u64,
    unspelled: u64,
    refused: u64,
}

#[derive(Debug, serde::Serialize)]
struct ClassRow {
    class: String,
    /// `performed`, `ambiguous`, `incomplete` or `error` — the public entry's own outcome.
    request: &'static str,
    detail: Option<String>,
    /// The class `Signature` state: the raw attribute bytes the report carries, the refusal the
    /// projection wrote, and whether the projection published (attribute carried, refusal none).
    signature: Option<String>,
    signature_refusal: Option<String>,
    signature_projected: bool,
    /// The exact `// jarde: class Signature ...` line the envelope text carries, when it
    /// carries one — `projected` and `not projected` are the envelope's own two states.
    signature_marker: Option<String>,
    /// The header line the report spells for the class.
    header: Option<String>,
    methods: u64,
    planes: MemberPlanes,
    outcomes: MemberOutcomes,
    /// Members whose presented text quotes bytecode.
    bytecode_quotes: u64,
    /// Members whose presented text is the refused-body marker.
    refused_bodies: u64,
    /// Distinct `// jarde:` marker kinds this class's members carry, with counts.
    marker_kinds: BTreeMap<String, u64>,
}

/// The leading label of one `// jarde:` marker: up to the first `:`, backtick or parenthesis.
fn marker_kind(marker: &str) -> String {
    let body = marker.strip_prefix("// jarde: ").unwrap_or(marker);
    let end = body.find([':', '`', '(']).unwrap_or(body.len());
    body[..end].trim_end().to_owned()
}

fn probe_class(engine: &Engine, content: &[ArtifactSnapshot], name: &str) -> ClassRow {
    let request = class_request(content, name);
    let mut budget = task_budget(&[]).expect("the task defaults are a bounded budget");
    let answered = engine.class_source(content, &request, &mut budget);
    let mut row = ClassRow {
        class: name.to_owned(),
        request: "error",
        detail: None,
        signature: None,
        signature_refusal: None,
        signature_projected: false,
        signature_marker: None,
        header: None,
        methods: 0,
        planes: MemberPlanes::default(),
        outcomes: MemberOutcomes::default(),
        bytecode_quotes: 0,
        refused_bodies: 0,
        marker_kinds: BTreeMap::new(),
    };
    let report = match answered {
        Ok(OperationOutcome::Performed(report)) => {
            row.request = "performed";
            report
        }
        Ok(OperationOutcome::Ambiguous(candidates)) => {
            row.request = "ambiguous";
            row.detail = Some(format!(
                "{} candidate(s) bound",
                candidates.candidates.len()
            ));
            return row;
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            row.request = "incomplete";
            row.detail = Some(format!(
                "{} candidate(s) confirmed; stop: {:?}",
                candidates.candidates.len(),
                candidates.execution
            ));
            return row;
        }
        Err(error) => {
            row.detail = Some(error.to_string());
            return row;
        }
    };
    if let Some(declaration) = &report.declaration {
        row.signature = declaration
            .generic_signature
            .as_ref()
            .map(|raw| String::from_utf8_lossy(&raw.0).into_owned());
        row.signature_refusal = declaration.generic_refusal.clone();
        row.signature_projected = row.signature.is_some() && row.signature_refusal.is_none();
        row.header = Some(declaration.declaration.clone());
    }
    row.signature_marker = report
        .text
        .lines()
        .find(|line| line.starts_with("// jarde: class Signature "))
        .map(str::to_owned);
    for method in &report.methods {
        row.methods += 1;
        match &method.outcome {
            ClassSourceOutcome::Recovered { report, .. } => {
                row.outcomes.recovered += 1;
                match report.quality {
                    Quality::Structured => row.planes.structured += 1,
                    Quality::Conservative => row.planes.conservative += 1,
                    Quality::Fallback => row.planes.fallback += 1,
                }
                match report.representation {
                    Representation::Java => row.planes.java += 1,
                    Representation::Mixed => row.planes.mixed += 1,
                    Representation::Bytecode => row.planes.bytecode += 1,
                }
            }
            ClassSourceOutcome::NoBody => row.outcomes.no_body += 1,
            ClassSourceOutcome::Unspelled => row.outcomes.unspelled += 1,
            ClassSourceOutcome::Refused { .. } => row.outcomes.refused += 1,
        }
        if method.text.contains("@bytecode") {
            row.bytecode_quotes += 1;
        }
        if method.text.contains("jarde_refused_body") {
            row.refused_bodies += 1;
        }
        for marker in &method.markers {
            *row.marker_kinds.entry(marker_kind(marker)).or_default() += 1;
        }
    }
    row
}

/// The family environment: the whole bcprov jar is the application domain's one root; the frozen
/// platform headers are the parent (boot) domain, delegated parent-first. `SnapshotAll` is the
/// scope that lets the resolution see every other class of the jar — the family-level property
/// the probe measures (the single-class policy is the recorded boundary, not this probe's
/// environment).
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

fn row_of<'a>(rows: &'a [ClassRow], name: &str) -> &'a ClassRow {
    rows.iter()
        .find(|row| row.class == name)
        .unwrap_or_else(|| panic!("the probe row for {name} is present"))
}

#[test]
#[ignore = "needs the external read-only bcprov jar (see the module header): `cargo test -p jarde --test s38_bcprov_family_probe -- --ignored`; the location can be overridden with JARDE_S38_BCPROV_JAR"]
fn bcprov_family_environment_records_denominator_quality() {
    let jar_path = std::env::var("JARDE_S38_BCPROV_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR));
    let bcprov_bytes = std::fs::read(&jar_path)
        .expect("the external bcprov jar is readable (see the module header for the location)");
    // The candidate table is probe input, so it is checked against the jar's own entries:
    // a mistyped internal name must fail loudly here instead of becoming a phantom data row.
    let candidates: Vec<&str> = CANDIDATE_FAMILIES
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
    for name in &candidates {
        assert!(
            jar_class_entries.contains(&format!("{name}.class")),
            "{name} is not a class entry of the bcprov jar"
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

    let rows: Vec<ClassRow> = candidates
        .iter()
        .map(|name| probe_class(&engine, &content, name))
        .collect();

    // Every candidate answered with a decision the probe can record; a performed report always
    // bound exactly the requested name.
    for row in &rows {
        let performed = row.request == "performed";
        assert!(
            performed || row.detail.is_some(),
            "{}: the probe recorded neither a report nor an honest stop",
            row.class
        );
        if performed {
            assert!(
                row.methods > 0 || row.header.is_some(),
                "{}: a performed report carries no member walk and no declaration",
                row.class
            );
        }
    }

    // ------------------------------------------------------------------
    // Key control: the two generic `Store<T>` interfaces. Under the family
    // environment the interface definition the header proof reads
    // (`org/bouncycastle/util/Store`) resolves from the same jar, so the class
    // signature is projected into the header — attribute, refusal and spelled
    // header are pinned exactly.
    // ------------------------------------------------------------------
    let cert_store = row_of(&rows, "org/bouncycastle/jcajce/PKIXCertStore");
    assert_eq!(cert_store.request, "performed");
    assert_eq!(
        cert_store.signature.as_deref(),
        Some(
            "<T:Ljava/security/cert/Certificate;>Ljava/lang/Object;Lorg/bouncycastle/util/Store<TT;>;"
        ),
        "PKIXCertStore's own raw class Signature"
    );
    assert_eq!(
        cert_store.signature_refusal, None,
        "PKIXCertStore must not refuse its class Signature under the family environment"
    );
    let cert_header = cert_store
        .header
        .as_deref()
        .expect("performed report header");
    assert!(
        cert_header.contains("<T extends java.security.cert.Certificate>"),
        "PKIXCertStore's projected header names the type variable and its bound: {cert_header}"
    );
    assert!(
        cert_header.contains("org.bouncycastle.util.Store<T>"),
        "PKIXCertStore's projected header carries the parameterized Store contract: {cert_header}"
    );
    assert!(
        cert_store
            .signature_marker
            .as_deref()
            .is_some_and(|marker| marker.contains("` projected")),
        "the envelope states the projected class Signature: {:?}",
        cert_store.signature_marker
    );

    let crl_store = row_of(&rows, "org/bouncycastle/jcajce/PKIXCRLStore");
    assert_eq!(crl_store.request, "performed");
    assert_eq!(
        crl_store.signature.as_deref(),
        Some("<T:Ljava/security/cert/CRL;>Ljava/lang/Object;Lorg/bouncycastle/util/Store<TT;>;"),
        "PKIXCRLStore's own raw class Signature"
    );
    assert_eq!(
        crl_store.signature_refusal, None,
        "PKIXCRLStore must not refuse its class Signature under the family environment"
    );
    let crl_header = crl_store
        .header
        .as_deref()
        .expect("performed report header");
    assert!(
        crl_header.contains("<T extends java.security.cert.CRL>"),
        "PKIXCRLStore's projected header names the type variable and its bound: {crl_header}"
    );
    assert!(
        crl_header.contains("org.bouncycastle.util.Store<T>"),
        "PKIXCRLStore's projected header carries the parameterized Store contract: {crl_header}"
    );
    assert!(
        crl_store
            .signature_marker
            .as_deref()
            .is_some_and(|marker| marker.contains("` projected")),
        "the envelope states the projected class Signature: {:?}",
        crl_store.signature_marker
    );

    // The long tail: whatever the projection answered for the remaining candidates is recorded
    // whole in the probe output; the cells below pin the structural facts only. The two
    // `Selector` classes were the recorded boundary of the own-variable channel — a class
    // handing its own type variable to a parameterized parent interface refused — and that
    // channel now covers the class shape behind the same raw-superclass gate. Each raw
    // attribute therefore projects exactly like the `Store` interfaces above: the header pins
    // are exact, refusal none, and the envelope states the projection.
    for (name, raw, bound) in [
        (
            "org/bouncycastle/jcajce/PKIXCertStoreSelector",
            "<T:Ljava/security/cert/Certificate;>Ljava/lang/Object;Lorg/bouncycastle/util/Selector<TT;>;",
            "<T extends java.security.cert.Certificate>",
        ),
        (
            "org/bouncycastle/jcajce/PKIXCRLStoreSelector",
            "<T:Ljava/security/cert/CRL;>Ljava/lang/Object;Lorg/bouncycastle/util/Selector<TT;>;",
            "<T extends java.security.cert.CRL>",
        ),
    ] {
        let row = row_of(&rows, name);
        assert_eq!(row.request, "performed");
        assert_eq!(
            row.signature.as_deref(),
            Some(raw),
            "{name}'s own raw class Signature"
        );
        assert_eq!(
            row.signature_refusal, None,
            "{name}'s own-variable `implements` entry projects under the family environment"
        );
        let header = row.header.as_deref().expect("performed report header");
        assert_eq!(
            header,
            format!(
                "public class {}{bound} extends java.lang.Object implements org.bouncycastle.util.Selector<T>",
                name.rsplit('/').next().unwrap_or(name)
            ),
            "{name}'s projected header spells the type variable, its bound and the parameterized Selector contract"
        );
        assert!(
            row.signature_projected,
            "{name} claims the projection its header states"
        );
        assert!(
            row.signature_marker
                .as_deref()
                .is_some_and(|marker| marker.contains("` projected")),
            "the envelope states the projected class Signature: {:?}",
            row.signature_marker
        );
    }
    for name in [
        "org/bouncycastle/jcajce/PKIXCertStoreSelector$1",
        "org/bouncycastle/jcajce/PKIXCertStoreSelector$Builder",
        "org/bouncycastle/jcajce/PKIXCRLStoreSelector$1",
        "org/bouncycastle/jcajce/PKIXCRLStoreSelector$Builder",
        "org/bouncycastle/jce/provider/PKIXNameConstraintValidator",
        "org/bouncycastle/jce/provider/PKIXNameConstraintValidatorException",
        "org/bouncycastle/math/ec/LongArray",
    ] {
        let row = row_of(&rows, name);
        assert_eq!(
            row.signature, None,
            "{name} declares no class Signature; the probe must not claim one"
        );
        assert_eq!(
            row.signature_refusal, None,
            "{name} has no Signature projection to refuse"
        );
        assert_eq!(
            row.signature_marker, None,
            "{name} carries no class Signature marker at all"
        );
    }
    // LongArray is the partial-recovery cell: at least one member is recovered as structured
    // Java and at least one member is not — the class is neither all-fallback nor a false
    // whole-class success.
    let long_array = row_of(&rows, "org/bouncycastle/math/ec/LongArray");
    assert_eq!(long_array.request, "performed");
    assert!(
        long_array.planes.structured >= 1,
        "LongArray recovers at least one structured member: {long_array:?}"
    );
    assert!(
        long_array.planes.fallback + long_array.bytecode_quotes + long_array.refused_bodies >= 1,
        "LongArray keeps at least one not-recovered member (fallback, quoted or refused): {long_array:?}"
    );

    // ------------------------------------------------------------------
    // Step two: the denominator quality distribution over the historical
    // regions. The universality loop above already covers every step-two
    // row (a performed report or an honest recorded stop); the cells below
    // pin the boundary facts of the new families. Per-class budget overruns
    // stay recorded as the entry's own non-performed stop — the probe never
    // retries — and the whole table lands in the probe output JSON.
    // ------------------------------------------------------------------

    // The generic-container surface: the definitions the step-one clients project through,
    // pinned on their own. All three interfaces are generic with resolvable parents, so each
    // raw attribute must appear and project without a refusal.
    let store = row_of(&rows, "org/bouncycastle/util/Store");
    assert_eq!(store.request, "performed");
    assert_eq!(
        store.signature.as_deref(),
        Some("<T:Ljava/lang/Object;>Ljava/lang/Object;"),
        "Store's own raw class Signature"
    );
    assert_eq!(
        store.signature_refusal, None,
        "Store must not refuse its class Signature under the family environment"
    );
    assert!(
        store
            .header
            .as_deref()
            .is_some_and(|header| header.contains("interface Store<T>")),
        "Store's projected header spells the generic interface: {:?}",
        store.header
    );

    let selector = row_of(&rows, "org/bouncycastle/util/Selector");
    assert_eq!(selector.request, "performed");
    assert_eq!(
        selector.signature.as_deref(),
        Some("<T:Ljava/lang/Object;>Ljava/lang/Object;Ljava/lang/Cloneable;"),
        "Selector's own raw class Signature"
    );
    assert_eq!(
        selector.signature_refusal, None,
        "Selector must not refuse its class Signature under the family environment"
    );
    assert!(
        selector
            .header
            .as_deref()
            .is_some_and(|header| header.contains("java.lang.Cloneable")),
        "Selector's projected header spells its Cloneable parent: {:?}",
        selector.header
    );

    let iterable = row_of(&rows, "org/bouncycastle/util/Iterable");
    assert_eq!(iterable.request, "performed");
    assert_eq!(
        iterable.signature.as_deref(),
        Some("<T:Ljava/lang/Object;>Ljava/lang/Object;Ljava/lang/Iterable<TT;>;"),
        "Iterable's own raw class Signature (parameterized platform parent)"
    );
    assert_eq!(
        iterable.signature_refusal, None,
        "Iterable must not refuse its class Signature under the family environment"
    );
    assert!(
        iterable
            .header
            .as_deref()
            .is_some_and(|header| header.contains("java.lang.Iterable<T>")),
        "Iterable's projected header spells the parameterized platform parent: {:?}",
        iterable.header
    );

    // `CollectionStore` hands its own type variable to two parameterized own interfaces —
    // the class shape of the same own-variable channel, so both entries project: the
    // boundary is the raw-superclass gate and the proved parent definitions, not the kind.
    let collection_store = row_of(&rows, "org/bouncycastle/util/CollectionStore");
    assert_eq!(collection_store.request, "performed");
    assert_eq!(
        collection_store.signature.as_deref(),
        Some(
            "<T:Ljava/lang/Object;>Ljava/lang/Object;Lorg/bouncycastle/util/Store<TT;>;Lorg/bouncycastle/util/Iterable<TT;>;"
        ),
        "CollectionStore's own raw class Signature"
    );
    assert_eq!(
        collection_store.signature_refusal, None,
        "CollectionStore's own-variable `implements` entries project under the family environment"
    );
    assert_eq!(
        collection_store.header.as_deref(),
        Some(
            "public class CollectionStore<T> extends java.lang.Object implements org.bouncycastle.util.Store<T>, org.bouncycastle.util.Iterable<T>"
        ),
        "CollectionStore's projected header spells both parameterized own contracts"
    );
    assert!(
        collection_store.signature_projected,
        "CollectionStore claims the projection its header states"
    );

    // `StringList` extends a parameterized own interface with a concrete argument and has no
    // own type variable: the projection answers with the raw attribute, no refusal and the
    // spelled header — the interface-kind `extends` channel, pinned exactly.
    let string_list = row_of(&rows, "org/bouncycastle/util/StringList");
    assert_eq!(string_list.request, "performed");
    assert_eq!(
        string_list.signature.as_deref(),
        Some("Ljava/lang/Object;Lorg/bouncycastle/util/Iterable<Ljava/lang/String;>;"),
        "StringList's own raw class Signature (concrete-argument parent)"
    );
    assert_eq!(
        string_list.signature_refusal, None,
        "StringList must not refuse its class Signature under the family environment"
    );
    assert!(
        string_list.signature_projected,
        "StringList's concrete-argument parent projects: {string_list:?}"
    );

    // The class-kind own-variable cell whose parent definition this probe environment does
    // not provide: `java/util/Iterator` is neither a jar entry nor the platform interface
    // fact, so the entry is not proved and the whole header keeps the refusal it had — the
    // own-variable channel spells an entry only behind a proved definition.
    let arrays_iterator = row_of(&rows, "org/bouncycastle/util/Arrays$Iterator");
    assert_eq!(arrays_iterator.request, "performed");
    assert_eq!(
        arrays_iterator.signature.as_deref(),
        Some("<T:Ljava/lang/Object;>Ljava/lang/Object;Ljava/util/Iterator<TT;>;"),
        "Arrays$Iterator's own raw class Signature (parameterized platform parent)"
    );
    let arrays_iterator_refusal = arrays_iterator
        .signature_refusal
        .as_deref()
        .expect("the unproved parent definition keeps the header refusal");
    assert!(
        arrays_iterator_refusal.contains("class_generic_source_unproved"),
        "Arrays$Iterator's unprojected signature is an explicit gate refusal: {arrays_iterator_refusal}"
    );
    assert!(
        !arrays_iterator.signature_projected,
        "Arrays$Iterator must not claim a projection while its refusal stands"
    );

    // The nested implementor of the parameterized `StringList` contract refuses the same way:
    // its own-header gates answer before any parent channel is asked (and its superclass
    // entry, not an `implements` entry, carries the parameterization — a different shape than
    // the own-variable channel covers).
    let string_list_impl = row_of(&rows, "org/bouncycastle/util/Strings$StringListImpl");
    assert_eq!(string_list_impl.request, "performed");
    assert_eq!(
        string_list_impl.signature.as_deref(),
        Some("Ljava/util/ArrayList<Ljava/lang/String;>;Lorg/bouncycastle/util/StringList;"),
        "Strings$StringListImpl's own raw class Signature"
    );
    let string_list_impl_refusal = string_list_impl
        .signature_refusal
        .as_deref()
        .expect("the nested parameterized implementor refuses today");
    assert!(
        string_list_impl_refusal.contains("class_generic_source_unproved"),
        "Strings$StringListImpl's unprojected signature is an explicit gate refusal: {string_list_impl_refusal}"
    );
    assert!(
        !string_list_impl.signature_projected,
        "Strings$StringListImpl must not claim a projection while its refusal stands"
    );

    // The plain interfaces without a Signature attribute: no signature, no refusal, no
    // marker, and every abstract member answers the honest no-body outcome.
    for name in [
        "org/bouncycastle/util/StreamParser",
        "org/bouncycastle/util/Memoable",
        "org/bouncycastle/util/Encodable",
        "org/bouncycastle/math/ec/ECMultiplier",
    ] {
        let row = row_of(&rows, name);
        assert_eq!(row.request, "performed");
        assert_eq!(
            row.signature, None,
            "{name} declares no class Signature; the probe must not claim one"
        );
        assert_eq!(
            row.signature_refusal, None,
            "{name} has no Signature projection to refuse"
        );
        assert_eq!(
            row.signature_marker, None,
            "{name} carries no class Signature marker at all"
        );
        assert!(
            row.methods > 0 && row.outcomes.no_body == row.methods,
            "{name}'s abstract members all answer no body: {row:?}"
        );
    }
    // The 0-member interfaces behave differently and each pin is exact: `PreCompInfo` is the
    // truly empty marker (the report is its header alone), while `ECConstants` walks exactly
    // one member — the class initializer that carries its BigInteger constants.
    let pre_comp_info = row_of(&rows, "org/bouncycastle/math/ec/PreCompInfo");
    assert_eq!(pre_comp_info.request, "performed");
    assert_eq!(
        pre_comp_info.methods, 0,
        "PreCompInfo is the empty marker interface: {pre_comp_info:?}"
    );
    assert!(
        pre_comp_info.header.is_some(),
        "PreCompInfo's performed report still spells the class header"
    );
    let ec_constants = row_of(&rows, "org/bouncycastle/math/ec/ECConstants");
    assert_eq!(ec_constants.request, "performed");
    assert_eq!(
        ec_constants.methods, 1,
        "ECConstants walks exactly its class initializer: {ec_constants:?}"
    );
    assert_eq!(
        ec_constants.planes.structured, 1,
        "the constants initializer recovers as structured Java: {ec_constants:?}"
    );
    assert!(
        ec_constants.header.is_some(),
        "ECConstants's performed report spells the class header"
    );

    // The simple exception family: constructors-only classes that must recover as fully
    // structured Java — no fallback plane, no quoted bytecode, no refused bodies, and no
    // class Signature anywhere in the family.
    for name in EXCEPTION_FAMILY {
        let row = row_of(&rows, name);
        assert_eq!(
            row.request, "performed",
            "{name}: the exception family cell must answer with a report"
        );
        assert!(row.methods >= 1, "{name} declares at least one constructor");
        assert_eq!(
            row.signature, None,
            "{name} declares no class Signature; the probe must not claim one"
        );
        assert_eq!(
            row.signature_refusal, None,
            "{name} has no Signature projection to refuse"
        );
        assert!(
            row.planes.structured == row.methods && row.planes.java == row.methods,
            "{name}'s members must all recover as structured Java: {row:?}"
        );
        assert_eq!(
            row.planes.fallback
                + row.planes.conservative
                + row.bytecode_quotes
                + row.refused_bodies,
            0,
            "{name}'s trivial constructors leave no not-recovered tail: {row:?}"
        );
    }

    // The region cells around LongArray: the bit-op and static-utility companions answer
    // with real member walks (the exact distributions are recorded whole in the probe
    // output; the structural forms here stay tolerant to member-level evolution).
    for name in [
        "org/bouncycastle/util/Pack",
        "org/bouncycastle/util/Arrays",
        "org/bouncycastle/math/ec/SimpleBigDecimal",
        "org/bouncycastle/math/ec/Tnaf",
        "org/bouncycastle/math/ec/WNafUtil",
        "org/bouncycastle/math/ec/ECPoint",
        "org/bouncycastle/math/ec/ECCurve",
    ] {
        let row = row_of(&rows, name);
        assert_eq!(
            row.request, "performed",
            "{name}: the region cell must answer with a report"
        );
        assert!(
            row.methods >= 5,
            "{name} is a method-rich region cell: {row:?}"
        );
    }
    // ASN.1 base cells: the abstract base and the constant-bearing types walk members; the
    // DER shells are the small-subclass cells.
    for name in [
        "org/bouncycastle/asn1/ASN1Object",
        "org/bouncycastle/asn1/ASN1Integer",
        "org/bouncycastle/asn1/ASN1ObjectIdentifier",
        "org/bouncycastle/asn1/ASN1InputStream",
    ] {
        let row = row_of(&rows, name);
        assert!(
            row.request == "performed" || row.request == "incomplete",
            "{name}: the ASN.1 cell answers with a report or an honest budget stop, got {row:?}"
        );
        assert!(
            row.methods >= 1 || row.detail.is_some(),
            "{name}: neither a member walk nor a recorded stop"
        );
    }
    for name in [
        "org/bouncycastle/asn1/DERBoolean",
        "org/bouncycastle/asn1/DERInteger",
        "org/bouncycastle/asn1/DERSequence",
    ] {
        let row = row_of(&rows, name);
        assert_eq!(
            row.request, "performed",
            "{name}: the DER shell cell must answer with a report"
        );
        assert!(
            row.methods >= 1,
            "{name} carries its own constructor/encoding members: {row:?}"
        );
    }

    // The rebuilt denominator reaches the historical scale: the collected method count over
    // the whole candidate table is at least the frozen 12-class record it extends.
    let collected_methods: u64 = rows.iter().map(|row| row.methods).sum();
    assert!(
        collected_methods >= 363,
        "the rebuilt denominator reaches the 363-method record scale: {collected_methods}"
    );

    if let Ok(output) = std::env::var("JARDE_S38_PROBE_OUTPUT") {
        std::fs::write(
            output,
            serde_json::to_vec_pretty(&rows).expect("the probe rows serialize"),
        )
        .expect("the probe output file is written");
    }
}
