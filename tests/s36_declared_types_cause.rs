//! Task 3.6 acceptance: the three non-`Found` facts of the declared generic types convergence
//! stay distinguishable in the recovered artifact.
//!
//! `generic_types::declared_value_types` answers `Found`, `Missing`, `Ambiguous` and `Unknown`;
//! the facade folds every non-`Found` answer into a `None` request field, so the recovery could
//! not say *why* it fell back to erasure. This slice keeps the reason as
//! `DeclaredTypesCause`, carried on the recovery request and spelled once, as the member's own
//! envelope comment line `// jarde: declared types {Missing|Ambiguous|Unknown}` — the line the
//! class-source assembly writes into the member block beside the physical envelope facts
//! (A2.1: "不支持 capture/推断 **保留原因**").
//!
//! Scenarios, each compiled at test time with javac (`--release 8 -g:none`, empty classpath —
//! the `compile_sources` convention of `tests/s34_custom_container_acceptance.rs`) and recovered
//! through the public `Engine::class_source` entry (the only path whose member runs demand
//! declared value types):
//!
//! 1. `Missing`: the method's generic Signature names `Absent`, compiled beside it and then
//!    withheld from the recovery environment; the platform `List` header still resolves.
//! 2. `Unknown`: a wildcard type argument (`List<?>`) has no exact binding for this finite
//!    domain. (A method's own type variable `<M> M echo(M m)` does **not** produce this cause:
//!    its declared types bind cleanly, and the generic Signature is projected by the staged
//!    signature channel — see the recorded evidence in the delivery notes.)
//! 3. `Ambiguous`: the same declared fact resolving to two definitions — one container whose
//!    central directory carries the same entry name twice. Cross-root duplication does not
//!    reach the walk's ambiguity: positions are searched in order and the first that decides
//!    wins (`jarde-jvm/src/providers.rs`, `search_class_header`).
//! 4. Control: a normal `Found` shape spells no cause text at all.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

// The declared argument domain resolves the referenced platform types from real class
// definitions; the repository already pins these Java 8 headers for the engine suites.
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

struct ScratchDirectory(std::path::PathBuf);

impl ScratchDirectory {
    fn new(prefix: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("jarde-s36-{prefix}-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the scratch directory is created");
        Self(directory)
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compile the named sources together in `output` and return each class file's bytes. All
/// sources resolve each other in one javac transaction; the empty classpath/sourcepath keeps
/// the compilation independent of the host machine.
fn compile_sources(sources: &[(&str, &str)], output: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let empty = output.join("empty");
    std::fs::create_dir(&empty).expect("the empty Java lookup path is created");
    let mut paths = Vec::new();
    for (name, source) in sources {
        let path = output.join(format!("{name}.java"));
        std::fs::write(&path, source).expect("the fixture source is written");
        paths.push(path);
    }
    let mut command = std::process::Command::new("javac");
    command
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-classpath"])
        .arg(&empty)
        .arg("-sourcepath")
        .arg(&empty);
    for path in &paths {
        command.arg(path);
    }
    command.current_dir(output);
    let compiled = command.output().expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let mut classes = Vec::new();
    for (name, _) in sources {
        let bytes = std::fs::read(output.join(format!("{name}.class")))
            .expect("the compiled class file is read");
        classes.push((name.to_string(), bytes));
    }
    classes
}

fn jar(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, bytes) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("fixture ZIP entry starts");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).expect("fixture bytes are written");
            let (_, descriptor) = writer.finish().expect("fixture entry closes");
            entry.finish(descriptor).expect("fixture record finishes");
        }
        archive.finish().expect("fixture ZIP closes");
    }
    output.into_inner()
}

/// The same jar, with one entry name written twice: the packaging defect that makes one
/// container hold several candidates for one class name — the only ambiguity the resolution
/// walk states, because positions are searched in order and the first one that decides wins.
fn jar_with_duplicated_entry(entries: &[(&[u8], &[u8])], duplicate: (&[u8], &[u8])) -> Vec<u8> {
    let mut all = entries.to_vec();
    all.push(duplicate);
    all.push(duplicate);
    jar(&all)
}

fn class_request(
    app_snapshot: &ArtifactSnapshot,
    platform_snapshot: &ArtifactSnapshot,
    extra_roots: &[LoadRoot],
    class_name: &str,
) -> ClassSourceRequest {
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
    let mut app_roots = vec![container(app_snapshot)];
    app_roots.extend(extra_roots.iter().cloned());
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
        },
        environment: EnvironmentRequest {
            snapshot: app_snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::ExplicitDomains {
                domains: vec![
                    LoadDomain {
                        loader: app.clone(),
                        parent_loader: Some(boot.clone()),
                        delegation: DelegationPolicy::ParentFirst,
                        roots: app_roots,
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                    LoadDomain {
                        loader: boot,
                        parent_loader: None,
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![container(platform_snapshot)],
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

fn class_source(
    engine: &Engine,
    content: &[&ArtifactSnapshot],
    extra_roots: &[LoadRoot],
    class_name: &str,
) -> ClassSourceReport {
    let [app, platform, ..] = content else {
        panic!("the run reads an application snapshot and a platform snapshot");
    };
    let request = class_request(app, platform, extra_roots, class_name);
    let mut snapshots = Vec::with_capacity(content.len());
    snapshots.extend(content.iter().map(|snapshot| (*snapshot).clone()));
    let mut budget = task_budget(&[]).expect("default recovery budget");
    let OperationOutcome::Performed(report) = engine
        .class_source(&snapshots, &request, &mut budget)
        .expect("class-source request is valid")
    else {
        panic!("the recovery of {class_name} completes");
    };
    report
}

const ABSENT_SOURCE: &str = r#"
public class Absent { }
"#;

const MISSING_PROBE_SOURCE: &str = r#"
public class MissingProbe {
    public java.util.List<Absent> get() { return null; }
}
"#;

const UNKNOWN_WILDCARD_SOURCE: &str = r#"
public class WildcardProbe {
    public java.util.List<?> wild() { return null; }
}
"#;

const DUP_SOURCE: &str = r#"
public class Dup { }
"#;

const AMBIGUOUS_PROBE_SOURCE: &str = r#"
public class AmbiguousProbe {
    public java.util.List<Dup> get() { return null; }
}
"#;

const FOUND_PROBE_SOURCE: &str = r#"
public class FoundProbe {
    public java.util.List<String> get() { return null; }
}
"#;

#[test]
fn a_missing_declared_fact_names_its_cause_in_the_member_envelope() {
    let scratch = ScratchDirectory::new("missing");
    let compiled = compile_sources(
        &[
            ("Absent", ABSENT_SOURCE),
            ("MissingProbe", MISSING_PROBE_SOURCE),
        ],
        &scratch.0,
    );
    // The absent dependency's bytes are deliberately withheld from the environment below; only
    // their successful compilation is asserted, because that is what put the name into the
    // probe's Signature.
    let _absent = compiled
        .iter()
        .find(|(name, _)| name == "Absent")
        .expect("the compiled absent dependency exists")
        .1
        .clone();
    let probe = compiled
        .iter()
        .find(|(name, _)| name == "MissingProbe")
        .expect("the compiled probe exists")
        .1
        .clone();
    // The probe's Signature names `flow.Absent`, but the environment provides only the probe
    // and the platform: the declared fact's class is cleanly absent from every position.
    let app_bytes = jar(&[(b"MissingProbe.class", probe.as_slice())]);
    let platform_bytes = jar(PLATFORM_CLASSES);

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut open_budget)
        .expect("the frozen application class opens");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("the frozen platform headers open");

    let report = class_source(&engine, &[&app, &platform], &[], "MissingProbe");
    println!("MISSING_TEXT_BEGIN\n{}\nMISSING_TEXT_END", report.text);
    assert!(
        report.text.contains("// jarde: declared types Missing"),
        "the erased member states the arena's own non-Found fact: {}",
        report.text
    );
    assert!(
        !report.text.contains("declared types Ambiguous")
            && !report.text.contains("declared types Unknown"),
        "the other causes stay distinct: {}",
        report.text
    );
    // The absent dependency is never spelled generically, whatever the fallback does.
    assert!(
        !report.text.contains("Absent<"),
        "the erasure keeps its shape"
    );
}

#[test]
fn a_wildcard_signature_names_unknown_in_the_member_envelope() {
    let scratch = ScratchDirectory::new("wildcard");
    let compiled = compile_sources(&[("WildcardProbe", UNKNOWN_WILDCARD_SOURCE)], &scratch.0);
    let probe = &compiled[0].1;
    let app_bytes = jar(&[(b"WildcardProbe.class", probe.as_slice())]);
    let platform_bytes = jar(PLATFORM_CLASSES);

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut open_budget)
        .expect("the frozen application class opens");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("the frozen platform headers open");

    let report = class_source(&engine, &[&app, &platform], &[], "WildcardProbe");
    println!(
        "UNKNOWN_WILDCARD_TEXT_BEGIN\n{}\nUNKNOWN_WILDCARD_TEXT_END",
        report.text
    );
    assert!(
        report.text.contains("// jarde: declared types Unknown"),
        "a wildcard type argument has no exact binding: {}",
        report.text
    );
    assert!(
        !report.text.contains("declared types Missing")
            && !report.text.contains("declared types Ambiguous"),
        "the other causes stay distinct: {}",
        report.text
    );
}

#[test]
fn a_doubly_provided_declared_fact_names_ambiguous_in_the_member_envelope() {
    let scratch = ScratchDirectory::new("ambiguous");
    let compiled = compile_sources(
        &[
            ("Dup", DUP_SOURCE),
            ("AmbiguousProbe", AMBIGUOUS_PROBE_SOURCE),
        ],
        &scratch.0,
    );
    let dup = compiled
        .iter()
        .find(|(name, _)| name == "Dup")
        .expect("the compiled duplicate exists")
        .1
        .clone();
    let probe = compiled
        .iter()
        .find(|(name, _)| name == "AmbiguousProbe")
        .expect("the compiled probe exists")
        .1
        .clone();
    // The same class name provided twice by ONE container: the resolution walk answers
    // `Ambiguous` for the declared fact — byte-equal duplicates included (providers.rs
    // `decide`: several candidates at one position are not ordered by ordinal either).
    // Cross-root duplication would not do: positions are searched in order and the first
    // one that decides wins.
    let app_bytes = jar_with_duplicated_entry(
        &[(b"AmbiguousProbe.class", probe.as_slice())],
        (b"Dup.class", dup.as_slice()),
    );
    let platform_bytes = jar(PLATFORM_CLASSES);

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut open_budget)
        .expect("the frozen application archive opens");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("the frozen platform headers open");

    let report = class_source(&engine, &[&app, &platform], &[], "AmbiguousProbe");
    println!("AMBIGUOUS_TEXT_BEGIN\n{}\nAMBIGUOUS_TEXT_END", report.text);
    // The packaging defect is a stated fact of the run, not an assumption of this test.
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "duplicate_raw_name"),
        "the archive's own directory repeats the name: {:?}",
        report.diagnostics
    );
    assert!(
        report.text.contains("// jarde: declared types Ambiguous"),
        "the doubly provided declared fact states its real arena fact: {}",
        report.text
    );
    assert!(
        !report.text.contains("declared types Missing")
            && !report.text.contains("declared types Unknown"),
        "the other causes stay distinct: {}",
        report.text
    );
}

#[test]
fn a_found_declared_shape_spells_no_cause_text() {
    let scratch = ScratchDirectory::new("found");
    let compiled = compile_sources(&[("FoundProbe", FOUND_PROBE_SOURCE)], &scratch.0);
    let probe = &compiled[0].1;
    let app_bytes = jar(&[(b"FoundProbe.class", probe.as_slice())]);
    let platform_bytes = jar(PLATFORM_CLASSES);

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut open_budget)
        .expect("the frozen application class opens");
    let platform = engine
        .open(ArtifactInput::bytes(platform_bytes), &mut open_budget)
        .expect("the frozen platform headers open");

    let report = class_source(&engine, &[&app, &platform], &[], "FoundProbe");
    println!("FOUND_TEXT_BEGIN\n{}\nFOUND_TEXT_END", report.text);
    assert!(
        !report.text.contains("declared types"),
        "a bound declared shape carries no refusal cause: {}",
        report.text
    );
    assert!(
        report
            .text
            .contains("public java.util.List<java.lang.String> get()"),
        "the committed generic declaration keeps its source shape: {}",
        report.text
    );
}
