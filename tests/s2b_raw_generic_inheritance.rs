//! S2b (`tasks.md` 3.4): the raw supertype barrier, through the public `Engine`.
//!
//! `Engine::class_source_with_evidence` is the only recovery entry. A class that extends a
//! generic class raw inherits the generic ancestry behind that raw edge erased. The member the
//! raw supertype inherits from a generic ancestor is typed by its erasure, also when the
//! ancestor's argument is a constant of the declaration (`Holder<String>`), and also when a
//! non-generic class sits between the raw edge and that ancestor. `javac --release 8` states the
//! same fact independently: the cast-less spelling does not compile in the raw leaf, so the
//! original source carries the explicit cast the bytecode keeps.
//!
//! The recovered leaf must not restore an argument at the member read through the implicit raw
//! receiver. Spelling that receiver as `((Holder<String>) this)` still compiles, because that
//! is an unchecked conversion, and runs identically, so the recompiled class alone cannot tell
//! the two apart: the text is checked first, and the unmodified class is then recompiled and
//! compared as a whole.
//!
//! One control keeps the barrier's exact width: a separate receiver rooted at the non-generic
//! middle keeps its own typed members and its separately defined generic supertype.
//!
//! Every recompilation is `javac --release 8` from `PATH` (`S2B_RAW_JAVA_HOME` selects another
//! JDK; JDK 23 was used) on a class path holding only the original support classes and driver,
//! never the original target class. Two spellings of the chain rename every class and member,
//! change the constants and move the cast's offset.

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

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-s2b-raw-{label}-{}-{nonce}-{}",
            std::process::id(),
            NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("a private directory is created");
        Self(path)
    }

    fn classes(&self) -> PathBuf {
        self.0.join("classes")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `S2B_RAW_JAVA_HOME` selects a JDK when the test is not already running on the intended one.
/// Otherwise `javac` and `java` come from `PATH`.
fn java_bin(name: &str) -> PathBuf {
    match std::env::var_os("S2B_RAW_JAVA_HOME") {
        Some(home) => PathBuf::from(home).join("bin").join(name),
        None => PathBuf::from(name),
    }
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

/// One `javac --release 8 -g:none` run. The class path and the source path are the same empty
/// directory, so only the named sources are seen: neither an inherited `CLASSPATH` nor a former
/// output directory can supply the original target class.
fn compile_isolated(label: &str, sources: &[(String, String)]) -> TempDir {
    let dir = TempDir::new(label);
    let files: Vec<PathBuf> = sources
        .iter()
        .map(|(name, source)| {
            let path = dir.0.join("sources").join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("source directories exist");
            }
            std::fs::write(&path, source).expect("a source file is written");
            path
        })
        .collect();
    let empty = dir.0.join("empty");
    std::fs::create_dir(&empty).expect("an empty lookup path is created");
    let text = |path: &Path| path.display().to_string();
    let mut args = vec![
        "--release".to_owned(),
        "8".to_owned(),
        "-g:none".to_owned(),
        "-Xlint:-options".to_owned(),
        "-classpath".to_owned(),
        text(&empty),
        "-sourcepath".to_owned(),
        text(&empty),
        "-d".to_owned(),
        text(&dir.classes()),
    ];
    args.extend(files.iter().map(|path| text(path)));
    let compiled = Command::new(java_bin("javac"))
        .args(&args)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "javac failed for {label}:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    dir
}

/// The original sources compiled in isolation, with the recovery environment opened over their
/// class files.
struct Original {
    /// Every source, by `(path, text)`, as it was compiled.
    sources: Vec<(String, String)>,
    classes: TempDir,
    app: ArtifactSnapshot,
    platform: ArtifactSnapshot,
}

impl Original {
    /// `members` are the binary names placed in the application loader beside `target`.
    fn compile(
        label: &str,
        sources: Vec<(String, String)>,
        target: &str,
        members: &[&str],
    ) -> Self {
        let classes = compile_isolated(label, &sources);
        let read = |name: &str| {
            std::fs::read(classes.classes().join(format!("{name}.class")))
                .unwrap_or_else(|_| panic!("{name} was compiled"))
        };
        let entries: Vec<(Vec<u8>, Vec<u8>)> = std::iter::once(target)
            .chain(members.iter().copied())
            .map(|name| (format!("{name}.class").into_bytes(), read(name)))
            .collect();
        let entries: Vec<(&[u8], &[u8])> = entries
            .iter()
            .map(|(name, bytes)| (name.as_slice(), bytes.as_slice()))
            .collect();
        let engine = Engine::new();
        let mut budget = task_budget(&[]).expect("open budget");
        let app = engine
            .open(ArtifactInput::bytes(jar(&entries)), &mut budget)
            .expect("the application jar opens");
        let platform = engine
            .open(ArtifactInput::bytes(jar(PLATFORM_CLASSES)), &mut budget)
            .expect("the pinned platform jar opens");
        Self {
            sources,
            classes,
            app,
            platform,
        }
    }

    fn recover(&self, class: &str, evidence: &RecoveryEvidenceRequest) -> ClassSourceReport {
        match Engine::new()
            .class_source_with_evidence(
                &[self.app.clone(), self.platform.clone()],
                &class_request(&self.app, &self.platform, class),
                evidence,
                &mut task_budget(&[]).expect("recovery budget"),
            )
            .expect("the class-source request is valid")
        {
            OperationOutcome::Performed(report) => report,
            other => panic!("{class} resolves uniquely, got {other:?}"),
        }
    }

    /// Recompiles the same sources with each `(path, text)` of `recovered` written in place of
    /// its original, on a new class path that never held the original target class.
    fn recompiled(&self, label: &str, recovered: &[(String, String)]) -> TempDir {
        let sources: Vec<_> = self
            .sources
            .iter()
            .map(|(name, original)| {
                recovered
                    .iter()
                    .find(|(recovered, _)| recovered == name)
                    .map_or_else(
                        || (name.clone(), original.clone()),
                        |(name, text)| (name.clone(), text.clone()),
                    )
            })
            .collect();
        assert_eq!(sources.len(), self.sources.len());
        compile_isolated(label, &sources)
    }
}

fn method<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("missing physical method `{name}`:\n{}", report.text))
}

/// The one statement of `text` that reads `read`, without its indentation.
fn statement<'a>(text: &'a str, read: &str) -> &'a str {
    let mut lines = text.lines().filter(|line| line.contains(read));
    let line = lines
        .next()
        .unwrap_or_else(|| panic!("no statement reads `{read}`:\n{text}"));
    assert!(
        lines.next().is_none(),
        "more than one statement reads `{read}`:\n{text}"
    );
    line.trim()
}

fn assert_complete(report: &ClassSourceReport, class: &str) {
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "{class} did not complete: {:?}\n{}",
        report.execution,
        report.text
    );
}

/// One spelling of the chain `Holder<T>` ← `Anchor` ← `Link<T>` ← `Leaf`: every class and member
/// renamed, other constants, and the raw cast moved by a longer leading block.
struct Chain {
    holder: &'static str,
    anchor: &'static str,
    link: &'static str,
    leaf: &'static str,
    /// Reads the inherited member through the implicit raw receiver; the original needs a cast.
    cast: &'static str,
    /// Reads it through an explicit reference to the non-generic middle, where `javac` types
    /// it as a `String`. `javac` drops that reference as a redundant cast, so the class file
    /// keeps it only as the owner of the member reference.
    through_anchor: &'static str,
    /// Stores the raw receiver's result in an `Object` local.
    erased: &'static str,
    /// Reads the non-generic middle's own typed member through the raw receiver.
    own: &'static str,
    value: &'static str,
    spare: &'static str,
    pad: i32,
    leads: usize,
}

const CHAINS: [Chain; 2] = [
    Chain {
        holder: "Holder",
        anchor: "Anchor",
        link: "Link",
        leaf: "Leaf",
        cast: "castThroughRaw",
        through_anchor: "castThroughAnchor",
        erased: "erasedThroughRaw",
        own: "namesThroughRaw",
        value: "raw",
        spare: "spare",
        pad: 11,
        leads: 1,
    },
    Chain {
        holder: "Cell",
        anchor: "Pivot",
        link: "Spine",
        leaf: "Tip",
        cast: "textThroughRaw",
        through_anchor: "textThroughPivot",
        erased: "plainThroughRaw",
        own: "labelsThroughRaw",
        value: "plain",
        spare: "other",
        pad: 29,
        leads: 4,
    },
];

fn holder_source(chain: &Chain) -> String {
    format!(
        "package flow;\n\
         public class {holder}<T> {{\n\
             public T value;\n\
             public {holder}(T value) {{ this.value = value; }}\n\
             public T get() {{ return value; }}\n\
         }}\n",
        holder = chain.holder
    )
}

/// A non-generic class whose generic supertype carries a constant argument, and whose own
/// members are typed by another constant argument.
fn anchor_source(chain: &Chain) -> String {
    format!(
        "package flow;\n\
         public class {anchor} extends {holder}<String> {{\n\
             public java.util.List<String> names;\n\
             public {anchor}(String value, java.util.List<String> names) {{\n\
                 super(value);\n\
                 this.names = names;\n\
             }}\n\
             public java.util.List<String> readNames() {{ return names; }}\n\
         }}\n",
        anchor = chain.anchor,
        holder = chain.holder
    )
}

/// The generic class the leaf extends raw.
fn link_source(chain: &Chain) -> String {
    format!(
        "package flow;\n\
         public class {link}<T> extends {anchor} {{\n\
             public {link}(String value, java.util.List<String> names) {{ super(value, names); }}\n\
         }}\n",
        link = chain.link,
        anchor = chain.anchor
    )
}

/// The leaf reads one inherited member three ways: through the implicit raw receiver, where
/// `javac` types it as an `Object` and the original needs the explicit cast; through an explicit
/// reference to the non-generic middle, where it is a `String`; and stored in an `Object` local.
/// It also reads the middle's own typed member through the raw receiver.
fn leaf_source(chain: &Chain) -> String {
    let mut leads = String::new();
    for index in 0..chain.leads {
        leads.push_str(&format!(
            "        int lead{index} = {pad} + {index};\n",
            pad = chain.pad
        ));
    }
    leads.push_str("        if (lead0 < 0) {\n            return null;\n        }\n");
    format!(
        "package flow;\n\
         public class {leaf} extends {link} {{\n\
             public {leaf}(String value, java.util.List<String> names) {{ super(value, names); }}\n\
             public String {cast}() {{\n\
         {leads}\
                 return (String) get();\n\
             }}\n\
             public String {through}() {{ return (({anchor}) this).get(); }}\n\
             public Object {erased}() {{ Object value = get(); return value; }}\n\
             public java.util.List {own}() {{ return readNames(); }}\n\
         }}\n",
        leaf = chain.leaf,
        link = chain.link,
        cast = chain.cast,
        leads = leads,
        through = chain.through_anchor,
        anchor = chain.anchor,
        erased = chain.erased,
        own = chain.own
    )
}

fn driver_source(chain: &Chain) -> String {
    format!(
        "package flow;\n\
         public class Driver {{\n\
             public static void main(String[] args) {{\n\
                 java.util.List<String> names = new java.util.ArrayList<String>();\n\
                 names.add(\"{value}\");\n\
                 names.add(\"{spare}\");\n\
                 {leaf} leaf = new {leaf}(\"{value}\", names);\n\
                 System.out.println(leaf.{cast}());\n\
                 System.out.println(leaf.{cast}().length());\n\
                 System.out.println(leaf.{through}());\n\
                 System.out.println(leaf.{erased}());\n\
                 System.out.println(leaf.{own}());\n\
             }}\n\
         }}\n",
        value = chain.value,
        spare = chain.spare,
        leaf = chain.leaf,
        cast = chain.cast,
        through = chain.through_anchor,
        erased = chain.erased,
        own = chain.own
    )
}

/// The leaf's own header is raw, and the member read through the implicit raw receiver regains
/// no argument: not the raw class's variable, not the non-generic middle and not the constant
/// `String` of the ancestor. It stays an `Object` that only the original's explicit cast makes a
/// `String`, and the middle's own typed member is still read through the raw receiver.
///
/// The read through an explicit reference to the middle is a separate receiver rooted there,
/// where `javac` types the member; it may state that type. `javac` drops the reference itself
/// as a redundant cast, so the class file keeps no trace of it, and only the cast the class
/// file does keep is asserted for that statement.
fn assert_raw_leaf(report: &ClassSourceReport, chain: &Chain) {
    assert_complete(report, &format!("flow/{}", chain.leaf));
    let header = format!("public class {} extends flow.{} {{", chain.leaf, chain.link);
    assert!(
        report.text.contains(&header),
        "the raw edge is not spelled raw:\n{}",
        report.text
    );
    let cast = statement(&method(report, chain.cast).text, "get();");
    assert!(
        cast.contains("(java.lang.String)") && cast.contains(".get();") && !cast.contains('<'),
        "the member read through the implicit raw receiver is not the erased Object behind the \
         original's cast:\n{cast}\n{}",
        method(report, chain.cast).text
    );
    let erased = statement(&method(report, chain.erased).text, ".get();");
    assert!(
        erased.starts_with("java.lang.Object ")
            && erased.ends_with("get();")
            && !erased.contains('<'),
        "the raw receiver's member is not stored as the erased Object:\n{erased}\n{}",
        method(report, chain.erased).text
    );
    let through = statement(&method(report, chain.through_anchor).text, "get();");
    assert!(
        through.contains("(java.lang.String)") && through.contains(".get();"),
        "`{}` no longer keeps the cast the class file states:\n{through}\n{}",
        chain.through_anchor,
        method(report, chain.through_anchor).text
    );
    assert!(
        method(report, chain.own).text.contains("readNames();"),
        "the non-generic middle's own member is no longer read:\n{}",
        method(report, chain.own).text
    );
}

/// A separate receiver rooted at the non-generic middle retains its own declaration: the
/// generic supertype it separately defines, with the constant argument that supertype states,
/// and the typed members it declares itself.
fn assert_typed_middle(report: &ClassSourceReport, chain: &Chain) {
    let anchor = format!("flow/{}", chain.anchor);
    assert_complete(report, &anchor);
    let header = format!(
        "public class {} extends flow.{}<java.lang.String> {{",
        chain.anchor, chain.holder
    );
    assert!(
        report.text.contains(&header),
        "the non-generic middle lost its generic supertype:\n{}",
        report.text
    );
    let names = report
        .fields
        .iter()
        .find(|field| field.item.name.raw().0 == b"names")
        .unwrap_or_else(|| panic!("the names field remains:\n{}", report.text));
    let read = method(report, "readNames");
    let ctor = method(report, "<init>");
    for (what, declaration) in [
        ("field", names.declaration.as_deref()),
        ("constructor", ctor.declaration.as_deref()),
        ("method", read.declaration.as_deref()),
    ] {
        assert!(
            declaration.is_some_and(|text| text.contains("java.util.List<java.lang.String>")),
            "the middle's own {what} is no longer typed: {declaration:?}\n{}",
            report.text
        );
    }
    assert!(
        ctor.text.contains("super(arg1);") && !ctor.text.contains("(java.lang.Object)"),
        "the middle's constructor did not consume its parameterized super call:\n{}",
        ctor.text
    );
}

#[test]
fn raw_middle_erases_the_generic_ancestry_behind_it() {
    for chain in &CHAINS {
        let leaf = format!("flow/{}", chain.leaf);
        let members = [
            format!("flow/{}", chain.holder),
            format!("flow/{}", chain.anchor),
            format!("flow/{}", chain.link),
        ];
        let members: Vec<&str> = members.iter().map(String::as_str).collect();
        let sources = vec![
            (format!("flow/{}.java", chain.holder), holder_source(chain)),
            (format!("flow/{}.java", chain.anchor), anchor_source(chain)),
            (format!("flow/{}.java", chain.link), link_source(chain)),
            (format!("{leaf}.java"), leaf_source(chain)),
            ("flow/Driver.java".to_owned(), driver_source(chain)),
        ];
        let original = Original::compile(chain.leaf, sources, &leaf, &members);
        let original_stdout = java_out(&original.classes.classes(), "flow.Driver");
        assert_eq!(
            original_stdout.lines().count(),
            5,
            "the driver prints one line per observation:\n{original_stdout}"
        );

        let report = original.recover(&leaf, &RecoveryEvidenceRequest::essential());
        let all = original.recover(&leaf, &RecoveryEvidenceRequest::all());
        assert_eq!(report.text.as_bytes(), all.text.as_bytes());
        assert_raw_leaf(&report, chain);

        // Only the recovered leaf replaces its original; the support classes and the driver
        // come from their sources above, unmodified.
        let recovered = original.recompiled(
            &format!("{}-recovered", chain.leaf),
            &[(format!("{leaf}.java"), report.text.clone())],
        );
        assert!(
            recovered.classes().join(format!("{leaf}.class")).is_file(),
            "the recovered leaf was not written into the isolated class path"
        );
        let recovered_stdout = java_out(&recovered.classes(), "flow.Driver");
        assert_eq!(
            original_stdout, recovered_stdout,
            "the recompiled leaf behaves differently"
        );

        let middle = original.recover(
            &format!("flow/{}", chain.anchor),
            &RecoveryEvidenceRequest::essential(),
        );
        assert_typed_middle(&middle, chain);
        let middle_recompiled = original.recompiled(
            &format!("{}-recovered", chain.anchor),
            &[(format!("flow/{}.java", chain.anchor), middle.text.clone())],
        );
        assert!(
            middle_recompiled
                .classes()
                .join(format!("flow/{}.class", chain.anchor))
                .is_file(),
            "the recovered middle was not written into the isolated class path"
        );
        let middle_stdout = java_out(&middle_recompiled.classes(), "flow.Driver");
        assert_eq!(
            original_stdout, middle_stdout,
            "the recompiled middle behaves differently"
        );
    }
}
