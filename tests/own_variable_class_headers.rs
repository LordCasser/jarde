//! The own-variable class shape: a class that declares its own type parameters and passes
//! exactly those variables to a parameterized parent interface projects the `implements`
//! entries, the same channel the generic interface shape already used. The projected header
//! lets the recompiled source regenerate the erased parameter bridge — the bridge admission
//! hides the physical bridge (`// jarde: projected bridge`) and javac re-emits it — which is
//! what the three-way run below compares.
//!
//! The positives run through the public [`Engine::class_source`] entry with the parent
//! interface the class `Signature` names provided by the environment, and the roundtrip text is
//! recompiled with `javac --release 8` and run next to the frozen original
//! (`tests/parameterized_interface_headers.rs` convention). The JDK `Predicate` cell pins the
//! projection exactly; its bridge stays spelled because the elision proof refuses a forward
//! target that carries its own `Signature` attribute (a pre-existing admission boundary — every
//! javac-built override of a variable-typed contract records one), so the runtime comparison
//! runs on the covariant cell whose forward target carries none. The negatives are the pinned
//! terminal states: a concrete argument, a parameterized superclass entry and an absent parent
//! definition each keep the explicit own-header refusal.

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const STORE: u16 = 0;

/// One generic parent interface and its generic subclass, both in the default package; the
/// counterexample sources compile against them.
const PARENT_SOURCE: &str = "package p;\n\npublic interface Pnt<T> {\n    T get();\n}\n";
const SUPPLY_SOURCE: &str = "package p;\n\npublic interface Supply<T> {\n    Object value();\n}\n";
const BOX_SOURCE: &str =
    "package p;\n\npublic class Box<T> {\n    public T get() {\n        return null;\n    }\n}\n";
const RAW_SOURCE: &str = "public class Raw<T> implements p.Pnt<java.lang.String> {\n    public String get() {\n        return \"raw\";\n    }\n}\n";
const SUP_SOURCE: &str = "public class Sup<T> extends p.Box<T> {\n    public T get() {\n        return null;\n    }\n}\n";
const GHOST_SOURCE: &str = "public class Ghost<T> implements Far<T> {\n    public boolean ok(T value) {\n        return true;\n    }\n}\n";
const FAR_SOURCE: &str = "public interface Far<T> {\n    boolean ok(T value);\n}\n";

/// The positive's own source: a bound own variable handed to the parameterized JDK interface,
/// whose erasure (`test(CharSequence)`) is narrower than the contract's (`test(Object)`), so
/// javac carries a parameter bridge that the projected header must let the admission hide.
const SEL_SOURCE: &str = "public class Sel<T extends CharSequence> implements java.util.function.Predicate<T> {\n    public boolean test(T value) {\n        return value.length() > 0;\n    }\n}\n";

/// The roundtrip cell's own source: the own variable handed to a parameterized own parent,
/// whose implemented method is concrete-typed (`value()` narrows the contract's `Object`
/// return), so javac carries a covariant-return bridge and the forward target carries no
/// `Signature` attribute of its own — the shape the elision proof admits.
const FORWARD_SOURCE: &str = "public class Forward<T extends CharSequence> implements p.Supply<T> {\n    public String value() {\n        return \"forward\";\n    }\n}\n";

const FORWARD_RUNNER: &str = r#"
public class ForwardRunner {
    public static void main(String[] args) {
        p.Supply<String> contract = new Forward();
        System.out.println(contract.value());
        System.out.println(new Forward().value().length());
    }
}
"#;

fn zip_of(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(STORE))
                .start()
                .expect("the fixture entry starts");
            let mut writer = config.wrap(&mut entry);
            writer
                .write_all(data)
                .expect("the fixture entry is written");
            let (_, descriptor) = writer.finish().expect("the fixture entry closes");
            entry
                .finish(descriptor)
                .expect("the fixture entry finishes");
        }
        archive.finish().expect("the fixture archive finishes");
    }
    output.into_inner()
}

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(bytes: Vec<u8>) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes), &mut budget())
        .expect("the fixture snapshot opens")
}

fn class_source_of(snapshot: &ArtifactSnapshot, name: &str) -> ClassSourceReport {
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    match Engine::new()
        .class_source(std::slice::from_ref(snapshot), &request, &mut budget())
        .expect("a legal class-source request is answered")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("unexpected class-source result: {other:?}"),
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-own-variable-class-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create the Java comparison directory");
        Self(path)
    }

    fn child(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).expect("create a Java comparison case directory");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The running JDK's own `java.util.function.Predicate` class file, extracted from the modules
/// image with `jimage` (the same `bin/` sibling `javac` comes from). The environment must
/// provide the parent interface the class `Signature` names for the header proof to select it;
/// `javac` itself answers from the platform image, and the engine answers from this extracted
/// definition — the same interface, read as bytes.
fn jdk_predicate_class(scratch: &Scratch) -> Vec<u8> {
    let settings = Command::new("java")
        .args(["-XshowSettings:properties", "-version"])
        .output()
        .expect("JDK java is available");
    let home = String::from_utf8_lossy(&settings.stderr)
        .lines()
        .find_map(|line| line.strip_prefix("    java.home = "))
        .expect("the running JDK reports its java.home")
        .to_owned();
    let extracted = scratch.child("jimage");
    let extract = Command::new("jimage")
        .args([
            "extract",
            "--include",
            "regex:/java.base/java/util/function/Predicate.class",
            "--dir",
        ])
        .arg(&extracted)
        .arg(Path::new(&home).join("lib/modules"))
        .output()
        .expect("JDK jimage is available");
    assert!(
        extract.status.success(),
        "jimage extracted the platform interface:\n{}",
        String::from_utf8_lossy(&extract.stderr)
    );
    fs::read(extracted.join("java.base/java/util/function/Predicate.class"))
        .expect("the extracted Predicate class file is at the image's module-root layout")
}

/// Compiles `sources` (a parent/child pair or one child alone) in one javac transaction and
/// returns every compiled class file, read from the output directory.
fn compile_java_8(directory: &Path, sources: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
    let mut command = Command::new("javac");
    command
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-d"])
        .arg(directory);
    for (name, source) in sources {
        let path = directory.join(name);
        fs::create_dir_all(path.parent().expect("a source path with a parent"))
            .expect("create the source's package directory");
        fs::write(&path, source).expect("write the source");
        command.arg(&path);
    }
    let compiled = command.output().expect("JDK javac is available");
    assert!(
        compiled.status.success(),
        "javac rejected the sources:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let mut classes = Vec::new();
    for (name, _) in sources {
        let class = Path::new(name).with_extension("class").to_owned();
        classes.push((
            class.to_string_lossy().into_owned(),
            fs::read(directory.join(&class)).expect("javac wrote the class file"),
        ));
    }
    classes
}

fn run_java(directory: &Path, main: &str) -> String {
    let run = Command::new("java")
        .args(["-Xverify:all", "-classpath"])
        .arg(directory)
        .arg(main)
        .output()
        .expect("JDK java is available");
    assert!(
        run.status.success(),
        "{main} failed JVM verification or execution:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("the trace is UTF-8")
}

/// The frozen original runs under `-Xverify:all` through the runner, the rendered text is
/// recompiled with `javac --release 8` and run through the same runner, and the two traces must
/// both equal `expected` — the projected header's contract dispatches like the original. The
/// dependencies are the class files the class under test links to (its parent interface), kept
/// original in both runs; the runner and the compile cells read them from their own directory.
fn assert_roundtrip_matches(
    original: &[u8],
    dependencies: &[(&[u8], &[u8])],
    name: &str,
    rendered: &str,
    runner: &str,
    expected: &str,
) {
    let runner_name = runner
        .lines()
        .find_map(|line| line.strip_prefix("public class "))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the runner declares one public class");

    let compile = |directory: &Path, source: &str| {
        let compiled = Command::new("javac")
            .args(["--release", "8", "-g:none", "-Xlint:-options"])
            .arg("-classpath")
            .arg(directory)
            .arg("-d")
            .arg(directory)
            .arg(directory.join(source))
            .output()
            .expect("JDK javac is available");
        assert!(
            compiled.status.success(),
            "javac rejected {source}:\n{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
    };

    let scratch = Scratch::new(name);
    let original_dir = scratch.child("original");
    fs::write(original_dir.join(format!("{name}.class")), original).expect("write the original");
    for (dependency_name, bytes) in dependencies {
        let path = original_dir.join(String::from_utf8_lossy(dependency_name).into_owned());
        fs::create_dir_all(path.parent().expect("a dependency path with a parent"))
            .expect("create the dependency's package directory");
        fs::write(path, bytes).expect("write the dependency class file");
    }
    fs::write(original_dir.join(format!("{runner_name}.java")), runner).expect("write the runner");
    compile(&original_dir, &format!("{runner_name}.java"));
    let original_trace = run_java(&original_dir, runner_name);
    assert_eq!(original_trace, expected);

    let recovered_dir = scratch.child("recovered");
    fs::write(recovered_dir.join(format!("{name}.java")), rendered)
        .expect("write the rendered source");
    for (dependency_name, bytes) in dependencies {
        let path = recovered_dir.join(String::from_utf8_lossy(dependency_name).into_owned());
        fs::create_dir_all(path.parent().expect("a dependency path with a parent"))
            .expect("create the dependency's package directory");
        fs::write(path, bytes).expect("write the dependency class file");
    }
    compile(&recovered_dir, &format!("{name}.java"));
    fs::write(recovered_dir.join(format!("{runner_name}.java")), runner).expect("write the runner");
    compile(&recovered_dir, &format!("{runner_name}.java"));
    let recovered_trace = run_java(&recovered_dir, runner_name);
    assert_eq!(
        recovered_trace, original_trace,
        "the recompiled source must dispatch like the original class"
    );
}

#[test]
fn a_jdk_predicate_own_variable_class_projects_its_implements_arguments() {
    let scratch = Scratch::new("sel");
    let sel_classes = compile_java_8(&scratch.child("compile"), &[("Sel.java", SEL_SOURCE)]);
    let [(sel_path, sel_bytes)] = sel_classes.as_slice() else {
        panic!("one source compiles to one class file");
    };
    assert_eq!(sel_path, "Sel.class");
    let predicate = jdk_predicate_class(&scratch);
    let jar = open(zip_of(&[
        (b"java/util/function/Predicate.class", predicate.as_slice()),
        (b"Sel.class", sel_bytes.as_slice()),
    ]));

    let report = class_source_of(&jar, "Sel");
    let declaration = report
        .declaration
        .as_ref()
        .expect("a class report declaration");
    assert_eq!(
        declaration.generic_refusal, None,
        "the own-variable class shape projects without a refusal"
    );
    assert_eq!(
        declaration.declaration,
        "public class Sel<T extends java.lang.CharSequence> extends java.lang.Object implements java.util.function.Predicate<T>"
    );
    assert!(declaration.generic_signature.is_some());
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    // The erased contract's bridge stays spelled in this cell: its forward target `test(T)`
    // records its own `Signature` attribute, and the elision proof refuses a target whose
    // metadata is not provably regenerable — the recorded member-level boundary of the
    // admission, not a header refusal. The projected header therefore stands beside a spelled
    // erased-form bridge here, and the covariant cell below carries the runtime comparison.
    assert_eq!(report.bridge_proofs.len(), 1);
    let proof = &report.bridge_proofs[0];
    assert!(!proof.admitted, "{:?}", proof.refusal);
    assert!(!proof.projected);
    assert!(proof.refusal.is_some(), "{:?}", proof.refusal);
    assert!(
        report.text.contains("public boolean test(java.lang.Object"),
        "the un-admitted bridge stays spelled: {}",
        report.text
    );
}

#[test]
fn a_projected_own_variable_header_hides_the_regenerable_bridge() {
    let scratch = Scratch::new("forward");
    let forward_classes = compile_java_8(
        &scratch.child("compile"),
        &[
            ("p/Supply.java", SUPPLY_SOURCE),
            ("Forward.java", FORWARD_SOURCE),
        ],
    );
    let entries: Vec<(Vec<u8>, &[u8])> = forward_classes
        .iter()
        .map(|(name, bytes)| (name.clone().into_bytes(), bytes.as_slice()))
        .collect();
    let entry_refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(name, bytes)| (name.as_slice(), *bytes))
        .collect();
    let forward_bytes = forward_classes
        .iter()
        .find(|(name, _)| name == "Forward.class")
        .expect("the child's class file")
        .1
        .clone();
    let supply_bytes = forward_classes
        .iter()
        .find(|(name, _)| name == "p/Supply.class")
        .expect("the parent's class file")
        .1
        .clone();
    let jar = open(zip_of(&entry_refs));

    let report = class_source_of(&jar, "Forward");
    let declaration = report
        .declaration
        .as_ref()
        .expect("a class report declaration");
    assert_eq!(
        declaration.generic_refusal, None,
        "the own-variable class shape projects without a refusal"
    );
    assert_eq!(
        declaration.declaration,
        "public class Forward<T extends java.lang.CharSequence> extends java.lang.Object implements p.Supply<T>"
    );

    assert_eq!(report.bridge_proofs.len(), 1);
    let proof = &report.bridge_proofs[0];
    assert!(proof.admitted, "{:?}", proof.refusal);
    assert!(proof.projected);
    assert_eq!(proof.refusal, None);
    assert!(
        !report.text.contains("public java.lang.Object value()"),
        "the header carries the contract's arguments, so the bridge hides"
    );
    assert!(
        report.text.contains("public java.lang.String value()"),
        "{}",
        report.text
    );

    assert_roundtrip_matches(
        forward_bytes.as_slice(),
        &[(b"p/Supply.class", supply_bytes.as_slice())],
        "Forward",
        &report.text,
        FORWARD_RUNNER,
        "forward\n7\n",
    );
}

#[test]
fn a_concrete_argument_keeps_the_own_header_refusal() {
    // `Raw<T> implements Pnt<String>`: the interface entry hands a concrete argument, not the
    // class's own variable — the argument-compatibility proof this shape does not carry is why
    // the header keeps its refusal.
    let scratch = Scratch::new("raw");
    let classes = compile_java_8(
        &scratch.child("compile"),
        &[("p/Pnt.java", PARENT_SOURCE), ("Raw.java", RAW_SOURCE)],
    );
    let entries: Vec<(Vec<u8>, &[u8])> = classes
        .iter()
        .map(|(name, bytes)| (name.clone().into_bytes(), bytes.as_slice()))
        .collect();
    let entry_refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(name, bytes)| (name.as_slice(), *bytes))
        .collect();
    let jar = open(zip_of(&entry_refs));

    let report = class_source_of(&jar, "Raw");
    let declaration = report
        .declaration
        .as_ref()
        .expect("a class report declaration");
    assert_eq!(
        declaration.generic_refusal.as_deref(),
        Some(
            "unsupported (class_generic_source_unproved): parameterized or nested parent needs a separate inherited-member proof"
        )
    );
    assert_eq!(
        declaration.declaration,
        "public class Raw extends java.lang.Object implements p.Pnt"
    );
}

#[test]
fn a_parameterized_superclass_entry_keeps_the_own_header_refusal() {
    // `Sup<T> extends Box<T>`: the parameterization sits in the superclass entry, a dimension
    // the own-variable `implements` channel does not cover — the raw-superclass gate refuses
    // before the interface entries are asked.
    let scratch = Scratch::new("sup");
    let classes = compile_java_8(
        &scratch.child("compile"),
        &[("p/Box.java", BOX_SOURCE), ("Sup.java", SUP_SOURCE)],
    );
    let entries: Vec<(Vec<u8>, &[u8])> = classes
        .iter()
        .map(|(name, bytes)| (name.clone().into_bytes(), bytes.as_slice()))
        .collect();
    let entry_refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(name, bytes)| (name.as_slice(), *bytes))
        .collect();
    let jar = open(zip_of(&entry_refs));

    let report = class_source_of(&jar, "Sup");
    let declaration = report
        .declaration
        .as_ref()
        .expect("a class report declaration");
    assert_eq!(
        declaration.generic_refusal.as_deref(),
        Some(
            "unsupported (class_generic_source_unproved): parameterized or nested parent needs a separate inherited-member proof"
        )
    );
    assert_eq!(declaration.declaration, "public class Sup extends p.Box");
}

#[test]
fn an_absent_parent_definition_keeps_the_whole_header_refusal() {
    // `Ghost<T> implements Far<T>`: the own-variable shape is reached, but the environment
    // ships no `Far` definition to prove the entry's arity against — not a proof, so the whole
    // header keeps the refusal instead of publishing the variable on a hope. The child compiles
    // with its parent present and enters the jar alone.
    let scratch = Scratch::new("ghost");
    let classes = compile_java_8(
        &scratch.child("compile"),
        &[("Far.java", FAR_SOURCE), ("Ghost.java", GHOST_SOURCE)],
    );
    let (_, ghost_bytes) = classes
        .iter()
        .find(|(name, _)| name == "Ghost.class")
        .expect("the child's class file");
    let jar = open(zip_of(&[(b"Ghost.class", ghost_bytes.as_slice())]));

    let report = class_source_of(&jar, "Ghost");
    let declaration = report
        .declaration
        .as_ref()
        .expect("a class report declaration");
    assert_eq!(
        declaration.generic_refusal.as_deref(),
        Some(
            "unsupported (class_generic_source_unproved): parameterized or nested parent needs a separate inherited-member proof"
        )
    );
    assert_eq!(
        declaration.declaration,
        "public class Ghost extends java.lang.Object implements Far"
    );
}
