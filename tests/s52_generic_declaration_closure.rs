//! Public Engine acceptance for S5-6.2 (`tasks.md` 6.2 / design D7, D9, D14).
//!
//! `Engine::class_source_with_evidence` is the only recovery entry. A closed generic component —
//! class header, field, method, call and assignment — commits together. An independent declared
//! member stays committed when another component is refused. One unstaged class-variable field
//! rolls its own component back with nothing half-written, and an output budget one byte short
//! of the complete run publishes nothing of the class transaction, half or whole. Essential,
//! SourceMap and All publish the same class text bytes.
//!
//! The positive classes are recompiled with `javac --release 8` from `PATH` (`S52_JAVA_HOME`
//! selects another JDK; JDK 23 was used) on a classpath that does not contain the original
//! target class, then executed and compared. The member references the recovered body selects
//! keep the original names, descriptors, order and number of uses. One input renames the class,
//! the field and the methods, changes the constants and adds instructions before the assignment.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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

const GENERIC_PARENT: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-header-unclosed-r1/classes/flow/GenericParent.class"
);
const TYPE_TAG: &[u8] = include_bytes!(
    "../crates/jarde-java/tests/fixtures/s2b-header-unclosed-r1/classes/flow/TypeTag.class"
);

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

struct Morph {
    bin: &'static str,
    shelf: &'static str,
    label: &'static str,
    copy: &'static str,
    pick: &'static str,
    /// The two `pick` arguments; the second morph changes their values.
    left: &'static str,
    right: &'static str,
    /// Leading constant. The second morph uses another value and more preceding instructions.
    pad: i32,
    leads: usize,
}

const MORPHS: [Morph; 2] = [
    Morph {
        bin: "BinA",
        shelf: "ShelfA",
        label: "label",
        copy: "copy",
        pick: "pick",
        left: "left",
        right: "right",
        pad: 11,
        leads: 1,
    },
    Morph {
        bin: "CrateB",
        shelf: "RackB",
        label: "tag",
        copy: "transfer",
        pick: "choose",
        left: "west",
        right: "east",
        pad: 29,
        leads: 4,
    },
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-s52-{label}-{}-{nonce}-{}",
            std::process::id(),
            NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("a private directory is created");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `S52_JAVA_HOME` selects a JDK when the test is not already running on the intended one.
/// Otherwise `javac`, `java` and `javap` come from `PATH`.
fn java_bin(name: &str) -> PathBuf {
    match std::env::var_os("S52_JAVA_HOME") {
        Some(home) => PathBuf::from(home).join("bin").join(name),
        None => PathBuf::from(name),
    }
}

fn javac(args: &[String]) -> std::process::Output {
    Command::new(java_bin("javac"))
        .args(args)
        .output()
        .expect("javac runs")
}

fn java_out(classpath: &Path, class_name: &str) -> String {
    let run = Command::new(java_bin("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg(class_name)
        .output()
        .expect("java runs");
    assert!(
        run.status.success(),
        "{} failed\nstdout:\n{}\nstderr:\n{}",
        class_name,
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("stdout is text")
}

fn javap_class(classpath: &Path, binary_name: &str) -> String {
    let listed = Command::new(java_bin("javap"))
        .args(["-p", "-c", "-classpath"])
        .arg(classpath)
        .arg(binary_name)
        .output()
        .expect("javap runs");
    assert!(
        listed.status.success(),
        "javap {} failed: {}",
        binary_name,
        String::from_utf8_lossy(&listed.stderr)
    );
    String::from_utf8(listed.stdout).expect("javap output is text")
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
                .expect("a jar entry starts");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(bytes).expect("class bytes are written");
            let (_, descriptor) = writer.finish().expect("the entry closes");
            entry.finish(descriptor).expect("the record finishes");
        }
        archive.finish().expect("the jar closes");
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

fn evidence_modes() -> [RecoveryEvidenceRequest; 3] {
    [
        RecoveryEvidenceRequest::essential(),
        RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        RecoveryEvidenceRequest::all(),
    ]
}

fn recover(
    app: &ArtifactSnapshot,
    platform: &ArtifactSnapshot,
    class_name: &str,
    evidence: &RecoveryEvidenceRequest,
    budget: &mut Budget,
) -> ClassSourceReport {
    match Engine::new()
        .class_source_with_evidence(
            &[app.clone(), platform.clone()],
            &class_request(app, platform, class_name),
            evidence,
            budget,
        )
        .expect("the class-source request is valid")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("{class_name} resolves uniquely, got {other:?}"),
    }
}

/// Writes each `(path, text)` under `dir` and answers the files in the same order.
fn write_sources(dir: &Path, sources: &[(String, String)]) -> Vec<PathBuf> {
    sources
        .iter()
        .map(|(name, source)| {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("source directories exist");
            }
            std::fs::write(&path, source).expect("a source file is written");
            path
        })
        .collect()
}

/// One `javac --release 8 -g:none` run. `classpath` is the only class path besides the
/// output directory, so a run that must not see the original target class states its own.
fn compile_release8(sources: &[PathBuf], output: &Path, classpath: Option<&Path>) {
    let mut args = vec![
        "--release".to_owned(),
        "8".to_owned(),
        "-g:none".to_owned(),
        "-Xlint:-options".to_owned(),
        "-d".to_owned(),
        output.display().to_string(),
    ];
    if let Some(classpath) = classpath {
        args.push("-classpath".to_owned());
        args.push(classpath.display().to_string());
    }
    args.extend(sources.iter().map(|path| path.display().to_string()));
    let compiled = javac(&args);
    assert!(
        compiled.status.success(),
        "javac failed for {sources:?}\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
}

fn compile_sources(label: &str, sources: &[(String, String)]) -> TempDir {
    let dir = TempDir::new(label);
    let files = write_sources(dir.path(), sources);
    compile_release8(&files, dir.path(), None);
    dir
}

fn class_bytes(root: &Path, internal: &str) -> Vec<u8> {
    std::fs::read(root.join(format!("{internal}.class"))).expect("the class file exists")
}

fn bin_source(morph: &Morph) -> String {
    format!(
        "package flow;\n\
         public class {bin}<T> {{\n\
             public T held;\n\
             public T readHeld() {{ return held; }}\n\
             public void store(T value) {{ held = value; }}\n\
             public {bin}() {{}}\n\
         }}\n",
        bin = morph.bin
    )
}

fn lead_block(morph: &Morph) -> String {
    let mut block = String::new();
    for index in 0..morph.leads {
        block.push_str(&format!(
            "        int lead{index} = {pad} + {index};\n",
            pad = morph.pad
        ));
    }
    block.push_str("        if (lead0 < 0) {\n            return null;\n        }\n");
    block
}

fn shelf_source(morph: &Morph) -> String {
    format!(
        "package flow;\n\
         public class {shelf}<T> extends {bin}<T> {{\n\
             public T {label};\n\
             public java.util.List<T> extras;\n\
             public T {copy}(T value) {{\n\
         {leads}\
                 {label} = value;\n\
                 store({label});\n\
                 return readHeld();\n\
             }}\n\
             public static <U> U {pick}(U left, U right, boolean flag) {{ return flag ? left : right; }}\n\
             public {shelf}() {{ super(); }}\n\
         }}\n",
        shelf = morph.shelf,
        bin = morph.bin,
        label = morph.label,
        copy = morph.copy,
        pick = morph.pick,
        leads = lead_block(morph)
    )
}

fn driver_source(morph: &Morph) -> String {
    format!(
        "package flow;\n\
         public class Driver {{\n\
             public static void main(String[] args) {{\n\
                 {shelf}<String> shelf = new {shelf}<String>();\n\
                 String value = \"v{pad}\";\n\
                 String got = shelf.{copy}(value);\n\
                 if (!value.equals(got)) throw new AssertionError(\"return\");\n\
                 if (!value.equals(shelf.{label})) throw new AssertionError(\"label\");\n\
                 if (!value.equals(shelf.readHeld())) throw new AssertionError(\"held\");\n\
                 if (!\"{left}\".equals({shelf}.<String>{pick}(\"{left}\", \"{right}\", true))) {{\n\
                     throw new AssertionError(\"{pick} true\");\n\
                 }}\n\
                 System.out.print(value);\n\
                 System.out.print('\\n');\n\
                 System.out.print({shelf}.<String>{pick}(\"{left}\", \"{right}\", false));\n\
                 System.out.print('\\n');\n\
             }}\n\
         }}\n",
        shelf = morph.shelf,
        label = morph.label,
        copy = morph.copy,
        pick = morph.pick,
        left = morph.left,
        right = morph.right,
        pad = morph.pad
    )
}

/// `javap -c` writes one `// Kind [owner.]name:descriptor` comment per member reference, in
/// instruction order and once per use. The owner is omitted exactly when it is the
/// disassembled class itself; a same-package class still states it.
fn member_references(javap_text: &str, method: &str) -> Vec<String> {
    let is_member_header =
        |line: &str| line.starts_with("  ") && !line.starts_with("    ") && !line.trim().is_empty();
    let header = format!("{method}(");
    let mut lines = javap_text.lines();
    assert!(
        lines.by_ref().any(|line| {
            is_member_header(line)
                && line.trim().ends_with(';')
                && line
                    .trim()
                    .rsplit(' ')
                    .next()
                    .is_some_and(|last| last.starts_with(&header))
        }),
        "javap has no {method} declaration:\n{javap_text}"
    );
    let mut saw_code = false;
    let mut references = Vec::new();
    for line in lines {
        if is_member_header(line) {
            break;
        }
        saw_code |= line.trim() == "Code:";
        let Some((_, reference)) = line.trim().split_once("// ") else {
            continue;
        };
        if reference.starts_with("Method ")
            || reference.starts_with("InterfaceMethod ")
            || reference.starts_with("Field ")
        {
            references.push(reference.to_owned());
        }
    }
    assert!(
        saw_code && !references.is_empty(),
        "javap shows no code with member references for {method}:\n{javap_text}"
    );
    references
}

/// The `name:descriptor` of one `member_references` entry, without kind and owner.
fn name_and_descriptor(reference: &str) -> &str {
    let (_, body) = reference
        .split_once(' ')
        .expect("a kind precedes the reference");
    body.rsplit('.').next().unwrap_or(body)
}

/// `limit`, `consumed` and `requested` of the output-budget diagnostic's own message.
fn output_stop(diagnostic: &Diagnostic) -> Option<(u64, u64, u64)> {
    let number = |key: &str| {
        diagnostic
            .message
            .split(&format!("{key}="))
            .nth(1)?
            .split(|character: char| !character.is_ascii_digit())
            .next()
            .and_then(|digits| digits.parse().ok())
    };
    Some((number("limit")?, number("consumed")?, number("requested")?))
}

fn sole_opcode_bci(class_bytes: &[u8], method: &str, descriptor: &str, opcode: u8) -> u32 {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("inspection budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(class_bytes.to_vec()), &mut budget)
        .expect("the class opens");
    let inspected = engine
        .inspect_header(
            &snapshot,
            ClassTarget::Root,
            &mut budget,
            InspectionMode::Strict,
        )
        .expect("the header is readable");
    let method = inspected
        .inspection
        .header
        .methods
        .iter()
        .find(|candidate| {
            candidate.name.raw().0 == method.as_bytes()
                && candidate.descriptor.raw().0 == descriptor.as_bytes()
        })
        .expect("the physical method exists");
    let code = jarde_reader::classfile::method_code_facts(class_bytes, method, &mut budget)
        .expect("the method code is readable");
    let matches = code
        .instructions
        .iter()
        .filter(|instruction| instruction.opcode == opcode)
        .map(|instruction| instruction.bci)
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1, "one opcode {opcode:#x} is expected");
    matches[0]
}

fn open_pair(app_bytes: Vec<u8>) -> (ArtifactSnapshot, ArtifactSnapshot) {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("open budget");
    let app = engine
        .open(ArtifactInput::bytes(app_bytes), &mut budget)
        .expect("the application jar opens");
    let platform = engine
        .open(ArtifactInput::bytes(jar(PLATFORM_CLASSES)), &mut budget)
        .expect("the pinned platform jar opens");
    (app, platform)
}

fn projects_list_of_string(declaration: Option<&str>) -> bool {
    declaration.is_some_and(|text| text.contains("java.util.List<java.lang.String>"))
}

/// The marker the declared channel writes on a member whose body it replays.
const DECLARED_BODY: &str = "declared source types and physical consumers committed together";
/// The marker the declared channel writes on a field it commits with its consumers.
const DECLARED_FIELD: &str = "declared field type and physical consumers committed together";

fn assert_closed_shelf(report: &ClassSourceReport, morph: &Morph) {
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "{:?}\n{}",
        report.execution,
        report.text
    );
    let header = format!("extends flow.{}<T>", morph.bin);
    assert!(
        report.text.contains(&header),
        "the class header was not committed:\n{}",
        report.text
    );
    let label = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == morph.label.as_bytes())
        .expect("the label field remains");
    assert!(label.generic_signature_projected, "{label:?}");
    assert!(
        label
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains(&format!("T {}", morph.label))),
        "{:?}",
        label.declaration
    );
    let extras = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"extras")
        .expect("the extras field remains");
    assert!(extras.generic_signature_projected, "{extras:?}");
    assert!(
        extras
            .declaration
            .as_deref()
            .is_some_and(|text| text.contains("java.util.List<T>")),
        "{:?}",
        extras.declaration
    );
    let copy = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == morph.copy.as_bytes())
        .expect("the copy method remains");
    assert_eq!(
        copy.item.identity.descriptor.0,
        b"(Ljava/lang/Object;)Ljava/lang/Object;"
    );
    // The declared transaction names a formal by its physical slot, not by the erased spelling.
    assert_eq!(
        copy.declaration.as_deref(),
        Some(format!("public T {}(T arg1)", morph.copy).as_str()),
        "the connected method did not commit its class-variable declaration: {:?}",
        copy.markers
    );
    assert!(
        copy.markers
            .iter()
            .any(|marker| marker.contains(DECLARED_BODY)),
        "the connected body was not committed by the declared transaction: {:?}",
        copy.markers
    );
    assert!(
        report.text.contains(&format!("{} = ", morph.label))
            && report.text.contains("store(")
            && report.text.contains("readHeld("),
        "the assignment and both calls were not committed together:\n{}",
        report.text
    );
    assert_independent_member(report, morph);
}

/// A method-local variable is its own component: the same class-level transaction commits it,
/// spelled with the bound its Signature erasure states.
fn assert_independent_member(report: &ClassSourceReport, morph: &Morph) {
    let pick = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == morph.pick.as_bytes())
        .expect("the independent static method remains");
    assert_eq!(
        pick.item.identity.descriptor.0,
        b"(Ljava/lang/Object;Ljava/lang/Object;Z)Ljava/lang/Object;"
    );
    assert_eq!(
        pick.declaration.as_deref(),
        Some(
            format!(
                "public static <U extends java.lang.Object> U {}(U arg0, U arg1, boolean arg2)",
                morph.pick
            )
            .as_str()
        ),
        "the independent method lost its own type parameter: {:?}",
        pick.markers
    );
    assert!(
        pick.markers
            .iter()
            .any(|marker| marker.contains(DECLARED_BODY)),
        "the independent method carries no commit marker: {:?}",
        pick.markers
    );
}

fn connected_copy<'a>(report: &'a ClassSourceReport, morph: &Morph) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| {
            method.item.name.raw().0 == morph.copy.as_bytes()
                && method.item.identity.descriptor.0 == b"(Ljava/lang/Object;)Ljava/lang/Object;"
        })
        .unwrap_or_else(|| panic!("the physical copy method disappeared: {:?}", report.methods))
}

/// The report of the run stopped one output byte below the complete one. The stop is the class
/// transaction's own publication, which carries both components: nothing is half-written, the
/// physical field and method records remain, and no member carries a commit marker.
fn assert_no_partial_connected(report: &ClassSourceReport, morph: &Morph) {
    let text = &report.text;
    assert!(
        !text.contains(&format!("extends flow.{}<T>", morph.bin)),
        "a tight budget kept the parameterized header\n{text}"
    );
    assert!(
        !text.contains("java.util.List<T>"),
        "a tight budget kept a field of the connected component\n{text}"
    );
    for (name, erased) in [
        (
            morph.label,
            format!("public java.lang.Object {}", morph.label),
        ),
        ("extras", "public java.util.List extras".to_owned()),
    ] {
        let field = report
            .fields
            .iter()
            .find(|field| field.item.name.raw().0 == name.as_bytes())
            .unwrap_or_else(|| {
                panic!("the physical field {name} disappeared: {:?}", report.fields)
            });
        assert_eq!(field.declaration.as_deref(), Some(erased.as_str()));
        assert!(
            !field.generic_signature_projected
                && !field
                    .markers
                    .iter()
                    .any(|marker| marker.contains(DECLARED_FIELD)),
            "a tight budget published part of the field {name}: {field:?}\n{text}"
        );
    }
    let copy = connected_copy(report, morph);
    assert_eq!(
        copy.declaration.as_deref(),
        Some(
            format!(
                "public java.lang.Object {}(java.lang.Object arg1)",
                morph.copy
            )
            .as_str()
        ),
        "a tight budget published a class-variable method declaration"
    );
    assert!(
        !copy
            .markers
            .iter()
            .any(|marker| marker.contains(DECLARED_BODY)),
        "a tight budget published a declared body transaction: {:?}",
        copy.markers
    );
    assert!(
        report
            .projection_inputs
            .member_texts
            .iter()
            .all(|projected| projected.member != copy.item.index),
        "the stopped body is still a staged projection input: {:?}",
        report.projection_inputs.member_texts
    );
    // The stop is the transaction's own publication, which carries both components: the
    // independent member is erased with its commit marker absent, never published alone.
    let pick = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == morph.pick.as_bytes())
        .expect("the independent static method remains");
    assert_eq!(
        pick.declaration.as_deref(),
        Some(
            format!(
                "public static java.lang.Object {}(java.lang.Object arg0, java.lang.Object arg1, boolean arg2)",
                morph.pick
            )
            .as_str()
        ),
        "a tight budget published the independent method's type parameter"
    );
    assert!(
        report
            .methods
            .iter()
            .all(|method| !method.text.contains(DECLARED_BODY)),
        "a tight budget published a declared body transaction"
    );
}

#[test]
fn closed_component_recompiles_runs_and_keeps_selected_descriptors() {
    let mut assignment_bcis = Vec::new();
    for morph in &MORPHS {
        let sources = [
            (format!("flow/{}.java", morph.bin), bin_source(morph)),
            (format!("flow/{}.java", morph.shelf), shelf_source(morph)),
            ("flow/Driver.java".to_owned(), driver_source(morph)),
        ];
        let compiled = compile_sources(morph.shelf, &sources);
        let shelf_internal = format!("flow/{}", morph.shelf);
        let shelf_bytes = class_bytes(compiled.path(), &shelf_internal);
        let bin_bytes = class_bytes(compiled.path(), &format!("flow/{}", morph.bin));
        assignment_bcis.push(sole_opcode_bci(
            &shelf_bytes,
            morph.copy,
            "(Ljava/lang/Object;)Ljava/lang/Object;",
            0xb5,
        ));
        let original_stdout = java_out(compiled.path(), "flow.Driver");
        let (app, platform) = open_pair(jar(&[
            (
                format!("{shelf_internal}.class").as_bytes(),
                shelf_bytes.as_slice(),
            ),
            (
                format!("flow/{}.class", morph.bin).as_bytes(),
                bin_bytes.as_slice(),
            ),
        ]));
        let mut texts = Vec::new();
        for evidence in evidence_modes() {
            let report = recover(
                &app,
                &platform,
                &shelf_internal,
                &evidence,
                &mut task_budget(&[]).expect("recovery budget"),
            );
            assert_closed_shelf(&report, morph);
            texts.push(report.text);
        }
        assert_eq!(texts[0].as_bytes(), texts[1].as_bytes());
        assert_eq!(texts[1].as_bytes(), texts[2].as_bytes());

        // Only the recovered target is replaced. The support class and the driver come from
        // their original sources, and the original class directory is on no class path here.
        let recovered_dir = TempDir::new(&format!("{}-recovered", morph.shelf));
        let recovered_sources = [
            (format!("flow/{}.java", morph.shelf), texts[0].clone()),
            (format!("flow/{}.java", morph.bin), bin_source(morph)),
            ("flow/Driver.java".to_owned(), driver_source(morph)),
        ];
        let files = write_sources(recovered_dir.path(), &recovered_sources);
        compile_release8(&files, recovered_dir.path(), None);
        assert!(
            recovered_dir
                .path()
                .join(format!("flow/{}.class", morph.shelf))
                .is_file(),
            "recovered {} was not written into the isolated classpath",
            morph.shelf
        );
        let recovered_stdout = java_out(recovered_dir.path(), "flow.Driver");
        assert_eq!(original_stdout, recovered_stdout);

        let original_refs = member_references(
            &javap_class(compiled.path(), &format!("flow.{}", morph.shelf)),
            morph.copy,
        );
        let recovered_refs = member_references(
            &javap_class(recovered_dir.path(), &format!("flow.{}", morph.shelf)),
            morph.copy,
        );
        // javap omits the owner when it is the disassembled class. The recovered body keeps
        // that symbolic owner, so its ordered references are the original evidence, not a
        // rewrite onto the declaring parent.
        let field = format!("Field {}:Ljava/lang/Object;", morph.label);
        let parent_method = |name: &str| format!("Method flow/{}.{name}:(", morph.bin);
        assert!(
            !original_refs.iter().any(|reference| {
                reference.contains(&parent_method("store"))
                    || reference.contains(&parent_method("readHeld"))
            }),
            "the original javap evidence omits the self owner: {original_refs:?}"
        );
        assert_eq!(
            original_refs,
            [
                field.clone(),
                field,
                "Method store:(Ljava/lang/Object;)V".to_owned(),
                "Method readHeld:()Ljava/lang/Object;".to_owned(),
            ],
            "the original assignment, its reload and both calls select other members"
        );
        assert_eq!(
            recovered_refs, original_refs,
            "the recovered class selects another owner, name or descriptor:\n{}",
            texts[0]
        );
        let selected = |references: &[String]| {
            references
                .iter()
                .map(|reference| name_and_descriptor(reference).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            selected(&original_refs),
            selected(&recovered_refs),
            "the two spellings do not select the same physical members"
        );
    }
    assert_ne!(
        assignment_bcis[0], assignment_bcis[1],
        "the combined leading-statement morph did not move the assignment"
    );
}

#[test]
fn unstaged_class_variable_field_rolls_back_only_its_component() {
    // `blocked` is a class-variable field with a TYPE_USE annotation, so
    // `stage_declared_class_types` skips it while `class_scope_field_dependencies` still names
    // it. The header component must stay erased. `labels` / `read` do not use T and already
    // close on their own; `project_declared_method_bodies` (facade.rs, the return before the
    // staged install) must not drop them with the header.
    let frozen = TempDir::new("frozen-parent");
    std::fs::create_dir_all(frozen.path().join("flow")).unwrap();
    std::fs::write(
        frozen.path().join("flow/GenericParent.class"),
        GENERIC_PARENT,
    )
    .unwrap();
    std::fs::write(frozen.path().join("flow/TypeTag.class"), TYPE_TAG).unwrap();
    let split = "\
package flow;
public class Split<T> extends GenericParent<T> {
    public java.util.List<String> labels;
    public @TypeTag T blocked;
    public java.util.List<String> read() { return labels; }
    public Split() { super(); }
}
";
    let whole = "\
package flow;
public class Whole<T> extends GenericParent<T> {
    public java.util.List<String> labels;
    public java.util.List<String> read() { return labels; }
    public T echo(T value) { return value; }
    public Whole() { super(); }
}
";
    let sources = [
        ("flow/Split.java".to_owned(), split.to_owned()),
        ("flow/Whole.java".to_owned(), whole.to_owned()),
    ];
    let sources_dir = TempDir::new("split-sources");
    let files = write_sources(sources_dir.path(), &sources);
    let compiled = TempDir::new("split-classes");
    // The pinned `GenericParent`/`TypeTag` classes are the only class path: the same ones
    // the application jar below carries.
    compile_release8(&files, compiled.path(), Some(frozen.path()));
    let (app, platform) = open_pair(jar(&[
        (
            b"flow/Split.class",
            &class_bytes(compiled.path(), "flow/Split"),
        ),
        (
            b"flow/Whole.class",
            &class_bytes(compiled.path(), "flow/Whole"),
        ),
        (b"flow/GenericParent.class", GENERIC_PARENT),
        (b"flow/TypeTag.class", TYPE_TAG),
    ]));

    let whole_report = recover(
        &app,
        &platform,
        "flow/Whole",
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(
        matches!(whole_report.execution, ExecutionReport::Complete { .. }),
        "{:?}\n{}",
        whole_report.execution,
        whole_report.text
    );
    assert!(
        whole_report.text.contains("extends flow.GenericParent<T>"),
        "the control header did not commit, so Split would not be discriminative:\n{}",
        whole_report.text
    );
    let whole_labels = whole_report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"labels")
        .expect("labels remains");
    assert!(
        whole_labels.generic_signature_projected
            && projects_list_of_string(whole_labels.declaration.as_deref()),
        "the independent field does not commit even without the blocking field: {whole_labels:?}\n{}",
        whole_report.text
    );
    let whole_read = whole_report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"read")
        .expect("the control reader remains");
    assert!(
        projects_list_of_string(whole_read.declaration.as_deref()),
        "the control reader is not provable, so Split cannot distinguish an independent getter:\n{:?}\n{}",
        whole_read.declaration,
        whole_report.text
    );

    let mut split_texts = Vec::new();
    for evidence in evidence_modes() {
        let report = recover(
            &app,
            &platform,
            "flow/Split",
            &evidence,
            &mut task_budget(&[]).unwrap(),
        );
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{:?}\n{}",
            report.execution,
            report.text
        );
        assert!(
            report
                .text
                .contains("class Split extends flow.GenericParent"),
            "the refused header component changed shape:\n{}",
            report.text
        );
        assert!(
            !report.text.contains("GenericParent<T>"),
            "the unstaged class-variable field still published the header:\n{}",
            report.text
        );
        assert!(
            !report.text.contains("T blocked"),
            "the unstaged field was published:\n{}",
            report.text
        );
        let labels = report
            .fields
            .iter()
            .find(|field| field.item.name.raw().0 == b"labels")
            .expect("the independent field remains physically");
        assert!(
            labels.generic_signature_projected,
            "header refusal dropped the independent labels field\n{labels:?}\n{}",
            report.text
        );
        assert!(
            projects_list_of_string(labels.declaration.as_deref()),
            "{:?}\n{}",
            labels.declaration,
            report.text
        );
        let read = report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == b"read")
            .expect("read remains");
        assert_eq!(read.item.identity.descriptor.0, b"()Ljava/util/List;");
        assert!(
            projects_list_of_string(read.declaration.as_deref()),
            "header refusal dropped the independent reader: {:?}\n{}",
            read.declaration,
            report.text
        );
        split_texts.push(report.text);
    }
    assert_eq!(split_texts[0].as_bytes(), split_texts[1].as_bytes());
    assert_eq!(split_texts[1].as_bytes(), split_texts[2].as_bytes());
}

#[test]
fn tight_output_budget_publishes_no_partial_connected_component() {
    let morph = &MORPHS[0];
    let sources = [
        (format!("flow/{}.java", morph.bin), bin_source(morph)),
        (format!("flow/{}.java", morph.shelf), shelf_source(morph)),
    ];
    let compiled = compile_sources("budget", &sources);
    let shelf_internal = format!("flow/{}", morph.shelf);
    let (app, platform) = open_pair(jar(&[
        (
            format!("{shelf_internal}.class").as_bytes(),
            class_bytes(compiled.path(), &shelf_internal).as_slice(),
        ),
        (
            format!("flow/{}.class", morph.bin).as_bytes(),
            class_bytes(compiled.path(), &format!("flow/{}", morph.bin)).as_slice(),
        ),
    ]));
    let committed = recover(
        &app,
        &platform,
        &shelf_internal,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert_closed_shelf(&committed, morph);
    let output = committed.usage.output_bytes;
    assert!(output > 1);

    // The one-byte boundary: exactly the complete run's output is enough and changes nothing;
    // one byte less stops the request on the output dimension.
    let mut exact = task_budget(&[]).unwrap().limits().clone();
    exact.output_bytes = output;
    let boundary = recover(
        &app,
        &platform,
        &shelf_internal,
        &RecoveryEvidenceRequest::essential(),
        &mut Budget::new(exact.clone()),
    );
    assert!(matches!(
        boundary.execution,
        ExecutionReport::Complete { .. }
    ));
    assert_eq!(boundary.text.as_bytes(), committed.text.as_bytes());

    exact.output_bytes = output - 1;
    let stopped = recover(
        &app,
        &platform,
        &shelf_internal,
        &RecoveryEvidenceRequest::essential(),
        &mut Budget::new(exact),
    );
    println!(
        "S52_STOPPED execution={:?} usage={:?} diagnostics={:#?}",
        stopped.execution, stopped.usage, stopped.diagnostics
    );
    assert!(
        matches!(
            stopped.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes
                },
                ..
            } | ExecutionReport::Failed {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes
                },
                ..
            }
        ),
        "{:?}",
        stopped.execution
    );
    // Output is charged per written block, so the stop does not use the dimension up: it
    // refuses the first block that no longer fits.
    assert!(
        stopped.usage.output_bytes < output,
        "the stopped run did not refuse output the complete run published"
    );
    let stop = stopped
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "budget_exceeded_output_bytes")
        .unwrap_or_else(|| {
            panic!(
                "the class diagnostics do not state the output stop: {:#?}",
                stopped.diagnostics
            )
        });
    // The refused block is the complete run's last output: one more byte admits it, and the
    // run then ends exactly on the complete output. The stop lands on the class transaction's
    // own publication, not before a candidate was reached.
    let (limit, consumed, requested) =
        output_stop(stop).unwrap_or_else(|| panic!("the stop states its counts: {}", stop.message));
    assert_eq!(
        (limit, consumed + requested),
        (output - 1, output),
        "the stop is not one byte below the complete output: {}",
        stop.message
    );
    assert_no_partial_connected(&stopped, morph);
}
