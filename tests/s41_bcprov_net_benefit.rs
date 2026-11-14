//! Task 3.8 acceptance: the net-recovery-benefit cells this mechanism round delivered on the
//! fixed bcprov package (`openspec/changes/restructure-demand-driven-recovery` A2.3–A2.4, the
//! 固定包净恢复收益 clause), pinned through the public [`Engine::class_source`] entry on the
//! same external read-only jar the s38/s39/s40 probes use.
//!
//! The cells and their pins:
//!
//! 1. **The family-level environment** (`eaa01847`): recovering a class alongside the jar it
//!    names in its headers is a capability the single-class policy does not have. Under
//!    `EnvironmentPolicy::SingleClass` the parent-interface proof stops (`Unresolved` → the
//!    `class_generic_source_unproved` refusal), while the family environment resolves the
//!    sibling definition from the same jar and projects the signature into the header. Both
//!    recoveries run in one test, on the same class bytes, differing only in the environment —
//!    the before/after is executable, not merely recorded.
//! 2. **The Selector-shape projection** (`516ad360`): a plain class handing its own type
//!    variable to a parameterized parent interface kept its raw attribute behind the
//!    inherited-member refusal while the same shape on an interface projected; the gate now
//!    reads the entry grammar for both shapes. The before state is the recorded flip (the
//!    commit message and the s38 pins it flipped); this test pins the after state on the
//!    denominator and, as a separately labelled contrast fact, the same classes' refusal under
//!    the single-class policy — the unresolved-parent direction, not the pre-flip record.
//! 3. **The overload admission** (`d863ffb9`): `put(T)` beside `put(java.util.List)` erased to
//!    an uncompilable `Object` wrapper before substitution was ever consulted; the strict
//!    most-specific winner admits the family so `put(T)`, the field and `get()` commit
//!    together. That shape is a custom-container fixture, not a bcprov class, and its pin is
//!    the existing default-suite test
//!    `tests/s35_call_target_correspondence.rs::engine_admits_the_overloaded_generic_target_through_the_strict_winner`
//!    (controlled recompile-and-run) — this file adds no duplicate fixture.
//!
//! # Source and portability of the jar
//!
//! The bcprov jar is an **external, read-only** file of the local workspace, not a repository
//! fixture (the s38 convention). The location can be overridden with `JARDE_S41_BCPROV_JAR`.
//!
//! Run with:
//!
//! ```text
//! cargo test -p jarde --test s41_bcprov_net_benefit -- --ignored
//! ```

use flate2::bufread::DeflateDecoder;
use jarde::*;
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::slice;

/// Where the external read-only bcprov jar lives on the probe machine (source of the candidate
/// classes; see the module header). Overridable with `JARDE_S41_BCPROV_JAR`.
const BCPROV_JAR: &str = "/Users/lordcasser/workspace/vulnerability/vulhub/weblogic/weak_password/decrypt/lib/bcprov-jdk15on-152.jar";

/// The platform headers the probe provides, exactly the frozen Java 8 headers the engine suites
/// pin (`tests/s39_bcprov_matrix_holdout.rs` uses the same table).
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

fn jar_class_bytes(jar: &[u8], name: &str) -> Vec<u8> {
    let path = format!("{name}.class");
    let archive = rawzip::ZipArchive::from_slice(jar).expect("the bcprov jar reads as a zip");
    let mut entries = archive.entries();
    while let Some(header) = entries.next_entry().expect("the bcprov entry header reads") {
        if header.file_path().as_ref() == path.as_bytes() {
            let entry = archive
                .get_entry(header.wayfinder())
                .expect("the bcprov entry is located");
            let decoder = DeflateDecoder::new(entry.data());
            let mut bytes = Vec::new();
            entry
                .verifying_reader(decoder)
                .read_to_end(&mut bytes)
                .expect("the bcprov class entry decompresses");
            return bytes;
        }
    }
    panic!("{name} is a class entry of the bcprov jar");
}

/// The class Signature state a performed report carries: the raw attribute, the refusal the
/// projection wrote, the spelled header, the envelope marker and the projection claim.
struct SignatureState {
    signature: Option<String>,
    refusal: Option<String>,
    header: Option<String>,
    marker: Option<String>,
    projected: bool,
}

fn signature_state(report: &ClassSourceReport) -> SignatureState {
    let declaration = report.declaration.as_ref();
    let signature = declaration
        .and_then(|d| d.generic_signature.as_ref())
        .map(|raw| String::from_utf8_lossy(&raw.0).into_owned());
    let refusal = declaration.and_then(|d| d.generic_refusal.clone());
    SignatureState {
        projected: signature.is_some() && refusal.is_none(),
        signature,
        refusal,
        header: declaration.map(|d| d.declaration.clone()),
        marker: report
            .text
            .lines()
            .find(|line| line.starts_with("// jarde: class Signature "))
            .map(str::to_owned),
    }
}

/// One recovery under the **single-class policy**: the extracted class file is its own snapshot,
/// with no sibling definitions to resolve — the recorded boundary the family environment
/// replaced (`eaa01847`).
fn single_class_source(engine: &Engine, class_bytes: &[u8], name: &str) -> ClassSourceReport {
    let mut budget = task_budget(&[]).expect("the task defaults are a bounded budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(class_bytes.to_vec()), &mut budget)
        .expect("the bcprov class file opens as one snapshot");
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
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
            loader: LoaderId("app".into()),
        },
    };
    let Ok(OperationOutcome::Performed(report)) =
        engine.class_source(slice::from_ref(&snapshot), &request, &mut budget)
    else {
        panic!("{name}: the single-class policy still performs the class request");
    };
    report
}

/// One recovery under the **family environment**: the whole bcprov jar is the application
/// domain's one root, delegating parent-first to the frozen platform headers (the s38/s39
/// environment, `eaa01847`).
fn family_source(engine: &Engine, content: &[ArtifactSnapshot], name: &str) -> ClassSourceReport {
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
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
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
    };
    let mut budget = task_budget(&[]).expect("the task defaults are a bounded budget");
    let Ok(OperationOutcome::Performed(report)) =
        engine.class_source(content, &request, &mut budget)
    else {
        panic!("{name}: the family environment performs the class request");
    };
    report
}

fn open_content(engine: &Engine) -> Vec<ArtifactSnapshot> {
    let jar_bytes = std::fs::read(
        std::env::var("JARDE_S41_BCPROV_JAR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR)),
    )
    .expect("the external bcprov jar is readable (see the module header)");
    let platform_bytes = {
        let mut output = Cursor::new(Vec::new());
        {
            let mut archive = rawzip::ZipArchiveWriter::new(&mut output);
            for (name, bytes) in PLATFORM_CLASSES {
                let (mut entry, config) = archive
                    .new_file(rawzip::path::EntryPath::verbatim(name.to_vec()))
                    .compression_method(rawzip::CompressionMethod::new(0))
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
    };
    let mut open_budget = task_budget(&[]).expect("the task defaults are a bounded budget");
    let bcprov = engine
        .open(ArtifactInput::bytes(jar_bytes), &mut open_budget)
        .expect("the bcprov jar opens as one snapshot");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("the platform header jar opens as one snapshot");
    vec![bcprov, platform]
}

fn bcprov_bytes() -> Vec<u8> {
    std::fs::read(
        std::env::var("JARDE_S41_BCPROV_JAR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(BCPROV_JAR)),
    )
    .expect("the external bcprov jar is readable (see the module header)")
}

/// Cell 1 — the family-level environment (`eaa01847`). The same class bytes recover two ways,
/// differing only in the environment: the single-class policy refuses the parameterized-parent
/// header (the sibling definition it needs is outside its reach), the family environment
/// resolves the definition from the same jar and projects the signature into the header. The
/// interfaces are the three generic heads whose projection predates the Selector-shape flip —
/// the environment, not the shape, is the only variable here.
#[test]
#[ignore = "needs the external read-only bcprov jar (see the module header): `cargo test -p jarde --test s41_bcprov_net_benefit -- --ignored`; the jar location can be overridden with JARDE_S41_BCPROV_JAR"]
fn family_environment_projects_the_store_headers_the_single_class_policy_refuses() {
    let engine = Engine::new();
    let content = open_content(&engine);
    let jar = bcprov_bytes();

    for (name, raw) in [
        (
            "org/bouncycastle/jcajce/PKIXCertStore",
            "<T:Ljava/security/cert/Certificate;>Ljava/lang/Object;Lorg/bouncycastle/util/Store<TT;>;",
        ),
        (
            "org/bouncycastle/jcajce/PKIXCRLStore",
            "<T:Ljava/security/cert/CRL;>Ljava/lang/Object;Lorg/bouncycastle/util/Store<TT;>;",
        ),
        (
            "org/bouncycastle/util/Iterable",
            "<T:Ljava/lang/Object;>Ljava/lang/Object;Ljava/lang/Iterable<TT;>;",
        ),
    ] {
        let before = signature_state(&single_class_source(
            &engine,
            &jar_class_bytes(&jar, name),
            name,
        ));
        assert_eq!(
            before.signature.as_deref(),
            Some(raw),
            "{name}: the raw class Signature attribute is carried either way"
        );
        let refusal = before
            .refusal
            .as_deref()
            .unwrap_or_else(|| panic!("{name}: the single-class policy refuses the header"));
        assert!(
            refusal.contains("class_generic_source_unproved"),
            "{name}: the single-class refusal names the gate: {refusal}"
        );
        assert!(
            !before.projected,
            "{name}: the single-class policy claims no projection"
        );
        assert!(
            before
                .marker
                .as_deref()
                .is_some_and(|marker| marker.contains("` not projected")),
            "{name}: the envelope states the refusal: {:?}",
            before.marker
        );

        let after = signature_state(&family_source(&engine, &content, name));
        assert_eq!(
            after.refusal, None,
            "{name}: the family environment resolves the parent definition from the same jar"
        );
        assert_eq!(
            after.signature.as_deref(),
            Some(raw),
            "{name}: the projected signature is the same raw attribute"
        );
        assert!(
            after
                .marker
                .as_deref()
                .is_some_and(|marker| marker.contains("` projected")),
            "{name}: the envelope states the projection: {:?}",
            after.marker
        );
        let header = after.header.as_deref().expect("performed report header");
        assert!(
            header.contains(if name.ends_with("Iterable") {
                "interface Iterable<T>"
            } else {
                "org.bouncycastle.util.Store<T>"
            }),
            "{name}: the projected header spells the parameterized contract: {header}"
        );
    }
}

/// Cell 2 — the Selector-shape projection (`516ad360`). A plain class handing its own type
/// variable to a parameterized parent interface projects exactly like the interface shape: the
/// raw attribute, no refusal, the spelled header, the envelope's projection claim. The before
/// state is the recorded flip (the commit message and the s38 pins it flipped); the single-class
/// contrast below is the unresolved-parent direction and is labelled as such, not as the
/// pre-flip record.
#[test]
#[ignore = "needs the external read-only bcprov jar (see the module header): `cargo test -p jarde --test s41_bcprov_net_benefit -- --ignored`; the jar location can be overridden with JARDE_S41_BCPROV_JAR"]
fn selector_shape_classes_project_their_own_variable_interface_arguments() {
    let engine = Engine::new();
    let content = open_content(&engine);
    let jar = bcprov_bytes();

    for (name, raw, header) in [
        (
            "org/bouncycastle/jcajce/PKIXCertStoreSelector",
            "<T:Ljava/security/cert/Certificate;>Ljava/lang/Object;Lorg/bouncycastle/util/Selector<TT;>;",
            "public class PKIXCertStoreSelector<T extends java.security.cert.Certificate> extends java.lang.Object implements org.bouncycastle.util.Selector<T>",
        ),
        (
            "org/bouncycastle/jcajce/PKIXCRLStoreSelector",
            "<T:Ljava/security/cert/CRL;>Ljava/lang/Object;Lorg/bouncycastle/util/Selector<TT;>;",
            "public class PKIXCRLStoreSelector<T extends java.security.cert.CRL> extends java.lang.Object implements org.bouncycastle.util.Selector<T>",
        ),
        (
            "org/bouncycastle/util/CollectionStore",
            "<T:Ljava/lang/Object;>Ljava/lang/Object;Lorg/bouncycastle/util/Store<TT;>;Lorg/bouncycastle/util/Iter\
             able<TT;>;",
            "public class CollectionStore<T> extends java.lang.Object implements org.bouncycastle.util.Store<T>, org.bouncycastle.util.Iterable<T>",
        ),
    ] {
        let state = signature_state(&family_source(&engine, &content, name));
        assert_eq!(
            state.refusal, None,
            "{name}: the own-variable `implements` entry projects under the family environment"
        );
        assert_eq!(
            state.signature.as_deref(),
            Some(raw),
            "{name}: the raw class Signature projects byte-for-byte"
        );
        assert_eq!(
            state.header.as_deref(),
            Some(header),
            "{name}: the projected header spells the type variable and the parameterized contracts"
        );
        assert!(
            state.projected,
            "{name}: claims the projection its header states"
        );
        assert!(
            state
                .marker
                .as_deref()
                .is_some_and(|marker| marker.contains("` projected")),
            "{name}: the envelope states the projected class Signature: {:?}",
            state.marker
        );

        // Contrast fact, separately labelled: under the single-class policy the parent
        // definition is outside the request's reach and the header refuses — this is the
        // unresolved-parent direction, not the pre-flip record of the Selector-shape gate.
        let contrast = signature_state(&single_class_source(
            &engine,
            &jar_class_bytes(&jar, name),
            name,
        ));
        assert!(
            !contrast.projected
                && contrast
                    .refusal
                    .as_deref()
                    .is_some_and(|refusal| refusal.contains("class_generic_source_unproved")),
            "{name}: the single-class policy keeps the header refusal: {:?}",
            contrast.refusal
        );
    }
}
