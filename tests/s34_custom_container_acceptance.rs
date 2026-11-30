//! Task 3.4 acceptance: a custom generic container's declared arguments propagate along the
//! selected physical parent Header end-to-end through the public Engine class-source entry.
//!
//! The custom container classes are compiled at test time with javac (`--release 8 -g:none`,
//! empty classpath, random-nonce scratch directory — the `compile_fixture` convention of
//! `same_class_generic_call_inventory_tests` in `src/facade.rs`), so no binary fixture for the
//! custom container is committed. The referenced platform types resolve from the real Java 8
//! headers the repository already pins for the engine suites
//! (`s2b-declared-local-consumer-r5/platform`), the same reuse as
//! `tests/s2b_engine_declared_methods.rs`. Every recovery goes through the public
//! `Engine::class_source` entry with a two-domain application/boot environment; no internal
//! helper orchestrates the proof.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

const MARKER: &str = "declared source types and physical consumers committed together";

// The declared argument domain must resolve the referenced platform types from real class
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

const HOLDER_SOURCE: &str = r#"
public class Holder<T> {
    protected T value;
    public void put(T v) { this.value = v; }
    public T get() { return this.value; }
}
"#;

const STRING_HOLDER_SOURCE: &str = r#"
public class StringHolder extends Holder<String> {
    public String relay() {
        String local1 = this.get();
        this.put(local1);
        return local1;
    }
    public static String drive(StringHolder h, String s) {
        h.put(s);
        return h.get();
    }
}
"#;

const DRIVER_SOURCE: &str = r#"
public class Driver {
    public static void main(String[] args) {
        StringHolder h = new StringHolder();
        System.out.println(h.relay());
        System.out.println(StringHolder.drive(h, "world"));
        System.out.println(h.get());
        System.out.println(h.relay());
    }
}
"#;

// Negative 1: the parent application carries a non-exact argument, so no declared binding may
// be produced from the `List<?>` substitution.
const WILD_HOLDER_SOURCE: &str = r#"
public class WildHolder extends Holder<java.util.List<?>> {
    public java.util.List<?> relay() {
        java.util.List<?> local1 = this.get();
        this.put(local1);
        return local1;
    }
}
"#;

// Negative 2: the parent Header is absent from every domain, so the inheritance substitution
// is unprovable for this class even though its own Signature claims `Holder<String>`.
const ORPHAN_HOLDER_SOURCE: &str = r#"
public class OrphanHolder extends Holder<String> {
    public String relay() {
        String local1 = this.get();
        this.put(local1);
        return local1;
    }
}
"#;

// Negative 3: the method's own type variable must not instantiate member types; a call into
// `echo` keeps the physical erased call shape with its real checkcast instead.
const IDENTITY_HOLDER_SOURCE: &str = r#"
public class IdentityHolder<U> extends Holder<U> {
    public <M> M echo(M m) { return m; }
    public java.lang.String useEcho(java.lang.String s) { return echo(s); }
}
"#;

struct ScratchDirectory(std::path::PathBuf);

impl ScratchDirectory {
    fn new(prefix: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("jarde-s34-{prefix}-{}-{nonce}", std::process::id()));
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

fn compiled_class<'a>(compiled: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    &compiled
        .iter()
        .find(|(compiled_name, _)| compiled_name == name)
        .unwrap_or_else(|| panic!("the {name} class compiles"))
        .1
}

fn run_driver(directory: &std::path::Path) -> String {
    let run = std::process::Command::new("java")
        .arg("-cp")
        .arg(directory)
        .arg("Driver")
        .output()
        .expect("java runs");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("the driver output is UTF-8")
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

fn class_request(
    snapshot: &ArtifactSnapshot,
    platform: &ArtifactSnapshot,
    class_name: &str,
) -> ClassSourceRequest {
    let root = |snapshot: &ArtifactSnapshot| LoadRoot::Container {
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
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::ExplicitDomains {
                domains: vec![
                    LoadDomain {
                        loader: app.clone(),
                        parent_loader: Some(boot.clone()),
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![root(snapshot)],
                        module_mode: ModuleMode::ClassPath,
                        external_override: RuntimeUncertainty::None,
                        runtime_transformation: RuntimeUncertainty::None,
                    },
                    LoadDomain {
                        loader: boot,
                        parent_loader: None,
                        delegation: DelegationPolicy::ParentFirst,
                        roots: vec![root(platform)],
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

fn recover(
    engine: &Engine,
    app: &ArtifactSnapshot,
    platform: &ArtifactSnapshot,
    class_name: &str,
    budget: &mut Budget,
) -> ClassSourceReport {
    let request = class_request(app, platform, class_name);
    match engine.class_source(&[app.clone(), platform.clone()], &request, budget) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("{class_name}: unexpected class-source result: {other:?}"),
    }
}

fn application_snapshot(
    engine: &Engine,
    classes: &[(&str, &[u8])],
    open_budget: &mut Budget,
) -> ArtifactSnapshot {
    let names: Vec<Vec<u8>> = classes
        .iter()
        .map(|(name, _)| format!("{name}.class").into_bytes())
        .collect();
    let entries: Vec<(&[u8], &[u8])> = names
        .iter()
        .zip(classes)
        .map(|(name, (_, bytes))| (name.as_slice(), *bytes))
        .collect();
    engine
        .open(ArtifactInput::bytes(jar(&entries)), open_budget)
        .expect("the compiled application classes open")
}

fn platform_snapshot(engine: &Engine, open_budget: &mut Budget) -> ArtifactSnapshot {
    engine
        .open(ArtifactInput::bytes(jar(PLATFORM_CLASSES)), open_budget)
        .expect("the pinned platform headers open")
}

fn method<'a>(report: &'a ClassSourceReport, name: &[u8]) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name)
        .unwrap_or_else(|| panic!("missing method {:?}", String::from_utf8_lossy(name)))
}

/// The exact composed text the assembled class presentation places for this member.
fn projected_member_text(
    report: &ClassSourceReport,
    member_index: u64,
) -> &ClassSourceProjectedMemberText {
    report
        .projection_inputs
        .member_texts
        .iter()
        .find(|projected| projected.member == member_index)
        .unwrap_or_else(|| panic!("member {member_index} has a projected member text"))
}

fn recovered_body<'a>(
    report: &'a ClassSourceReport,
    name: &[u8],
) -> &'a jarde_java::report::RecoveryReport {
    match &method(report, name).outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!(
            "the physical body of {:?} is recovered: {other:?}",
            String::from_utf8_lossy(name)
        ),
    }
}

/// The BCI of the one `checkcast` instruction in the named physical method. javac inserts
/// exactly one there for these fixtures, so a count mismatch fails loudly instead of pinning
/// a guessed offset.
fn single_checkcast_bci(bytes: &[u8], name: &[u8], descriptor: &[u8]) -> u32 {
    let inspection = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        },
        &mut task_budget(&[]).expect("the bytecode inspector budget"),
    )
    .expect("the public bytecode inspector reads the selected body");
    let matches = inspection
        .instructions
        .iter()
        .filter(|instruction| instruction.opcode == 0xc0)
        .map(|instruction| instruction.bci)
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "the fixture method carries exactly one physical checkcast"
    );
    matches[0]
}

#[test]
fn engine_propagates_custom_container_arguments_along_the_validated_inheritance_path() {
    let scratch = ScratchDirectory::new("positive");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_SOURCE),
            ("StringHolder", STRING_HOLDER_SOURCE),
            ("Driver", DRIVER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[
            ("Holder", compiled_class(&compiled, "Holder")),
            ("StringHolder", compiled_class(&compiled, "StringHolder")),
        ],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the recovery budget");

    let report = recover(&engine, &app, &platform, "StringHolder", &mut budget);
    println!("STRING_HOLDER_BEGIN\n{}\nSTRING_HOLDER_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The class declaration publishes the substituted parent application.
    let declaration = report
        .declaration
        .as_ref()
        .expect("the class declaration is staged");
    assert!(declaration.generic_refusal.is_none());
    assert!(
        declaration
            .declaration
            .contains("public class StringHolder extends Holder<java.lang.String>"),
        "{}",
        declaration.declaration
    );
    assert!(report.text.contains(
        "// jarde: class Signature `LHolder<Ljava/lang/String;>;` projected after physical parent erasure proof"
    ));

    // relay(): the local is declared String through the substituted get() return type, and
    // both member consumers run on the parameterized application — with no Object wrapping.
    let relay = method(&report, b"relay");
    let relay_projection = projected_member_text(&report, relay.item.index);
    assert!(
        relay_projection
            .text
            .contains("public java.lang.String relay() {"),
        "{}",
        relay_projection.text
    );
    assert!(relay_projection.text.contains(MARKER));
    assert!(
        relay_projection
            .text
            .contains("java.lang.String local1 = (java.lang.String) this.get();"),
        "the local declaration spells the substituted get() result: {}",
        relay_projection.text
    );
    assert!(
        relay_projection.text.contains("this.put(local1);"),
        "the put consumer keeps the substituted formal without an Object wrapper: {}",
        relay_projection.text
    );
    assert!(relay_projection.text.contains("return local1;"));
    assert!(
        !relay_projection.text.contains("java.lang.Object"),
        "no erased Object wrapper or unproved cast appears in the committed body: {}",
        relay_projection.text
    );
    // The recovered `(java.lang.String)` cast corresponds to the physical checkcast javac
    // inserted for the concrete assignment; the committed emission keeps that provenance.
    let relay_checkcast = single_checkcast_bci(
        compiled_class(&compiled, "StringHolder"),
        b"relay",
        b"()Ljava/lang/String;",
    );
    let relay_emission = relay_projection
        .emission
        .as_ref()
        .expect("the committed relay body is re-spellable");
    assert!(!relay_emission.body.is_empty() && !relay_emission.segments.is_empty());
    assert!(
        relay_emission
            .segments
            .iter()
            .any(|segment| segment.bcis.contains(&relay_checkcast)),
        "the committed emission keeps the physical checkcast BCI {relay_checkcast}"
    );
    let relay_body = recovered_body(&report, b"relay");
    assert_eq!(
        relay_body.content,
        jarde_java::report::RecoveryContent::ContainsStatements
    );
    assert!(
        !relay_body.source_map.of_bci(relay_checkcast).is_empty(),
        "the recovered body maps the physical checkcast at BCI {relay_checkcast}"
    );

    // drive(): the static form also consumes the substituted put(String) formal with its
    // physical argument, and get()'s return projection is String.
    let drive = method(&report, b"drive");
    let drive_projection = projected_member_text(&report, drive.item.index);
    assert!(
        drive_projection.text.contains(
            "public static java.lang.String drive(StringHolder arg0, java.lang.String arg1) {"
        ),
        "{}",
        drive_projection.text
    );
    assert!(drive_projection.text.contains(MARKER));
    assert!(
        drive_projection.text.contains("arg0.put(arg1);"),
        "the call site consumes the substituted put(String) formal: {}",
        drive_projection.text
    );
    assert!(
        drive_projection
            .text
            .contains("return (java.lang.String) arg0.get();"),
        "get()'s return projection is String: {}",
        drive_projection.text
    );
    assert!(
        !drive_projection.text.contains("java.lang.Object"),
        "no erased Object wrapper or unproved cast appears in the committed body: {}",
        drive_projection.text
    );
    let drive_checkcast = single_checkcast_bci(
        compiled_class(&compiled, "StringHolder"),
        b"drive",
        b"(LStringHolder;Ljava/lang/String;)Ljava/lang/String;",
    );
    let drive_emission = drive_projection
        .emission
        .as_ref()
        .expect("the committed drive body is re-spellable");
    assert!(
        drive_emission
            .segments
            .iter()
            .any(|segment| segment.bcis.contains(&drive_checkcast)),
        "the committed emission keeps the physical checkcast BCI {drive_checkcast}"
    );

    // Both consumers committed their declared bodies together with their physical consumers;
    // the constructor has no declared consumers to commit.
    assert_eq!(
        report.text.matches(MARKER).count(),
        2,
        "relay and drive each commit their declared source types with their physical consumers"
    );

    // The inherited protected field is not republished by the subclass source; the T=String
    // substitution is observable through the call-site behavior pinned above instead.
    assert!(
        report.fields.is_empty(),
        "StringHolder publishes no field rows of its own: {:?}",
        report.fields
    );

    // The container class itself recovers through the same entry: its own field keeps the
    // declared variable, and the field's reader commits the declared consumer.
    let holder = recover(&engine, &app, &platform, "Holder", &mut budget);
    println!("HOLDER_BEGIN\n{}\nHOLDER_END", holder.text);
    assert!(matches!(holder.execution, ExecutionReport::Complete { .. }));
    let holder_declaration = holder
        .declaration
        .as_ref()
        .expect("the container declaration is staged");
    assert!(holder_declaration.generic_refusal.is_none());
    assert!(
        holder_declaration
            .declaration
            .contains("public class Holder<T>"),
        "{}",
        holder_declaration.declaration
    );
    let value = holder
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"value")
        .expect("the container's own field stays in its physical field row");
    assert!(value.generic_signature_projected);
    assert_eq!(value.declaration.as_deref(), Some("protected T value"));
    let put = method(&holder, b"put");
    assert!(
        put.declaration
            .as_deref()
            .expect("put keeps its declaration")
            .contains("public void put(T arg1)")
    );
    assert!(
        recovered_body(&holder, b"put")
            .text
            .contains("this.value = arg1;")
    );
    let get = method(&holder, b"get");
    assert!(
        get.declaration
            .as_deref()
            .expect("get keeps its declaration")
            .contains("public T get()")
    );
    assert!(
        recovered_body(&holder, b"get")
            .text
            .contains("return this.value;")
    );
    assert_eq!(
        holder.text.matches(MARKER).count(),
        1,
        "get commits its declared field consumer; put carries its own same-class projection marker"
    );

    // Controlled recompile and execution comparison: the recovered source text compiles
    // under javac again and the driver behaves identically to the original classes.
    let original_output = run_driver(&scratch.0);
    assert_eq!(
        original_output.trim(),
        "null\nworld\nworld\nworld",
        "the original fixture behavior is deterministic"
    );
    let recovered_scratch = ScratchDirectory::new("recompiled");
    compile_sources(
        &[
            ("Holder", &holder.text),
            ("StringHolder", &report.text),
            ("Driver", DRIVER_SOURCE),
        ],
        &recovered_scratch.0,
    );
    let recompiled_output = run_driver(&recovered_scratch.0);
    assert_eq!(
        recompiled_output, original_output,
        "the recompiled recovered sources reproduce the original driver behavior"
    );
}

#[test]
fn engine_refuses_a_non_exact_parent_argument_with_the_raw_header() {
    let scratch = ScratchDirectory::new("wildcard");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_SOURCE),
            ("WildHolder", WILD_HOLDER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[
            ("Holder", compiled_class(&compiled, "Holder")),
            ("WildHolder", compiled_class(&compiled, "WildHolder")),
        ],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the wildcard recovery budget");
    let report = recover(&engine, &app, &platform, "WildHolder", &mut budget);
    println!("WILD_HOLDER_BEGIN\n{}\nWILD_HOLDER_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The wildcard argument keeps the class header raw, with the precise refusal recorded.
    let declaration = report
        .declaration
        .as_ref()
        .expect("the physical class declaration is retained");
    assert!(declaration.generic_refusal.is_some());
    assert!(
        declaration
            .declaration
            .contains("public class WildHolder extends Holder"),
        "{}",
        declaration.declaration
    );
    assert!(
        report
            .text
            .contains("// jarde: class Signature `LHolder<Ljava/util/List<*>;>;` not projected")
    );
    assert!(report.text.contains(
        "// jarde: class Signature projection refused: unsupported (class_generic_source_unproved): only a single direct Parent<String> superclass is supported for a class without type parameters"
    ));

    // The method keeps the erased presentation with its precise refusal marker and body.
    let relay = method(&report, b"relay");
    assert!(
        relay
            .declaration
            .as_deref()
            .expect("the erased relay declaration is retained")
            .contains("public java.util.List relay()")
    );
    assert!(report.text.contains(
        "// jarde: generic Signature projection refused for `relay()Ljava/util/List;`: unsupported (ordinary_generic_source_unproved): same-run Program/SSA cannot prove the body under parameterized types"
    ));
    let body = recovered_body(&report, b"relay");
    assert!(
        body.text
            .contains("java.util.List local1 = (java.util.List) this.get();")
    );
    assert!(
        body.text.contains("this.put((java.lang.Object) local1);"),
        "the erased body wraps the argument for the raw put formal: {}",
        body.text
    );
    assert!(body.text.contains("return local1;"));
    assert_eq!(
        report.text.matches(MARKER).count(),
        0,
        "a wildcard parent application commits no declared consumer"
    );
}

#[test]
fn engine_refuses_inheritance_substitution_when_the_parent_header_is_absent() {
    let scratch = ScratchDirectory::new("orphan");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_SOURCE),
            ("OrphanHolder", ORPHAN_HOLDER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    // Only the child is staged: the parent definition is missing from every domain.
    let app = application_snapshot(
        &engine,
        &[("OrphanHolder", compiled_class(&compiled, "OrphanHolder"))],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the orphan recovery budget");
    let report = recover(&engine, &app, &platform, "OrphanHolder", &mut budget);
    println!("ORPHAN_HOLDER_BEGIN\n{}\nORPHAN_HOLDER_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    let declaration = report
        .declaration
        .as_ref()
        .expect("the physical class declaration is retained");
    assert!(declaration.generic_refusal.is_some());
    assert!(
        declaration
            .declaration
            .contains("public class OrphanHolder extends Holder"),
        "{}",
        declaration.declaration
    );
    assert!(
        report
            .text
            .contains("// jarde: class Signature `LHolder<Ljava/lang/String;>;` not projected")
    );
    assert!(report.text.contains(
        "// jarde: class Signature projection refused: unsupported (class_generic_source_unproved): direct superclass does not resolve to one proved single-parameter parent definition"
    ));

    let relay = method(&report, b"relay");
    assert!(
        relay
            .declaration
            .as_deref()
            .expect("the erased relay declaration is retained")
            .contains("public java.lang.String relay()")
    );
    let body = recovered_body(&report, b"relay");
    assert!(
        body.text
            .contains("java.lang.String local1 = (java.lang.String) this.get();")
    );
    assert!(
        body.text.contains("this.put((java.lang.Object) local1);"),
        "the erased body wraps the argument for the raw put formal: {}",
        body.text
    );
    assert!(body.text.contains("return local1;"));
    assert_eq!(
        report.text.matches(MARKER).count(),
        0,
        "a missing parent Header commits no declared consumer"
    );
}

#[test]
fn engine_refuses_method_level_type_variables_and_keeps_the_physical_call_shape() {
    let scratch = ScratchDirectory::new("inference");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_SOURCE),
            ("IdentityHolder", IDENTITY_HOLDER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[
            ("Holder", compiled_class(&compiled, "Holder")),
            (
                "IdentityHolder",
                compiled_class(&compiled, "IdentityHolder"),
            ),
        ],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the inference recovery budget");
    let report = recover(&engine, &app, &platform, "IdentityHolder", &mut budget);
    println!(
        "IDENTITY_HOLDER_BEGIN\n{}\nIDENTITY_HOLDER_END",
        report.text
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The parameterized parent application of a generic class stays refused.
    let declaration = report
        .declaration
        .as_ref()
        .expect("the physical class declaration is retained");
    assert!(declaration.generic_refusal.is_some());
    assert!(
        declaration
            .declaration
            .contains("public class IdentityHolder extends Holder"),
        "{}",
        declaration.declaration
    );
    assert!(
        report.text.contains(
            "// jarde: class Signature `<U:Ljava/lang/Object;>LHolder<TU;>;` not projected"
        )
    );
    assert!(report.text.contains(
        "// jarde: class Signature projection refused: unsupported (class_generic_source_unproved): parameterized or nested parent needs a separate inherited-member proof"
    ));

    // The method's own type variable is never published nor instantiated for members.
    let echo = method(&report, b"echo");
    assert!(
        echo.declaration
            .as_deref()
            .expect("the erased echo declaration is retained")
            .contains("public java.lang.Object echo(java.lang.Object arg1)")
    );
    let echo_body = recovered_body(&report, b"echo");
    assert!(echo_body.text.contains("return arg1;"));
    assert!(
        !report.text.contains("<M>"),
        "the method-level variable is never spelled or instantiated: {}",
        report.text
    );

    // The call into a method that declares its own variable keeps the physical erased call
    // with its real checkcast instead of a proved declared call.
    let use_echo = method(&report, b"useEcho");
    assert!(
        use_echo
            .declaration
            .as_deref()
            .expect("the erased useEcho declaration is retained")
            .contains("public java.lang.String useEcho(java.lang.String arg1)")
    );
    let use_body = recovered_body(&report, b"useEcho");
    assert!(
        use_body
            .text
            .contains("return (java.lang.String) this.echo((java.lang.Object) arg1);"),
        "the call keeps the erased widening and the physical checkcast: {}",
        use_body.text
    );
    assert_eq!(
        report.text.matches(MARKER).count(),
        0,
        "a method-level variable instantiates no member consumer"
    );
}

const ALPHA_SOURCE: &str = r#"
public class Alpha {
    public int tag;
    public Alpha(int tag) { this.tag = tag; }
    public int alphaTag() { return this.tag; }
}
"#;

const BETA_SOURCE: &str = r#"
public class Beta {
    public int tag;
    public Beta(int tag) { this.tag = tag; }
    public int betaTag() { return this.tag; }
}
"#;

const STORE_SOURCE: &str = r#"
public class Store<K, V> {
    public K key;
    public V val;
    public void put(K key, V val) {
        this.key = key;
        this.val = val;
    }
    public K getKey() { return this.key; }
    public V getVal() { return this.val; }
}
"#;

const FLIP_SOURCE: &str = r#"
public class Flip<K, V> extends Store<V, K> {
    public V relayKey() { return this.getKey(); }
}
"#;

const NOTE_SOURCE: &str = r#"
public class Note extends Flip<Alpha, Beta> {
    public Alpha readVal(Beta key, Alpha val) {
        this.put(key, val);
        Alpha local = this.getVal();
        return local;
    }
    public Beta readKey() { return this.getKey(); }
}
"#;

const NOTE_DRIVER_SOURCE: &str = r#"
public class Driver {
    public static void main(String[] args) {
        Note note = new Note();
        System.out.println(note.readVal(new Beta(7), new Alpha(3)).alphaTag());
        System.out.println(note.readKey().betaTag());
        System.out.println(note.val.alphaTag());
        System.out.println(note.key.betaTag());
    }
}
"#;

const LEFT_SOURCE: &str = r#"
public class Left {
    public int mark;
    public Left(int mark) { this.mark = mark; }
    public int leftMark() { return this.mark; }
}
"#;

const RIGHT_SOURCE: &str = r#"
public class Right {
    public int mark;
    public Right(int mark) { this.mark = mark; }
    public int rightMark() { return this.mark; }
}
"#;

const BIN_SOURCE: &str = r#"
public class Bin<P, Q> {
    public P head;
    public Q tail;
    public void place(P head, Q tail) {
        this.head = head;
        this.tail = tail;
    }
    public P getHead() { return this.head; }
    public Q getTail() { return this.tail; }
}
"#;

const TURN_SOURCE: &str = r#"
public class Turn<P, Q> extends Bin<Q, P> {
    public Q relayHead() { return this.getHead(); }
}
"#;

// The read is the first statement, so its checkcast sits before the inherited write.
const CARD_SOURCE: &str = r#"
public class Card extends Turn<Left, Right> {
    public Left readTail(Right head, Left tail) {
        Left local = this.getTail();
        this.place(head, tail);
        return local;
    }
    public Right readHead() { return this.getHead(); }
}
"#;

const CARD_DRIVER_SOURCE: &str = r#"
public class Driver {
    public static void main(String[] args) {
        Card card = new Card();
        Left seen = card.readTail(new Right(11), new Left(4));
        System.out.println(seen == null ? 0 : seen.leftMark());
        System.out.println(card.readHead().rightMark());
        System.out.println(card.tail.leftMark());
        System.out.println(card.head.rightMark());
    }
}
"#;

struct SwapFixture {
    label: &'static str,
    earlier_read: bool,
    base: &'static str,
    mid: &'static str,
    leaf: &'static str,
    left: &'static str,
    right: &'static str,
    k: &'static str,
    v: &'static str,
    key_field: &'static str,
    val_field: &'static str,
    put: &'static str,
    get_key: &'static str,
    get_val: &'static str,
    read_val: &'static str,
    read_key: &'static str,
    sources: &'static [(&'static str, &'static str)],
    output: &'static str,
}

struct InvokeSite {
    bci: u32,
    owner: Vec<u8>,
    name: Vec<u8>,
    descriptor: Vec<u8>,
}

fn physical_invokes(bytes: &[u8], name: &[u8], descriptor: &[u8]) -> Vec<InvokeSite> {
    let mut budget = task_budget(&[]).expect("the selector budget");
    let pool = class_facts(bytes, &mut budget)
        .expect("the original class facts")
        .constant_pool;
    let inspection = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes(name.to_vec()),
            descriptor: JvmBytes(descriptor.to_vec()),
        },
        &mut budget,
    )
    .expect("the public bytecode inspector reads the selected body");
    let mut sites = Vec::new();
    for instruction in &inspection.instructions {
        if !matches!(instruction.opcode, 0xb6 | 0xb7 | 0xb8 | 0xb9) {
            continue;
        }
        let index = instruction
            .constant_pool_index
            .expect("an invoke names a constant-pool selector");
        let entry = cp_entry(&pool, index).expect("the invoke operand is in the original pool");
        let (owner, name, descriptor) = match &entry.kind {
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
            } => (owner, name, descriptor),
            other => panic!("invoke operand is not a method selector: {other:?}"),
        };
        sites.push(InvokeSite {
            bci: instruction.bci,
            owner: owner.0.clone(),
            name: name.0.clone(),
            descriptor: descriptor.0.clone(),
        });
    }
    sites
}

fn member_projection<'a>(report: &'a ClassSourceReport, name: &str) -> &'a str {
    method(report, name.as_bytes()).text.as_str()
}

fn reference_descriptor(params: &[&str], result: &str) -> Vec<u8> {
    let mut descriptor = vec![b'('];
    for param in params {
        descriptor.push(b'L');
        descriptor.extend_from_slice(param.as_bytes());
        descriptor.push(b';');
    }
    descriptor.push(b')');
    descriptor.push(b'L');
    descriptor.extend_from_slice(result.as_bytes());
    descriptor.push(b';');
    descriptor
}

fn declaration_text(report: &ClassSourceReport) -> &str {
    report
        .declaration
        .as_ref()
        .map(|declaration| declaration.declaration.as_str())
        .unwrap_or("")
}

fn class_header_projects(report: &ClassSourceReport, expected: &str) -> bool {
    matches!(report.execution, ExecutionReport::Complete { .. })
        && report
            .declaration
            .as_ref()
            .is_some_and(|declaration| declaration.generic_refusal.is_none())
        && declaration_text(report).contains(expected)
}

/// One `<K,V> -> <V,K>` chain. `left` is the leaf's first argument and the base value;
/// `right` is the leaf's second argument and the base key.
fn assert_three_level_swap(case: &SwapFixture) {
    let scratch = ScratchDirectory::new(case.label);
    let compiled = compile_sources(case.sources, &scratch.0);
    let original_output = run_driver(&scratch.0);
    assert_eq!(
        original_output.trim(),
        case.output,
        "{}: original driver",
        case.label
    );

    let read_val_desc = reference_descriptor(&[case.right, case.left], case.left);
    let read_key_desc = reference_descriptor(&[], case.right);
    let leaf_bytes = compiled_class(&compiled, case.leaf);
    let read_sites = physical_invokes(leaf_bytes, case.read_val.as_bytes(), &read_val_desc);
    let erased_get = b"()Ljava/lang/Object;";
    let erased_put = b"(Ljava/lang/Object;Ljava/lang/Object;)V";
    let owner = case.leaf.as_bytes();
    let _ = read_sites
        .iter()
        .find(|site| {
            site.owner == owner
                && site.name == case.get_val.as_bytes()
                && site.descriptor == erased_get
        })
        .unwrap_or_else(|| {
            panic!(
                "{}: original {} does not invoke erased {}",
                case.label, case.read_val, case.get_val
            )
        });
    let put_site = read_sites
        .iter()
        .find(|site| {
            site.owner == owner && site.name == case.put.as_bytes() && site.descriptor == erased_put
        })
        .unwrap_or_else(|| {
            panic!(
                "{}: original {} does not invoke erased {}",
                case.label, case.read_val, case.put
            )
        });
    let checkcast = single_checkcast_bci(leaf_bytes, case.read_val.as_bytes(), &read_val_desc);
    if case.earlier_read {
        assert!(
            checkcast < put_site.bci,
            "{}: the renamed read must sit before the write (checkcast {checkcast}, write {})",
            case.label,
            put_site.bci
        );
    } else {
        assert!(
            checkcast > put_site.bci,
            "{}: the read follows the write (checkcast {checkcast}, write {})",
            case.label,
            put_site.bci
        );
    }

    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[
            (case.left, compiled_class(&compiled, case.left)),
            (case.right, compiled_class(&compiled, case.right)),
            (case.base, compiled_class(&compiled, case.base)),
            (case.mid, compiled_class(&compiled, case.mid)),
            (case.leaf, compiled_class(&compiled, case.leaf)),
        ],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the three-level recovery budget");
    let leaf = recover(&engine, &app, &platform, case.leaf, &mut budget);
    let mid = recover(&engine, &app, &platform, case.mid, &mut budget);
    let base = recover(&engine, &app, &platform, case.base, &mut budget);

    let leaf_extends = format!("extends {}<{}, {}>", case.mid, case.left, case.right);
    let mid_extends = format!("extends {}<{}, {}>", case.base, case.v, case.k);
    let leaf_header = class_header_projects(&leaf, &leaf_extends);
    let mid_header = class_header_projects(&mid, &mid_extends);
    let base_header = class_header_projects(
        &base,
        &format!("class {}<{}, {}>", case.base, case.k, case.v),
    ) || class_header_projects(
        &base,
        &format!(
            "class {}<{} extends java.lang.Object, {} extends java.lang.Object>",
            case.base, case.k, case.v
        ),
    );
    let read_val = member_projection(&leaf, case.read_val);
    let read_key = member_projection(&leaf, case.read_key);
    let leaf_body = read_val.contains(&format!("this.{}(arg1, arg2);", case.put))
        && !read_val.contains("(java.lang.Object)")
        && read_val.contains(MARKER)
        && read_val.contains(&format!("{} local", case.left))
        && read_val.contains(&format!("({}) this.{}();", case.left, case.get_val))
        && read_key.contains(&format!("return ({}) this.{}();", case.right, case.get_key));
    let key_decl = format!("public {} {}", case.k, case.key_field);
    let val_decl = format!("public {} {}", case.v, case.val_field);
    let key_field = base
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == case.key_field.as_bytes());
    let val_field = base
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == case.val_field.as_bytes());
    let fields_ok = key_field.is_some_and(|field| {
        field.generic_signature_projected && field.declaration.as_deref() == Some(key_decl.as_str())
    }) && val_field.is_some_and(|field| {
        field.generic_signature_projected && field.declaration.as_deref() == Some(val_decl.as_str())
    });
    let put = member_projection(&base, case.put);
    let get_key = member_projection(&base, case.get_key);
    let get_val = member_projection(&base, case.get_val);
    let base_members = put.contains(&format!(
        "public void {}({} arg1, {} arg2)",
        case.put, case.k, case.v
    )) && put.contains(&format!("this.{} = arg1;", case.key_field))
        && put.contains(&format!("this.{} = arg2;", case.val_field))
        && get_key.contains(&format!("public {} {}()", case.k, case.get_key))
        && get_key.contains(&format!("return this.{};", case.key_field))
        && get_val.contains(&format!("public {} {}()", case.v, case.get_val))
        && get_val.contains(&format!("return this.{};", case.val_field));
    let family_ready =
        leaf_header && mid_header && base_header && leaf_body && fields_ok && base_members;
    assert!(
        family_ready,
        "three-level <K,V> -> <V,K> was not recovered\nleaf header {leaf_header}: {}\nmid header {mid_header}: {}\nbase header {base_header}: {}\nread body:\n{read_val}\nkey body:\n{read_key}\nput:\n{put}\ngetKey:\n{get_key}\ngetVal:\n{get_val}\nLEAF:\n{}\nMID:\n{}\nBASE:\n{}",
        declaration_text(&leaf),
        declaration_text(&mid),
        declaration_text(&base),
        leaf.text,
        mid.text,
        base.text
    );

    let mut recovered_sources: Vec<(&str, &str)> = case
        .sources
        .iter()
        .map(|(name, source)| (*name, *source))
        .collect();
    for (name, text) in [
        (case.base, base.text.as_str()),
        (case.mid, mid.text.as_str()),
        (case.leaf, leaf.text.as_str()),
    ] {
        let slot = recovered_sources
            .iter_mut()
            .find(|(source_name, _)| *source_name == name)
            .expect("the family source is part of the fixture");
        slot.1 = text;
    }
    let recovered_scratch = ScratchDirectory::new(&format!("{}-recompiled", case.label));
    compile_sources(&recovered_sources, &recovered_scratch.0);
    assert_eq!(
        run_driver(&recovered_scratch.0),
        original_output,
        "recovered-family behavior diverged",
    );
    let read_map = recovered_body(&leaf, case.read_val.as_bytes());
    assert!(
        !read_map.source_map.of_bci(checkcast).is_empty(),
        "{}: recovered source map keeps physical checkcast {checkcast}\n{read_val}",
        case.label
    );
    let key_checkcast = single_checkcast_bci(leaf_bytes, case.read_key.as_bytes(), &read_key_desc);
    let key_map = recovered_body(&leaf, case.read_key.as_bytes());
    assert!(
        !key_map.source_map.of_bci(key_checkcast).is_empty(),
        "{}: recovered source map keeps physical checkcast {key_checkcast}\n{read_key}",
        case.label
    );
}

#[test]
fn engine_applies_stable_kv_swap_through_three_custom_types() {
    assert_three_level_swap(&SwapFixture {
        label: "swap",
        earlier_read: false,
        base: "Store",
        mid: "Flip",
        leaf: "Note",
        left: "Alpha",
        right: "Beta",
        k: "K",
        v: "V",
        key_field: "key",
        val_field: "val",
        put: "put",
        get_key: "getKey",
        get_val: "getVal",
        read_val: "readVal",
        read_key: "readKey",
        sources: &[
            ("Alpha", ALPHA_SOURCE),
            ("Beta", BETA_SOURCE),
            ("Store", STORE_SOURCE),
            ("Flip", FLIP_SOURCE),
            ("Note", NOTE_SOURCE),
            ("Driver", NOTE_DRIVER_SOURCE),
        ],
        output: "3\n7\n3\n7",
    });
    assert_three_level_swap(&SwapFixture {
        label: "renamed-earlier",
        earlier_read: true,
        base: "Bin",
        mid: "Turn",
        leaf: "Card",
        left: "Left",
        right: "Right",
        k: "P",
        v: "Q",
        key_field: "head",
        val_field: "tail",
        put: "place",
        get_key: "getHead",
        get_val: "getTail",
        read_val: "readTail",
        read_key: "readHead",
        sources: &[
            ("Left", LEFT_SOURCE),
            ("Right", RIGHT_SOURCE),
            ("Bin", BIN_SOURCE),
            ("Turn", TURN_SOURCE),
            ("Card", CARD_SOURCE),
            ("Driver", CARD_DRIVER_SOURCE),
        ],
        output: "0\n11\n4\n11",
    });
}
