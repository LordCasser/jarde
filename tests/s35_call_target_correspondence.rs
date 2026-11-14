//! Task 3.5 acceptance: the selected call targets of the recovered sources survive a
//! controlled recompile with the same javac. The original class files and the class files
//! recompiled from the recovered sources are compared member by member with `javap -v -c`:
//! every invoke instruction of a recovered member must select the same member
//! (owner/name/descriptor) as the original class, where the substituted formal types align
//! through the Java 8 erasure of the selected declaration (JLS 4.6: a type variable erases to
//! its leftmost bound, so a `put(T)` member selected through the substituted
//! `Holder<java.lang.String>` receiver still compiles to `put(Ljava/lang/Object;)V`).
//!
//! Owner alignment: javac emits the receiver's compile-time type as the `invokevirtual`
//! owner, so the original `this.put(...)` sites carry the subclass owner while the recovered
//! text's declared receiver cast (`((Holder<java.lang.String>) this)`) carries the parent
//! owner. Two owners are the same resolved member when one is the direct superclass of the
//! other and the subclass side declares no member of the same name and descriptor (JVMS 5.4.3.3
//! walks the superclass chain), which the comparison checks against the javap member tables.
//!
//! Delivered evidence:
//!
//! 1. Target correspondence for every invoke of the complete positive family (custom
//!    container + subclass with the `put(T)`→`put(java.lang.String)` substitution alignment,
//!    platform container with `ArrayList.get`/`ArrayList.add` and the `List.add` interface
//!    call), with the complete class set compiled as-is and executed against the original
//!    driver behavior byte for byte.
//! 2. Overload selection: with `put(T)` and `put(java.util.List)` coexisting, the recovered
//!    call site that selects the `put(java.util.List)` overload is admitted by the strict
//!    winner proof (the proved `java.util.List` argument strictly converts only to that
//!    substituted formal) and still recompiles to `put(Ljava/util/List;)V` — an Object-wrapped
//!    degradation would recompile to `put(Ljava/lang/Object;)V` and fail the comparison.
//! 3. The overloaded generic target, admitted as-is: a `put(T)`-target call site under a
//!    coexisting overload is proved by the same strict winner predicate (the proved
//!    `java.lang.String` argument strictly converts to the substituted `put(java.lang.String)`
//!    formal and to no other), so the declared consumer commits, the recovered source compiles
//!    against the projected `Holder<java.lang.String>` header unchanged, and every recompiled
//!    invoke stays the erasure of the selected declaration.
//! 4. Missing-evidence negatives: with the parent Header (or the platform `List` header the
//!    call target needs) removed from the environment, the recovery degrades to the marked
//!    erasure form. The degraded text compiles only with the real dependency on the javac
//!    classpath (it fails without it, so nothing fakes success), and its recompiled call
//!    targets stay faithful to the original through the stable erasure descriptors.
//!
//! The custom container classes are compiled at test time with javac (`--release 8 -g:none`,
//! empty classpath, random-nonce scratch directory — the `compile_sources` convention of
//! `tests/s34_custom_container_acceptance.rs`), so no binary fixture is committed. The
//! platform types resolve from the real Java 8 headers the repository already pins for the
//! engine suites (`s2b-declared-local-consumer-r5/platform`), the same reuse as
//! `tests/s2b_engine_declared_methods.rs`. Every recovery goes through the public
//! `Engine::class_source` entry with a two-domain application/boot environment.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};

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

// The positive custom container family carries no overload: `put(T)` is the only `put`
// member, so the subclass call sites select it against the substituted `Holder<String>`
// receiver and the declared consumer commits (the s34 acceptance shape). The original invoke
// for every put site is the erasure of the selected `put(T)` declaration,
// `put(Ljava/lang/Object;)V`, although the recovered source consumes the substituted
// `put(java.lang.String)` formal — that substitution alignment is the assertion below.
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
        put(local1);
        return local1;
    }
    public static String drive(StringHolder h, String s) {
        h.put(s);
        return h.get();
    }
}
"#;

// The platform container family: the substituted formal consumer along the platform
// inheritance path (`add(E)` selected as `add(java.lang.String)`), a second virtual call
// target in the same method, and the interface call on a `List<String>` formal receiver. A
// `List<String>` local assigned from `this` is not in the supported shape (the class header
// refuses), so the interface receiver is a method formal.
const STRING_LIST_SOURCE: &str = r#"
import java.util.ArrayList;
import java.util.List;

public class StringList extends ArrayList<String> {
    public String relay(List<String> view) {
        String first = get(0);
        this.add(first);
        view.add(first);
        return first;
    }
}
"#;

const FAMILY_DRIVER_SOURCE: &str = r#"
public class Driver {
    public static void main(String[] args) {
        StringHolder h = new StringHolder();
        System.out.println(h.relay());
        System.out.println(StringHolder.drive(h, "world"));
        System.out.println(h.get());
        StringList list = new StringList();
        list.add("seed0");
        list.add("seed1");
        java.util.ArrayList<String> view = new java.util.ArrayList<String>();
        System.out.println(list.relay(view));
        System.out.println(list.size());
        System.out.println(view.size());
        System.out.println(list.get(0));
    }
}
"#;

// The overload family: `put(T)` and `put(java.util.List)` erase to different descriptors, so
// javac keeps both in one class, and every put call site's selected member is pinned by the
// emitted descriptor. A same-erasure pair (`put(T)` with `put(String)`) is not legal Java for
// a `Holder<String>` subclass (same-signature inheritance error), and an overload formal that
// is a supertype of the argument leaves two applicable candidates, where the engine proves no
// member selection. The overload body does not write the `T` field and this Holder carries no
// same-class `put` caller, so `put(T)`, the field and `get()` keep their declared
// projections; the subclass consumes only the overload target here.
const HOLDER_OVERLOAD_SOURCE: &str = r#"
public class Holder<T> {
    protected T value;
    public int overloadHits;
    public void put(T v) { this.value = v; }
    public void put(java.util.List l) { this.overloadHits = this.overloadHits + 1; }
    public T get() { return this.value; }
}
"#;

const STRING_HOLDER_OVERLOAD_SOURCE: &str = r#"
public class StringHolder extends Holder<String> {
    public void relayOverload(java.util.List l) {
        put(l);
    }
}
"#;

const OVERLOAD_DRIVER_SOURCE: &str = r#"
public class Driver {
    public static void main(String[] args) {
        StringHolder h = new StringHolder();
        h.relayOverload(new java.util.ArrayList<String>());
        System.out.println(h.overloadHits);
        System.out.println(h.get());
        h.put("seed");
        System.out.println(h.get());
        System.out.println(h.overloadHits);
    }
}
"#;

// The admitted-overload probe: the same overload-bearing Holder, but the subclass call
// sites select the `put(T)` member. The strict winner predicate proves each site from the
// proved `java.lang.String` argument (strictly convertible to the substituted
// `put(java.lang.String)` formal, to no other), so the declared consumers commit and the
// recovered source compiles unchanged against the projected `Holder<java.lang.String>` header.
const STRING_HOLDER_REFUSED_SOURCE: &str = r#"
public class StringHolder extends Holder<String> {
    public String relay() {
        String local1 = this.get();
        this.put(local1);
        put(local1);
        return local1;
    }
}
"#;

// The missing-parent negative: compiled against the real Holder (the class file references
// it and its invokes carry the physical descriptors), then staged without the parent
// definition in every domain.
const ORPHAN_STRING_HOLDER_SOURCE: &str = r#"
public class OrphanStringHolder extends Holder<String> {
    public String relay(java.util.List local2) {
        String local1 = this.get();
        this.put(local1);
        put(local2);
        return local1;
    }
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
            std::env::temp_dir().join(format!("jarde-s35-{prefix}-{}-{nonce}", std::process::id()));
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
    let (success, log) = try_compile_sources(sources, output, &[]);
    assert!(success, "the fixture sources compile: {log}");
    let mut classes = Vec::new();
    for (name, _) in sources {
        let bytes = std::fs::read(output.join(format!("{name}.class")))
            .expect("the compiled class file is read");
        classes.push((name.to_string(), bytes));
    }
    classes
}

/// Compile the named sources with `--release 8 -g:none` against an explicit classpath
/// (empty when none is given) and return javac's success flag with its diagnostic log.
fn try_compile_sources(
    sources: &[(&str, &str)],
    output: &std::path::Path,
    classpath: &[&std::path::Path],
) -> (bool, String) {
    let lookup = output.join("empty");
    std::fs::create_dir_all(&lookup).expect("the empty Java lookup path is created");
    let mut paths = Vec::new();
    for (name, source) in sources {
        let path = output.join(format!("{name}.java"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the fixture package directory is created");
        }
        std::fs::write(&path, source).expect("the fixture source is written");
        paths.push(path);
    }
    let mut command = std::process::Command::new("javac");
    command.args(["--release", "8", "-g:none", "-Xlint:-options", "-classpath"]);
    if classpath.is_empty() {
        command.arg(&lookup);
    } else {
        let joined = classpath
            .iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(":");
        command.arg(joined);
    }
    command.arg("-sourcepath").arg(&lookup);
    for path in &paths {
        command.arg(path);
    }
    command.current_dir(output);
    let compiled = command.output().expect("javac runs");
    let log = format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );
    (compiled.status.success(), log)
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

fn platform_snapshot_without(
    engine: &Engine,
    omitted: &[u8],
    open_budget: &mut Budget,
) -> ArtifactSnapshot {
    let classes: Vec<(&[u8], &[u8])> = PLATFORM_CLASSES
        .iter()
        .copied()
        .filter(|(name, _)| *name != omitted)
        .collect();
    engine
        .open(ArtifactInput::bytes(jar(&classes)), open_budget)
        .expect("the reduced platform headers open")
}

fn method<'a>(report: &'a ClassSourceReport, name: &[u8]) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name)
        .unwrap_or_else(|| panic!("missing method {:?}", String::from_utf8_lossy(name)))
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

/// The exact composed text the assembled class presentation places for this member: the
/// committed declared body when the member commits one, the erased body otherwise.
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

// ---------------------------------------------------------------------------
// javap -v -c parsing: constant-pool-resolved invoke targets per member.
// ---------------------------------------------------------------------------

/// One invoke instruction with its constant-pool-resolved target. `kind` is javap's opcode
/// mnemonic, which distinguishes a virtual call on the class from the interface call of the
/// same member.
#[derive(Clone, Debug, Eq, PartialEq)]
struct InvokeTarget {
    kind: String,
    owner: String,
    name: String,
    descriptor: String,
}

/// The parsed member set of one class: physical (name, descriptor) → the ordered invoke
/// targets of that member's body, plus every declared (name, descriptor) member and the raw
/// superclass name, for the owner-resolution alignment below.
#[derive(Clone, Debug, Default)]
struct ClassInvokes {
    members: std::collections::BTreeMap<(String, String), Vec<InvokeTarget>>,
    superclass: Option<String>,
}

impl ClassInvokes {
    fn declares(&self, name: &str, descriptor: &str) -> bool {
        self.members
            .contains_key(&(name.to_owned(), descriptor.to_owned()))
    }
}

fn parse_javap(class_directory: &std::path::Path, internal_name: &str) -> ClassInvokes {
    let binary = internal_name.replace('/', ".");
    let output = std::process::Command::new("javap")
        .args(["-v", "-c", "-p", "-classpath"])
        .arg(class_directory)
        .arg(&binary)
        .output()
        .expect("javap runs");
    assert!(
        output.status.success(),
        "javap failed for {internal_name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    parse_javap_text(&String::from_utf8_lossy(&output.stdout))
}

/// Parse the `javap -v -c -p` text of one class. Members are keyed by their physical
/// `descriptor:` line; the constant pool comments carry the fully resolved
/// owner/name/descriptor of each method reference, so the invoke operands (`#idx`) are mapped
/// through those entries rather than through the abbreviated instruction comments.
fn parse_javap_text(text: &str) -> ClassInvokes {
    let mut pool: std::collections::HashMap<u16, String> = std::collections::HashMap::new();
    let mut members: std::collections::BTreeMap<(String, String), Vec<InvokeTarget>> =
        std::collections::BTreeMap::new();
    let mut superclass: Option<String> = None;
    let mut pending_name: Option<String> = None;
    let mut open_member: Option<(String, String, Vec<InvokeTarget>)> = None;

    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            // Constant pool entry, e.g. `   #15 = Methodref #8.#16 // StringHolder.put:...`.
            if let Some((index_text, rest)) = trimmed.split_once(' ')
                && let Ok(index) = index_text.trim_start_matches('#').parse::<u16>()
                && let Some((_, comment)) = rest.split_once("// ")
                && (rest.contains("= Methodref") || rest.contains("= InterfaceMethodref"))
            {
                pool.insert(index, comment.trim().to_owned());
            }
            continue;
        }
        if let Some(after) = line.split(" extends ").nth(1) {
            // The class declaration line; the raw superclass name ends at the generics.
            let superclass_name = after
                .split([' ', '{'])
                .next()
                .unwrap_or_default()
                .split('<')
                .next()
                .unwrap_or_default()
                .trim()
                .replace('.', "/");
            superclass = Some(superclass_name);
        }
        // Member signature lines are indented exactly two spaces; a field signature carries
        // no `(`. Any new signature line ends the previous member's body.
        if line.starts_with("  ") && !line.starts_with("   ") {
            let body = trimmed.trim_end();
            if let Some(opened) = open_member.take() {
                members.insert((opened.0, opened.1), opened.2);
            }
            if body.ends_with(';') && body.contains('(') {
                let signature = body.trim_end_matches(';');
                if let Some(paren) = signature.find('(') {
                    let before = &signature[..paren];
                    pending_name = Some(
                        before
                            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                            .next()
                            .unwrap_or_default()
                            .to_owned(),
                    );
                }
            } else {
                pending_name = None;
            }
            continue;
        }
        if let Some(descriptor) = trimmed.strip_prefix("descriptor: ") {
            // Completes the member opened by the preceding signature line. Field signature
            // lines carry no `(`, so their descriptors never open an invoke collection.
            if let Some(name) = pending_name.take() {
                open_member = Some((name, descriptor.trim().to_owned(), Vec::new()));
            }
            continue;
        }
        // Instruction lines look like `        10: invokevirtual #15,  2 // ...`.
        if let Some((offset_text, rest)) = trimmed.split_once(": ")
            && offset_text.len() <= 4
            && offset_text.chars().all(|c| c.is_ascii_digit())
            && let Some(targets) = open_member.as_mut().map(|(_, _, targets)| targets)
        {
            for kind in [
                "invokevirtual",
                "invokespecial",
                "invokestatic",
                "invokeinterface",
                "invokedynamic",
            ] {
                if let Some(after_kind) = rest.strip_prefix(kind) {
                    let index_text = after_kind
                        .trim_start()
                        .trim_start_matches('#')
                        .split(|c: char| !c.is_ascii_digit())
                        .next()
                        .unwrap_or_default();
                    let index: u16 = index_text
                        .parse()
                        .unwrap_or_else(|_| panic!("javap invoke operand is unreadable: {rest}"));
                    let resolved = pool.get(&index).unwrap_or_else(|| {
                        panic!("javap constant pool lacks the {kind} target #{index}: {rest}")
                    });
                    let (owner, name, descriptor) =
                        split_method_comment(resolved).unwrap_or_else(|| {
                            panic!("javap method comment is unreadable: {resolved}")
                        });
                    targets.push(InvokeTarget {
                        kind: kind.to_owned(),
                        owner,
                        name,
                        descriptor,
                    });
                    break;
                }
            }
        }
    }
    if let Some(opened) = open_member.take() {
        members.insert((opened.0, opened.1), opened.2);
    }
    ClassInvokes {
        members,
        superclass,
    }
}

/// Split javap's constant-pool comment `Owner.name:(descriptor)` — or
/// `Owner."<init>":(descriptor)` — into its three parts. The owner keeps javap's internal
/// name form (`java/util/List` or a bare default-package name).
fn split_method_comment(comment: &str) -> Option<(String, String, String)> {
    let paren = comment.find(':')?;
    let head = &comment[..paren];
    let descriptor = comment[paren + 1..].to_owned();
    if let Some(quoted) = head.find("\"<") {
        // Constructor or class initializer: `Owner."<init>"` — the trailing dot separates the
        // owner from the quoted member name and does not belong to the owner.
        let owner = head[..quoted].trim_end_matches('.').to_owned();
        let name = if head.contains("<init>") {
            "<init>"
        } else {
            "<clinit>"
        };
        return Some((owner, name.to_owned(), descriptor));
    }
    // The class name is the internal form; the owner ends at the first `.` after the last
    // `/`, or at the first `.` for a default-package class.
    let split_at = head.rfind('/').map_or_else(
        || head.find('.'),
        |slash| head[slash..].find('.').map(|dot| slash + dot),
    )?;
    let owner = head[..split_at].to_owned();
    let name = head[split_at + 1..].to_owned();
    Some((owner, name, descriptor))
}

/// Assert that every member of the original class recompiles to the same ordered invoke
/// targets. Name and descriptor must be exactly equal at every position; the owner must be
/// equal, or aligned by resolution when one owner is the direct superclass of the other and
/// the subclass side declares no member of the same name and descriptor.
fn assert_call_targets_correspond(original: &ClassInvokes, recompiled: &ClassInvokes, class: &str) {
    let original_members: Vec<_> = original.members.keys().collect();
    assert_eq!(
        original_members.len(),
        recompiled.members.len(),
        "{class}: the recompiled class declares the same member set"
    );
    for (member, original_targets) in &original.members {
        let recompiled_targets = recompiled
            .members
            .get(member)
            .unwrap_or_else(|| panic!("{class}: the recompiled class keeps member {member:?}"));
        assert_eq!(
            original_targets.len(),
            recompiled_targets.len(),
            "{class} {member:?}: the recompiled body issues the same number of invokes"
        );
        for (position, (expected, actual)) in
            original_targets.iter().zip(recompiled_targets).enumerate()
        {
            assert_eq!(
                expected.kind, actual.kind,
                "{class} {member:?} invoke #{position}: the same call opcode kind"
            );
            assert_eq!(
                expected.name, actual.name,
                "{class} {member:?} invoke #{position}: the same selected member name"
            );
            assert_eq!(
                expected.descriptor, actual.descriptor,
                "{class} {member:?} invoke #{position}: the same selected member descriptor"
            );
            if expected.owner != actual.owner {
                let subclass_declares_none = (recompiled.superclass.as_deref()
                    == Some(expected.owner.as_str())
                    && !original.declares(&expected.name, &expected.descriptor))
                    || (original.superclass.as_deref() == Some(actual.owner.as_str())
                        && !recompiled.declares(&actual.name, &actual.descriptor));
                assert!(
                    subclass_declares_none,
                    "{class} {member:?} invoke #{position}: owner {:?} does not resolve to the \
                     same member as {:?}",
                    expected.owner, actual.owner
                );
            }
        }
    }
}

#[test]
fn engine_recompiles_the_family_with_the_same_call_targets() {
    let scratch = ScratchDirectory::new("family");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_SOURCE),
            ("StringHolder", STRING_HOLDER_SOURCE),
            ("StringList", STRING_LIST_SOURCE),
            ("Driver", FAMILY_DRIVER_SOURCE),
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
            ("StringList", compiled_class(&compiled, "StringList")),
        ],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the recovery budget");

    let holder_report = recover(&engine, &app, &platform, "Holder", &mut budget);
    println!("HOLDER_BEGIN\n{}\nHOLDER_END", holder_report.text);
    let string_holder_report = recover(&engine, &app, &platform, "StringHolder", &mut budget);
    println!(
        "STRING_HOLDER_BEGIN\n{}\nSTRING_HOLDER_END",
        string_holder_report.text
    );
    let string_list_report = recover(&engine, &app, &platform, "StringList", &mut budget);
    println!(
        "STRING_LIST_BEGIN\n{}\nSTRING_LIST_END",
        string_list_report.text
    );
    for (name, report) in [
        ("Holder", &holder_report),
        ("StringHolder", &string_holder_report),
        ("StringList", &string_list_report),
    ] {
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{name}: {:?}",
            report.execution
        );
        assert!(
            !report.text.contains("@bytecode"),
            "{name}: {}",
            report.text
        );
        for member in &report.methods {
            let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
                panic!(
                    "{name} contains an unrecovered member: {:?}",
                    member.outcome
                );
            };
            assert!(matches!(body.execution, ExecutionReport::Complete { .. }));
        }
    }

    // The declared call sites consume the substituted declarations. `relay` consumes the
    // substituted `get()` result and the substituted `put(java.lang.String)` formal through
    // the parameterized receiver cast; both compile back to the erasure of the selected
    // `put(T)`/`get()` declarations — the substitution alignment this test pins.
    let relay = method(&string_holder_report, b"relay");
    assert!(
        relay
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("public java.lang.String relay()")),
        "{}",
        relay.declaration.as_deref().unwrap_or_default()
    );
    let relay_text = projected_member_text(&string_holder_report, relay.item.index)
        .text
        .clone();
    assert!(
        relay_text.contains(
            "java.lang.String local1 = (java.lang.String) ((Holder<java.lang.String>) this).get();"
        ),
        "the local declaration consumes the substituted get() result: {relay_text}"
    );
    assert_eq!(
        relay_text
            .matches("((Holder<java.lang.String>) this).put(local1);")
            .count(),
        2,
        "both put call sites consume the substituted put(java.lang.String) formal: {relay_text}"
    );
    let drive = method(&string_holder_report, b"drive");
    let drive_text = projected_member_text(&string_holder_report, drive.item.index)
        .text
        .clone();
    assert!(
        drive_text.contains("((Holder<java.lang.String>) arg0).put(arg1);")
            && drive_text
                .contains("return (java.lang.String) ((Holder<java.lang.String>) arg0).get();"),
        "the static form consumes the substituted formals: {drive_text}"
    );
    assert_eq!(
        string_holder_report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        2,
        "relay and drive commit their declared call consumers together"
    );

    // The platform family consumes the substituted `add(E)`/`get(int)` declarations along the
    // real `ArrayList<String>` inheritance path, including the interface call on the
    // `List<String>` formal receiver.
    let list_relay = method(&string_list_report, b"relay");
    assert!(
        list_relay
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("relay(java.util.List<java.lang.String> arg1)")),
        "{}",
        list_relay.declaration.as_deref().unwrap_or_default()
    );
    let list_text = projected_member_text(&string_list_report, list_relay.item.index)
        .text
        .clone();
    assert!(
        list_text.contains(
            "java.lang.String local2 = (java.lang.String) ((java.util.ArrayList<java.lang.String>) this).get(0);"
        ),
        "the inherited get(int) consumer commits: {list_text}"
    );
    assert!(
        list_text.contains("((java.util.ArrayList<java.lang.String>) this).add(local2);"),
        "the inherited add(E) consumer commits: {list_text}"
    );
    assert!(
        list_text.contains("arg1.add(local2);"),
        "the interface add(E) consumer on the List<String> formal commits: {list_text}"
    );

    // Controlled recompile of the complete class set and the javap target comparison.
    let recovered_scratch = ScratchDirectory::new("family-recompiled");
    compile_sources(
        &[
            ("Holder", &holder_report.text),
            ("StringHolder", &string_holder_report.text),
            ("StringList", &string_list_report.text),
            ("Driver", FAMILY_DRIVER_SOURCE),
        ],
        &recovered_scratch.0,
    );
    for class in ["Holder", "StringHolder", "StringList"] {
        let original = parse_javap(&scratch.0, class);
        let recompiled = parse_javap(&recovered_scratch.0, class);
        println!("{class} ORIGINAL={original:#?}");
        println!("{class} RECOMPILED={recompiled:#?}");
        assert_call_targets_correspond(&original, &recompiled, class);
    }

    // The recompiled StringHolder relay sites are the substitution alignment the task names:
    // the recovered source consumes the substituted `put(java.lang.String)` formal, and both
    // the original and the recompiled classes emit `put(Ljava/lang/Object;)V` — the erasure
    // of the selected `put(T)` declaration, a stable Java 8 fact.
    let recompiled_relay = &recompiled_members(&recovered_scratch.0, "StringHolder", "relay");
    let put_sites = recompiled_relay
        .iter()
        .filter(|target| target.name == "put")
        .collect::<Vec<_>>();
    assert_eq!(put_sites.len(), 2, "relay keeps both put call sites");
    for site in &put_sites {
        assert_eq!(site.descriptor, "(Ljava/lang/Object;)V");
        assert_eq!(site.owner, "Holder");
    }

    // The interface call stays an interface call on `java/util/List` with the erased `E`.
    let recompiled_list_relay = &recompiled_members(&recovered_scratch.0, "StringList", "relay");
    let interface_sites = recompiled_list_relay
        .iter()
        .filter(|target| target.kind == "invokeinterface")
        .collect::<Vec<_>>();
    assert_eq!(
        interface_sites.len(),
        1,
        "relay keeps the List.add interface call"
    );
    assert_eq!(interface_sites[0].owner, "java/util/List");
    assert_eq!(interface_sites[0].name, "add");
    assert_eq!(interface_sites[0].descriptor, "(Ljava/lang/Object;)Z");

    // Controlled execution comparison: the original and the recompiled recovered sources
    // produce byte-identical driver output. The driver exercises the relay (get + two put
    // sites), drive (put + get), the inherited ArrayList get/add sites, and the List.add
    // interface site.
    let original_output = run_driver(&scratch.0);
    let recompiled_output = run_driver(&recovered_scratch.0);
    println!("ORIGINAL_OUTPUT={original_output:?}");
    println!("RECOMPILED_OUTPUT={recompiled_output:?}");
    assert_eq!(
        recompiled_output, original_output,
        "the recompiled recovered sources reproduce the original driver behavior byte for byte"
    );
}

#[test]
fn head_rollback_keeps_the_degraded_overload_bodies_compilable() {
    let scratch = ScratchDirectory::new("rollback");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_OVERLOAD_SOURCE),
            ("RollbackHolder", ROLLBACK_HOLDER_SOURCE),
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
                "RollbackHolder",
                compiled_class(&compiled, "RollbackHolder"),
            ),
        ],
        &mut open_budget,
    );
    let reduced_platform =
        platform_snapshot_without(&engine, b"java/util/List.class", &mut open_budget);
    let mut budget = task_budget(&[]).expect("the rollback recovery budget");
    let holder_report = recover(&engine, &app, &reduced_platform, "Holder", &mut budget);
    let report = recover(
        &engine,
        &app,
        &reduced_platform,
        "RollbackHolder",
        &mut budget,
    );
    println!("ROLLBACK_BEGIN\n{}\nROLLBACK_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The head itself projects (the parent definition is present and proves the arity), but
    // the method's declared types never bind, so the coherent fallback drops the parent
    // parameterization instead of publishing a header the degraded bodies cannot compile
    // against.
    let declaration = report
        .declaration
        .as_ref()
        .expect("the class declaration is retained");
    assert!(
        declaration
            .declaration
            .trim_end()
            .ends_with("public class RollbackHolder extends Holder"),
        "the head falls back to the raw parent: {}",
        declaration.declaration
    );
    assert!(!declaration.declaration.contains("Holder<"));
    assert!(
        declaration
            .generic_refusal
            .as_deref()
            .is_some_and(|refusal| refusal.contains("rolled back")),
        "the rollback records why the parameterized head is not published: {:?}",
        declaration.generic_refusal
    );
    assert!(
        !report.text.contains("Holder<java.lang.String>"),
        "no declared receiver spelling survives the rollback: {}",
        report.text
    );
    assert_eq!(
        report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        0,
        "the degraded bodies commit no declared consumer"
    );
    let relay_text = recovered_body(&report, b"relay").text.clone();
    assert!(
        relay_text.contains("this.put((java.lang.Object) local2);"),
        "the put(T)-target call degrades to the erased Object wrap: {relay_text}"
    );
    assert!(
        relay_text.contains("this.put(arg1);"),
        "the put(List)-target call keeps its List-typed argument: {relay_text}"
    );
    assert!(
        relay_text.contains("java.lang.String local2 = (java.lang.String) this.get();"),
        "the get consumer keeps its physical checkcast: {relay_text}"
    );

    // The rolled-back text compiles against the real overload-bearing Holder, and every
    // recompiled invoke stays the member the original class file carries: the Object-wrapped
    // argument selects the raw `put(T)` erasure and the List argument selects the overload.
    let recompiled_scratch = ScratchDirectory::new("rollback-recompiled");
    compile_sources(&[("Holder", &holder_report.text)], &recompiled_scratch.0);
    let (success, log) = try_compile_sources(
        &[("RollbackHolder", &report.text)],
        &recompiled_scratch.0,
        &[&recompiled_scratch.0],
    );
    assert!(
        success,
        "the rolled-back header keeps the degraded bodies compilable: {log}"
    );
    let original = parse_javap(&scratch.0, "RollbackHolder");
    let recompiled = parse_javap(&recompiled_scratch.0, "RollbackHolder");
    println!("ROLLBACK_ORIGINAL={original:#?}");
    println!("ROLLBACK_RECOMPILED={recompiled:#?}");
    assert_call_targets_correspond(&original, &recompiled, "RollbackHolder");
}

#[test]
fn hidden_more_specific_overload_refuses_the_declared_consumer() {
    let scratch = ScratchDirectory::new("hidden");
    let compiled = compile_sources(
        &[
            ("probe/Hidden", HIDDEN_HOLDER_SOURCE),
            ("HiddenCaller", HIDDEN_CALLER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[
            ("probe/Hidden", compiled_class(&compiled, "probe/Hidden")),
            ("HiddenCaller", compiled_class(&compiled, "HiddenCaller")),
        ],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the hidden recovery budget");
    let report = recover(&engine, &app, &platform, "HiddenCaller", &mut budget);
    println!("HIDDEN_BEGIN\n{}\nHIDDEN_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The hidden CharSequence sibling is strictly more specific than the resolved
    // put(Object) member for the proved String argument, so the strict winner proof cannot
    // pin the member and the declared consumer refuses.
    assert_eq!(
        report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        0,
        "the hidden-sibling call site commits no declared consumer"
    );
    let relay_text = recovered_body(&report, b"relay").text.clone();
    assert!(
        relay_text.contains("arg1.put((java.lang.Object) arg2);"),
        "the call keeps the erased Object-wrap spelling: {relay_text}"
    );

    // The erased spelling recompiles to the original invoke's own member: the physical
    // descriptor pins the target regardless of the sibling the source package cannot see.
    let recompiled_scratch = ScratchDirectory::new("hidden-recompiled");
    compile_sources(
        &[("probe/Hidden", &HIDDEN_HOLDER_SOURCE)],
        &recompiled_scratch.0,
    );
    let (success, log) = try_compile_sources(
        &[("HiddenCaller", &report.text)],
        &recompiled_scratch.0,
        &[&recompiled_scratch.0],
    );
    assert!(
        success,
        "the erased spelling compiles against the real Hidden class: {log}"
    );
    let original = parse_javap(&scratch.0, "HiddenCaller");
    let recompiled = parse_javap(&recompiled_scratch.0, "HiddenCaller");
    println!("HIDDEN_ORIGINAL={original:#?}");
    println!("HIDDEN_RECOMPILED={recompiled:#?}");
    assert_call_targets_correspond(&original, &recompiled, "HiddenCaller");
    let targets = recompiled_members(&recompiled_scratch.0, "HiddenCaller", "relay");
    assert_eq!(targets.len(), 1, "relay issues exactly one invoke");
    assert_eq!(targets[0].descriptor, "(Ljava/lang/Object;)V");
}

#[test]
fn incomparable_hidden_overload_refuses_the_ambiguous_target() {
    let scratch = ScratchDirectory::new("ambiguous");
    let compiled = compile_sources(
        &[
            ("probe/Ambiguous", AMBIGUOUS_HOLDER_SOURCE),
            ("AmbiguousCaller", AMBIGUOUS_CALLER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[
            (
                "probe/Ambiguous",
                compiled_class(&compiled, "probe/Ambiguous"),
            ),
            (
                "AmbiguousCaller",
                compiled_class(&compiled, "AmbiguousCaller"),
            ),
        ],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the ambiguous recovery budget");
    let report = recover(&engine, &app, &platform, "AmbiguousCaller", &mut budget);
    println!("AMBIGUOUS_BEGIN\n{}\nAMBIGUOUS_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // Both visible candidates strictly accept the proved String argument and neither is more
    // specific: the resolved member is one of two maximally specific overloads, which is the
    // ambiguity javac would have rejected in one source, so the declared consumer refuses.
    assert_eq!(
        report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        0,
        "the ambiguous-overload call site commits no declared consumer"
    );
    let relay_text = recovered_body(&report, b"relay").text.clone();
    assert!(
        relay_text.contains("arg1.put((java.lang.Comparable) arg2);"),
        "the call keeps the erased Comparable-wrap spelling: {relay_text}"
    );

    // The erased spelling recompiles to the original invoke's own member.
    let recompiled_scratch = ScratchDirectory::new("ambiguous-recompiled");
    compile_sources(
        &[("probe/Ambiguous", &AMBIGUOUS_HOLDER_SOURCE)],
        &recompiled_scratch.0,
    );
    let (success, log) = try_compile_sources(
        &[("AmbiguousCaller", &report.text)],
        &recompiled_scratch.0,
        &[&recompiled_scratch.0],
    );
    assert!(
        success,
        "the erased spelling compiles against the real Ambiguous class: {log}"
    );
    let original = parse_javap(&scratch.0, "AmbiguousCaller");
    let recompiled = parse_javap(&recompiled_scratch.0, "AmbiguousCaller");
    println!("AMBIGUOUS_ORIGINAL={original:#?}");
    println!("AMBIGUOUS_RECOMPILED={recompiled:#?}");
    assert_call_targets_correspond(&original, &recompiled, "AmbiguousCaller");
    let targets = recompiled_members(&recompiled_scratch.0, "AmbiguousCaller", "relay");
    assert_eq!(targets.len(), 1, "relay issues exactly one invoke");
    assert_eq!(targets[0].descriptor, "(Ljava/lang/Comparable;)V");
}

#[test]
fn same_class_overload_targets_commit_with_their_callers() {
    let scratch = ScratchDirectory::new("same-class-box");
    let compiled = compile_sources(
        &[
            ("SameClassOverloadBox", SAME_CLASS_BOX_SOURCE),
            ("Driver", SAME_CLASS_BOX_DRIVER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[(
            "SameClassOverloadBox",
            compiled_class(&compiled, "SameClassOverloadBox"),
        )],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the same-class box recovery budget");
    let report = recover(
        &engine,
        &app,
        &platform,
        "SameClassOverloadBox",
        &mut budget,
    );
    println!("BOX_BEGIN\n{}\nBOX_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The whole family commits: put(T) and put(List) keep their declared projections, the
    // same-class callers store/storeAll consume the selected members, and the `T` field and
    // get() commit beside them.
    let declaration = report
        .declaration
        .as_ref()
        .expect("the class declaration is staged");
    assert!(declaration.generic_refusal.is_none());
    assert!(
        declaration
            .declaration
            .contains("public class SameClassOverloadBox<T>"),
        "{}",
        declaration.declaration
    );
    let put_generic = method(&report, b"put");
    assert!(
        put_generic
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("public void put(T arg1)")),
        "the generic put(T) member keeps its declared projection: {:?}",
        put_generic.declaration
    );
    let value_field = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"value")
        .expect("the physical value field stays");
    assert!(
        value_field
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("protected T value")),
        "the T field keeps its declared projection: {:?}",
        value_field.declaration
    );
    let get_method = method(&report, b"get");
    assert!(
        get_method
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("public T get()")),
        "get() keeps its declared projection: {:?}",
        get_method.declaration
    );
    let store = method(&report, b"store");
    let store_text = projected_member_text(&report, store.item.index)
        .text
        .clone();
    assert!(
        store_text.contains("put(arg1);") && !store_text.contains("(java.lang.Object)"),
        "the same-class put(T)-target calls consume the declared consumer: {store_text}"
    );
    let store_all = method(&report, b"storeAll");
    let store_all_text = projected_member_text(&report, store_all.item.index)
        .text
        .clone();
    assert!(
        store_all_text.contains("put(arg1);") && !store_all_text.contains("(java.lang.Object)"),
        "the same-class put(List)-target call consumes the declared consumer: {store_all_text}"
    );

    // The complete family recompiles, keeps every invoke's member, and reproduces the
    // original driver behavior byte for byte.
    let recompiled_scratch = ScratchDirectory::new("same-class-box-recompiled");
    compile_sources(
        &[
            ("SameClassOverloadBox", &report.text),
            ("Driver", SAME_CLASS_BOX_DRIVER_SOURCE),
        ],
        &recompiled_scratch.0,
    );
    let original = parse_javap(&scratch.0, "SameClassOverloadBox");
    let recompiled = parse_javap(&recompiled_scratch.0, "SameClassOverloadBox");
    println!("BOX_ORIGINAL={original:#?}");
    println!("BOX_RECOMPILED={recompiled:#?}");
    assert_call_targets_correspond(&original, &recompiled, "SameClassOverloadBox");
    let store_targets = recompiled_members(&recompiled_scratch.0, "SameClassOverloadBox", "store");
    assert_eq!(
        store_targets
            .iter()
            .filter(|target| target.descriptor == "(Ljava/lang/Object;)V")
            .count(),
        2,
        "store keeps both put(T)-target invokes"
    );
    let store_all_targets =
        recompiled_members(&recompiled_scratch.0, "SameClassOverloadBox", "storeAll");
    assert_eq!(
        store_all_targets
            .iter()
            .filter(|target| target.descriptor == "(Ljava/util/List;)V")
            .count(),
        1,
        "storeAll keeps the put(List)-target invoke"
    );
    let original_output = run_driver(&scratch.0);
    let recompiled_output = run_driver(&recompiled_scratch.0);
    println!("ORIGINAL_OUTPUT={original_output:?}");
    println!("RECOMPILED_OUTPUT={recompiled_output:?}");
    assert_eq!(
        recompiled_output, original_output,
        "the recompiled recovered family reproduces the original driver behavior"
    );
}

fn recompiled_members(directory: &std::path::Path, class: &str, member: &str) -> Vec<InvokeTarget> {
    let parsed = parse_javap(directory, class);
    parsed
        .members
        .iter()
        .filter(|((name, _), _)| name == member)
        .flat_map(|(_, targets)| targets.iter().cloned())
        .collect()
}

#[test]
fn engine_keeps_the_selected_overload_member_in_the_recompiled_source() {
    let scratch = ScratchDirectory::new("overload");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_OVERLOAD_SOURCE),
            ("StringHolder", STRING_HOLDER_OVERLOAD_SOURCE),
            ("Driver", OVERLOAD_DRIVER_SOURCE),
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

    let holder_report = recover(&engine, &app, &platform, "Holder", &mut budget);
    println!(
        "OVERLOAD_HOLDER_BEGIN\n{}\nOVERLOAD_HOLDER_END",
        holder_report.text
    );
    let string_holder_report = recover(&engine, &app, &platform, "StringHolder", &mut budget);
    println!(
        "OVERLOAD_STRING_HOLDER_BEGIN\n{}\nOVERLOAD_STRING_HOLDER_END",
        string_holder_report.text
    );
    assert!(matches!(
        holder_report.execution,
        ExecutionReport::Complete { .. }
    ));

    // The overload-bearing Holder keeps its declared projections: the `T` field, the generic
    // `put(T)` body and the declared `get()` consumer all commit (there is no same-class put
    // caller to close), and the physical `put(java.util.List)` overload stays a member.
    let declaration = holder_report
        .declaration
        .as_ref()
        .expect("the container declaration is staged");
    assert!(declaration.generic_refusal.is_none());
    assert!(
        declaration.declaration.contains("public class Holder<T>"),
        "{}",
        declaration.declaration
    );
    let put_overload = method(&holder_report, b"put");
    assert_eq!(
        put_overload.item.descriptor.raw().0,
        b"(Ljava/lang/Object;)V"
    );
    assert!(
        put_overload
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("public void put(T arg1)")),
        "the generic put(T) member keeps its declared projection: {:?}",
        put_overload.declaration
    );
    let list_overload = holder_report
        .methods
        .iter()
        .find(|method| method.item.descriptor.raw().0 == b"(Ljava/util/List;)V")
        .expect("the physical put(java.util.List) overload stays in the member table");
    assert_eq!(list_overload.item.name.raw().0, b"put");

    // The subclass call site that selects the overload consumes the `List`-typed formal. The
    // strict winner predicate proves it: the proved `java.util.List` argument strictly converts
    // only to the substituted `put(java.util.List)` formal, so the overload target is the unique
    // phase-1 winner whose erasure is the invoke's own descriptor — the declared consumer
    // commits with the substituted receiver cast and keeps the List-typed argument.
    assert_eq!(
        string_holder_report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        1,
        "the admitted overload-target call site commits its declared consumer"
    );
    let relay_overload = method(&string_holder_report, b"relayOverload");
    let relay_overload_text =
        projected_member_text(&string_holder_report, relay_overload.item.index)
            .text
            .clone();
    assert!(
        relay_overload_text.contains("((Holder<java.lang.String>) this).put(arg1);"),
        "the admitted overload-target call consumes the substituted receiver: {relay_overload_text}"
    );
    assert!(
        !relay_overload_text.contains("(java.lang.Object)"),
        "the overload-target argument is not wrapped to Object: {relay_overload_text}"
    );

    // Controlled recompile: the recovered source must still select the SAME overload member
    // the original invoke carries — `put(Ljava/util/List;)V`. An Object-wrapped degradation
    // would recompile to `put(Ljava/lang/Object;)V` (the `put(T)` member) and fail here.
    let recovered_scratch = ScratchDirectory::new("overload-recompiled");
    compile_sources(
        &[
            ("Holder", &holder_report.text),
            ("StringHolder", &string_holder_report.text),
            ("Driver", OVERLOAD_DRIVER_SOURCE),
        ],
        &recovered_scratch.0,
    );
    for class in ["Holder", "StringHolder"] {
        let original = parse_javap(&scratch.0, class);
        let recompiled = parse_javap(&recovered_scratch.0, class);
        println!("{class} ORIGINAL={original:#?}");
        println!("{class} RECOMPILED={recompiled:#?}");
        assert_call_targets_correspond(&original, &recompiled, class);
    }
    let targets = recompiled_members(&recovered_scratch.0, "StringHolder", "relayOverload");
    assert_eq!(targets.len(), 1, "relayOverload issues exactly one invoke");
    assert_eq!(targets[0].kind, "invokevirtual");
    assert_eq!(targets[0].name, "put");
    assert_eq!(
        targets[0].descriptor, "(Ljava/util/List;)V",
        "the recovered source still selects the put(java.util.List) overload"
    );
    // The declared receiver cast `((Holder<java.lang.String>) this)` makes javac emit the
    // parent owner; the original's StringHolder owner selects the same resolved member
    // (JVMS 5.4.3.3 walks the superclass chain and the subclass declares no same-signature
    // member), which `assert_call_targets_correspond` above already verified member-wise.
    assert_eq!(targets[0].owner, "Holder");

    // The complete overload family compiles and behaves identically to the original.
    let original_output = run_driver(&scratch.0);
    let recompiled_output = run_driver(&recovered_scratch.0);
    println!("ORIGINAL_OUTPUT={original_output:?}");
    println!("RECOMPILED_OUTPUT={recompiled_output:?}");
    assert_eq!(
        recompiled_output, original_output,
        "the recompiled recovered overload family reproduces the original driver behavior"
    );
}

#[test]
fn engine_admits_the_overloaded_generic_target_through_the_strict_winner() {
    let scratch = ScratchDirectory::new("refused");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_OVERLOAD_SOURCE),
            ("StringHolder", STRING_HOLDER_REFUSED_SOURCE),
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

    let holder_report = recover(&engine, &app, &platform, "Holder", &mut budget);
    println!(
        "REFUSED_HOLDER_BEGIN\n{}\nREFUSED_HOLDER_END",
        holder_report.text
    );
    let string_holder_report = recover(&engine, &app, &platform, "StringHolder", &mut budget);
    println!(
        "REFUSED_STRING_HOLDER_BEGIN\n{}\nREFUSED_STRING_HOLDER_END",
        string_holder_report.text
    );
    assert!(matches!(
        string_holder_report.execution,
        ExecutionReport::Complete { .. }
    ));

    // The put(T)-target call sites under the coexisting overload are admitted: the proved
    // `java.lang.String` argument strictly converts to the substituted
    // `put(java.lang.String)` formal and to no other, so the declared consumers commit with
    // the substituted receiver cast and the projected `Holder<java.lang.String>` header stays.
    let declaration = string_holder_report
        .declaration
        .as_ref()
        .expect("the class header is staged");
    assert!(
        declaration
            .declaration
            .contains("public class StringHolder extends Holder<java.lang.String>"),
        "the parent Header still projects: {}",
        declaration.declaration
    );
    assert!(declaration.generic_refusal.is_none());
    assert_eq!(
        string_holder_report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        1,
        "the admitted put(T)-target call sites commit their declared consumer"
    );
    let relay = method(&string_holder_report, b"relay");
    let relay_text = projected_member_text(&string_holder_report, relay.item.index)
        .text
        .clone();
    assert_eq!(
        relay_text
            .matches("((Holder<java.lang.String>) this).put(local1);")
            .count(),
        2,
        "both put sites consume the substituted put(java.lang.String) formal: {relay_text}"
    );
    assert!(
        relay_text.contains(
            "java.lang.String local1 = (java.lang.String) ((Holder<java.lang.String>) this).get();",
        ),
        "the get consumer consumes the substituted get() result: {relay_text}"
    );
    assert!(
        !relay_text.contains("(java.lang.Object)"),
        "no argument is wrapped to Object: {relay_text}"
    );

    // The recovered source compiles as-is against the real overload-bearing Holder: the
    // strict winner proof admits exactly the member the original invokes carry, so no
    // degradation step exists to fail javac.
    let recovered_scratch = ScratchDirectory::new("refused-recompiled");
    compile_sources(
        &[
            ("Holder", &holder_report.text),
            ("StringHolder", &string_holder_report.text),
        ],
        &recovered_scratch.0,
    );

    // Every recompiled invoke stays the erasure of the selected declaration: the two relay
    // put sites keep `put(Ljava/lang/Object;)V` (the erasure of the selected `put(T)`
    // member), and the whole class keeps the original's target correspondence.
    for class in ["Holder", "StringHolder"] {
        let original = parse_javap(&scratch.0, class);
        let recompiled = parse_javap(&recovered_scratch.0, class);
        println!("{class} ORIGINAL={original:#?}");
        println!("{class} RECOMPILED={recompiled:#?}");
        assert_call_targets_correspond(&original, &recompiled, class);
    }
    let targets = recompiled_members(&recovered_scratch.0, "StringHolder", "relay");
    let put_sites = targets
        .iter()
        .filter(|target| target.name == "put")
        .collect::<Vec<_>>();
    assert_eq!(put_sites.len(), 2, "relay keeps both put call sites");
    for site in &put_sites {
        assert_eq!(site.kind, "invokevirtual");
        assert_eq!(site.descriptor, "(Ljava/lang/Object;)V");
        assert_eq!(site.owner, "Holder");
    }
}

// The coherent-rollback probe: the parameterized head can project (the parent definition is
// present), but the method's declared types never bind because the platform `List` header the
// formal needs is absent. Every call point of that method then only has its erased spelling,
// and the Object-wrapped put(T)-target spelling selects no overload of the projected
// `Holder<java.lang.String>` receiver — the head drops the parameterization so the degraded
// bodies and the header stay one compilable, target-faithful world.
const ROLLBACK_HOLDER_SOURCE: &str = r#"
public class RollbackHolder extends Holder<String> {
    public String relay(java.util.List view) {
        String local1 = this.get();
        this.put(local1);
        this.put(view);
        return local1;
    }
}
"#;

// The hidden more-specific sibling: the `put(java.lang.CharSequence)` overload is
// package-private in another package, so javac (in the caller's package) selects the public
// `put(java.lang.Object)` and the invoke carries `(Ljava/lang/Object;)V`. The recovery's
// closure scan still sees the hidden sibling, the proved `String` argument strictly converts
// to both formals, and the hidden one is strictly more specific — so the strict winner proof
// cannot pin the resolved member and the declared consumer refuses while the erased spelling
// keeps the original target.
const HIDDEN_HOLDER_SOURCE: &str = r#"
package probe;

public class Hidden {
    public int hits;
    void put(java.lang.CharSequence v) { this.hits = this.hits + 1; }
    public void put(java.lang.Object v) { this.hits = this.hits + 100; }
}
"#;

const HIDDEN_CALLER_SOURCE: &str = r#"
public class HiddenCaller {
    public int relay(probe.Hidden h, java.lang.String s) {
        h.put(s);
        return h.hits;
    }
}
"#;

// The incomparable hidden sibling: the package-private `put(java.io.Serializable)` overload
// and the public `put(java.lang.Comparable)` overload both strictly accept the proved
// `String` argument, and neither is more specific than the other — the resolved member is
// one of two maximally specific candidates the recovery can see, so the declared consumer
// refuses and the erased spelling re-selects the physical target.
const AMBIGUOUS_HOLDER_SOURCE: &str = r#"
package probe;

public class Ambiguous {
    public int hits;
    void put(java.io.Serializable v) { this.hits = this.hits + 1; }
    public void put(java.lang.Comparable v) { this.hits = this.hits + 100; }
}
"#;

const AMBIGUOUS_CALLER_SOURCE: &str = r#"
public class AmbiguousCaller {
    public int relay(probe.Ambiguous h, java.lang.String s) {
        h.put(s);
        return h.hits;
    }
}
"#;

// The same-class overload family (gap C): `put(T)` and `put(java.util.List)` coexist and the
// same-class callers select each one. The strict winner proof binds every same-class call
// inside the caller's own recovery, the physical-target dependency edges close the components,
// and put(T), put(List), the `T` field and get() all commit.
const SAME_CLASS_BOX_SOURCE: &str = r#"
public class SameClassOverloadBox<T> {
    protected T value;
    public int overloadHits;
    public void put(T v) { this.value = v; }
    public void put(java.util.List l) { this.overloadHits = this.overloadHits + 1; }
    public T get() { return this.value; }
    public void store(T v) { put(v); this.put(v); }
    public void storeAll(java.util.List l) { put(l); }
}
"#;

const SAME_CLASS_BOX_DRIVER_SOURCE: &str = r#"
public class Driver {
    public static void main(String[] args) {
        SameClassOverloadBox<String> box = new SameClassOverloadBox<String>();
        box.store("seed");
        System.out.println(box.get());
        box.storeAll(new java.util.ArrayList<String>());
        System.out.println(box.overloadHits);
    }
}
"#;

#[test]
fn missing_parent_header_degrades_to_the_marked_erasure_form() {
    let scratch = ScratchDirectory::new("orphan");
    let compiled = compile_sources(
        &[
            ("Holder", HOLDER_OVERLOAD_SOURCE),
            ("OrphanStringHolder", ORPHAN_STRING_HOLDER_SOURCE),
        ],
        &scratch.0,
    );
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    // Only the child is staged: the parent definition is missing from every domain.
    let app = application_snapshot(
        &engine,
        &[(
            "OrphanStringHolder",
            compiled_class(&compiled, "OrphanStringHolder"),
        )],
        &mut open_budget,
    );
    let platform = platform_snapshot(&engine, &mut open_budget);
    let mut budget = task_budget(&[]).expect("the orphan recovery budget");
    let report = recover(&engine, &app, &platform, "OrphanStringHolder", &mut budget);
    println!("ORPHAN_BEGIN\n{}\nORPHAN_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The class header stays raw with the precise refusal recorded, no declared consumer is
    // committed, and the erased bodies keep their physical call shapes.
    let declaration = report
        .declaration
        .as_ref()
        .expect("the physical class declaration is retained");
    assert!(declaration.generic_refusal.is_some());
    assert!(
        declaration
            .declaration
            .contains("public class OrphanStringHolder extends Holder"),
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
    assert_eq!(
        report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        0,
        "a missing parent Header commits no declared consumer"
    );
    assert!(
        !report.text.contains("Holder<java.lang.String>"),
        "no declared receiver spelling is fabricated: {}",
        report.text
    );
    let relay_text = recovered_body(&report, b"relay").text.clone();
    assert!(
        relay_text.contains("java.lang.String local2 = (java.lang.String) this.get();"),
        "the erased get keeps its physical checkcast: {relay_text}"
    );
    assert!(
        relay_text.contains("this.put((java.lang.Object) local2);"),
        "the put(T)-target call degrades to the erased Object wrap: {relay_text}"
    );
    assert!(
        relay_text.contains("this.put(arg1);"),
        "the put(List)-target call keeps its List-typed argument: {relay_text}"
    );

    // 缺证不过编译: without the dependency on the javac classpath the degraded text fails to
    // compile — the erased form is honest about the missing class instead of faking a
    // standalone reconstruction through invented casts.
    let empty_scratch = ScratchDirectory::new("orphan-no-dependency");
    let (success, log) = try_compile_sources(
        &[("OrphanStringHolder", &report.text)],
        &empty_scratch.0,
        &[],
    );
    println!("ORPHAN_NO_DEPENDENCY_LOG={log}");
    assert!(
        !success,
        "the degraded text must not compile without its missing parent class"
    );
    assert!(
        log.contains("Holder"),
        "javac names the missing Holder class: {log}"
    );

    // With the real dependency present the erasure form compiles, and its recompiled call
    // targets stay faithful to the original invokes: the erased formals re-select the same
    // members the physical descriptors carry (put(T) → `(Ljava/lang/Object;)V`, the overload
    // → `(Ljava/util/List;)V`), so the degraded text does not silently switch call targets.
    let recompiled_scratch = ScratchDirectory::new("orphan-recompiled");
    let (recompile_success, recompile_log) = try_compile_sources(
        &[("OrphanStringHolder", &report.text)],
        &recompiled_scratch.0,
        &[&scratch.0],
    );
    assert!(
        recompile_success,
        "the erasure form compiles against the real dependency: {recompile_log}"
    );
    let original = parse_javap(&scratch.0, "OrphanStringHolder");
    let degraded = parse_javap(&recompiled_scratch.0, "OrphanStringHolder");
    println!("ORPHAN_ORIGINAL={original:#?}");
    println!("ORPHAN_DEGRADED={degraded:#?}");
    assert_call_targets_correspond(&original, &degraded, "OrphanStringHolder");
}

#[test]
fn missing_platform_header_degrades_the_call_targets_honestly() {
    let scratch = ScratchDirectory::new("nolist");
    let compiled = compile_sources(&[("StringList", STRING_LIST_SOURCE)], &scratch.0);
    let engine = Engine::new();
    let mut open_budget = task_budget(&[]).expect("default open budget");
    let app = application_snapshot(
        &engine,
        &[("StringList", compiled_class(&compiled, "StringList"))],
        &mut open_budget,
    );
    let reduced_platform =
        platform_snapshot_without(&engine, b"java/util/List.class", &mut open_budget);
    let mut budget = task_budget(&[]).expect("the reduced platform recovery budget");
    let report = recover(&engine, &app, &reduced_platform, "StringList", &mut budget);
    println!("NOLIST_BEGIN\n{}\nNOLIST_END", report.text);
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The class header and the method's generic Signature both refuse with their precise
    // reasons; the erased body keeps every physical call shape.
    let declaration = report
        .declaration
        .as_ref()
        .expect("the physical class declaration is retained");
    assert!(declaration.generic_refusal.is_some());
    assert!(
        declaration
            .declaration
            .contains("public class StringList extends java.util.ArrayList"),
        "the platform parent degrades to the raw header: {}",
        declaration.declaration
    );
    assert!(report.text.contains(
        "// jarde: class Signature `Ljava/util/ArrayList<Ljava/lang/String;>;` not projected"
    ));
    assert!(report.text.contains(
        "// jarde: generic Signature projection refused for `relay(Ljava/util/List;)Ljava/lang/String;`"
    ));
    assert_eq!(
        report
            .text
            .matches("declared source types and physical consumers committed together")
            .count(),
        0,
        "a missing platform header commits no declared consumer"
    );
    let relay_text = recovered_body(&report, b"relay").text.clone();
    assert!(
        relay_text.contains("this.get(0);"),
        "the inherited get(int) call keeps its shape: {relay_text}"
    );
    assert_eq!(
        relay_text
            .matches("this.add((java.lang.Object) local2);")
            .count(),
        1,
        "the inherited add(E) call degrades to the erased Object wrap: {relay_text}"
    );
    assert!(
        relay_text.contains("arg1.add((java.lang.Object) local2);"),
        "the interface add(E) call degrades to the erased Object wrap: {relay_text}"
    );
    assert!(
        !report.text.contains("java.util.List<java.lang.String>"),
        "no declared List<String> spelling is fabricated: {}",
        report.text
    );

    // The degraded text compiles against the real JDK (the platform header jarde lost is
    // always present for javac), and its recompiled call targets stay faithful to the
    // original: the erased `add(E)`/`add(Object)` formals re-select the same members the
    // physical descriptors carry, so the erasure degradation does not switch call targets.
    let recompiled_scratch = ScratchDirectory::new("nolist-recompiled");
    let (success, log) =
        try_compile_sources(&[("StringList", &report.text)], &recompiled_scratch.0, &[]);
    assert!(success, "the degraded platform text compiles: {log}");
    let original = parse_javap(&scratch.0, "StringList");
    let degraded = parse_javap(&recompiled_scratch.0, "StringList");
    println!("NOLIST_ORIGINAL={original:#?}");
    println!("NOLIST_DEGRADED={degraded:#?}");
    assert_call_targets_correspond(&original, &degraded, "StringList");
}
