//! S3a-4.8 acceptance-gate step one: the bcprov family-level environment-recovery probe.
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

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::PathBuf;

/// Where the external read-only bcprov jar lives on the probe machine (source of the candidate
/// classes; see the module header). Overridable with `JARDE_S38_BCPROV_JAR`.
const BCPROV_JAR: &str = "/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar";

/// The candidate classes: the 11 extracted classes (nested members included) the previous
/// single-class probe verified analyzable, as internal binary names.
const CANDIDATES: &[&str] = &[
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
fn bcprov_family_environment_projects_generic_store_headers() {
    let jar_path = std::env::var("JARDE_S38_BCPROV_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR));
    let bcprov_bytes = std::fs::read(&jar_path)
        .expect("the external bcprov jar is readable (see the module header for the location)");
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

    let rows: Vec<ClassRow> = CANDIDATES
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
    // `Selector` classes carry their raw signatures **unprojected** — an own type variable
    // handed to a parameterized interface has no inherited-member proof channel yet (the
    // refusal is the engine's own `class_generic_source_unproved` gate, a recorded boundary,
    // not this probe's fix).
    for name in [
        "org/bouncycastle/jcajce/PKIXCertStoreSelector",
        "org/bouncycastle/jcajce/PKIXCRLStoreSelector",
    ] {
        let row = row_of(&rows, name);
        assert!(
            row.signature.is_some(),
            "{name} declares a class Signature; the report must carry it"
        );
        let refusal = row
            .signature_refusal
            .as_deref()
            .expect("the Selector header projection refuses today");
        assert!(
            refusal.contains("class_generic_source_unproved"),
            "{name}'s unprojected signature is an explicit gate refusal: {refusal}"
        );
        assert!(
            !row.signature_projected,
            "{name} must not claim a projection while its refusal stands"
        );
        assert!(
            row.signature_marker
                .as_deref()
                .is_some_and(|marker| marker.contains("` not projected")),
            "the envelope states the unprojected class Signature: {:?}",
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

    if let Ok(output) = std::env::var("JARDE_S38_PROBE_OUTPUT") {
        std::fs::write(
            output,
            serde_json::to_vec_pretty(&rows).expect("the probe rows serialize"),
        )
        .expect("the probe output file is written");
    }
}
