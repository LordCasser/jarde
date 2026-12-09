//! Sealed-class source through the public Engine (JV `present-proved-java17-sealed-class` 2.2).
//!
//! `Base`/`Alpha`/`Beta` (and `Open`/`Leaf`/`Deep` for the negative legs) are the frozen
//! fixtures of `crates/jarde-java/tests/fixtures/java17-sealed`; the renamed/constant-changed
//! variant is compiled in a scratch directory. A positive leg presents every class of one family
//! from a plain JAR under `SourceTarget::JAVA_17`, writes the source set, compiles it with
//! `javac --release 17` and the same reflection Driver the original classes ran with, and
//! compares the two `-Xverify:all` runs byte for byte (`isSealed`, permitted order, final flags,
//! direct superclasses, behaviour). An extra same-package direct subclass must then be rejected
//! by javac: the emitted header really is `sealed … permits`. Negative legs (a permitted class
//! physically absent, a duplicated entry, the Java 8 target) must publish a refusal diagnostic
//! while the physical report and the class map stay; and a one-byte-short output budget must
//! stop the class instead of writing half a `permits` list.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const BASE: &[u8] = include_bytes!("../crates/jarde-java/tests/fixtures/java17-sealed/Base.class");
const ALPHA: &[u8] =
    include_bytes!("../crates/jarde-java/tests/fixtures/java17-sealed/Alpha.class");
const BETA: &[u8] = include_bytes!("../crates/jarde-java/tests/fixtures/java17-sealed/Beta.class");
const OPEN: &[u8] = include_bytes!("../crates/jarde-java/tests/fixtures/java17-sealed/Open.class");
const LEAF: &[u8] = include_bytes!("../crates/jarde-java/tests/fixtures/java17-sealed/Leaf.class");
const DEEP: &[u8] = include_bytes!("../crates/jarde-java/tests/fixtures/java17-sealed/Deep.class");

const BASE_FAMILY: &[(&str, &[u8])] = &[
    ("probe7/Base.class", BASE),
    ("probe7/Alpha.class", ALPHA),
    ("probe7/Beta.class", BETA),
];
const OPEN_FAMILY: &[(&str, &[u8])] = &[
    ("probe7/Open.class", OPEN),
    ("probe7/Leaf.class", LEAF),
    ("probe7/Deep.class", DEEP),
];

/// Refusal codes owned by the facade's diagnostics; the sub-sentences are not coupled.
const SEALED_PROJECTION_REFUSED: &str = "sealed_projection_refused";
const TARGET_REFUSED: &str = "source_target_refused";

/// Reflection driver over one sealed root and its two permitted children (args: root, left,
/// right); an optional fourth argument is the right child's constructor argument.
const DRIVER: &str = r#"public final class Driver {
    static void require(boolean c, String m) { if (!c) throw new AssertionError(m); }
    static String names(Class<?>[] cs) { StringBuilder b = new StringBuilder("["); for (int i = 0; i < cs.length; i++) b.append(i == 0 ? "" : ", ").append(cs[i].getSimpleName()); return b.append("]").toString(); }
    public static void main(String[] a) throws Exception {
        Class<?> base = Class.forName(a[0]), left = Class.forName(a[1]), right = Class.forName(a[2]);
        require(base.isSealed(), "sealed");
        Class<?>[] p = base.getPermittedSubclasses();
        require(p.length == 2 && p[0] == left && p[1] == right, "permits order " + names(p));
        require(!left.isSealed() && !right.isSealed(), "children not sealed");
        int fm = left.getModifiers(), fn = right.getModifiers(), fb = base.getModifiers();
        require(java.lang.reflect.Modifier.isFinal(fm) && java.lang.reflect.Modifier.isFinal(fn) && !java.lang.reflect.Modifier.isFinal(fb), "final flags");
        require(left.getSuperclass() == base && right.getSuperclass() == base, "direct superclasses");
        int vb = (Integer) base.getMethod("size").invoke(base.getDeclaredConstructor().newInstance());
        int vl = (Integer) left.getMethod("size").invoke(left.getDeclaredConstructor().newInstance());
        Object r = a.length > 3 ? right.getDeclaredConstructor(int.class).newInstance(Integer.valueOf(a[3])) : right.getDeclaredConstructor().newInstance();
        int vr = (Integer) right.getMethod("size").invoke(r);
        System.out.println(base.getSimpleName() + " sealed=true permitted=" + names(p) + " values=" + vb + "/" + vl + "/" + vr);
        System.out.println("OK");
    }
}
"#;

/// A plain JAR of `(entry, bytes)` pairs in the shape `store_jar` takes.
fn jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let pairs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(entry, bytes)| (entry.as_bytes(), *bytes))
        .collect();
    store_jar(&pairs)
}

fn present(snapshot: &ArtifactSnapshot, class: &str, target: SourceTarget) -> ClassSourceReport {
    let mut request = class_source_request(snapshot, class, EnvironmentPolicy::PlainJar);
    request.source_target = target;
    request.environment.profile.java_release = target.java_release();
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).expect("bounded"),
        )
        .expect("request valid")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("scope: {class} must be Performed, got {other:?}"),
    }
}

fn javac(dir: &Path, sources: &[PathBuf], stage: &str) -> bool {
    let out = Command::new(java_tool("javac"))
        .args(["--release", "17", "-g", "-d"])
        .arg(dir)
        .args(sources)
        .output()
        .expect("javac runs");
    let ok = out.status.success();
    assert!(
        ok,
        "{stage}: javac --release 17 failed\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    ok
}

fn run(dir: &Path, args: &[&str], stage: &str) -> String {
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg("Driver")
        .args(args)
        .output()
        .expect("java runs");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "{stage}: run failed\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// Writes the frozen classes of `family` under `dir` and compiles the Driver beside them.
fn original_classes(dir: &Path, family: &[(&str, &[u8])], args: &[&str]) -> String {
    for (entry, bytes) in family {
        let file = dir.join(entry);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, bytes).unwrap();
    }
    let driver = dir.join("Driver.java");
    fs::write(&driver, DRIVER).unwrap();
    javac(
        dir,
        std::slice::from_ref(&driver),
        "compile (original driver)",
    );
    run(dir, args, "original")
}

/// The positive leg: every class presented under Java 17, the root header written, no other
/// member written `sealed`, the whole set + Driver compiled and run identically, and javac
/// refusing a new direct subclass of the emitted root.
fn assert_sealed_family(
    family: &[(&str, &[u8])],
    root: &str,
    header: &str,
    args: &[&str],
    extra: &str,
) {
    let original = ScratchDir::new("java17-sealed-original");
    let expected = original_classes(original.path(), family, args);
    let snapshot = open_snapshot(jar(family));

    let emitted = ScratchDir::new("java17-sealed-emitted");
    let mut sources = Vec::new();
    for (entry, _) in family {
        let class = entry.strip_suffix(".class").unwrap();
        let report = present(&snapshot, class, SourceTarget::JAVA_17);
        let simple = class.rsplit('/').next().unwrap();
        if simple == root {
            assert!(
                report.text.contains(header),
                "projection: `{header}` not written for {class}:\n{}",
                report.text
            );
        } else {
            assert!(
                !report.text.contains("sealed"),
                "projection: {simple} must not carry `sealed`:\n{}",
                report.text
            );
        }
        assert!(
            report.declaration.is_some() && !report.methods.is_empty(),
            "scope: {simple} keeps its declaration and members"
        );
        let path = emitted.path().join(format!("{class}.java"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &report.text).unwrap();
        sources.push(path);
    }
    let driver = emitted.path().join("Driver.java");
    fs::write(&driver, DRIVER).unwrap();
    sources.push(driver);
    javac(emitted.path(), &sources, "compile (jarde source)");
    assert_eq!(
        run(emitted.path(), args, "same output"),
        expected,
        "same output: recompiled {root} family"
    );

    // The root's own entry states the package; the extra direct subclass is legal Java that
    // javac must refuse with its sealed/permits diagnostic against the emitted set.
    let root_file = format!("/{root}.class");
    let root_entry = family
        .iter()
        .map(|(entry, _)| *entry)
        .find(|entry| entry.ends_with(&root_file))
        .expect("the root is part of the family");
    let package_path = root_entry
        .strip_suffix(&root_file)
        .expect("the root entry is `<package>/<Root>.class`");
    let package = package_path.replace('/', ".");
    let sneak = emitted
        .path()
        .join(package_path)
        .join(format!("{extra}.java"));
    fs::write(
        &sneak,
        format!("package {package}; public final class {extra} extends {root} {{ }}\n"),
    )
    .unwrap();
    let out = Command::new(java_tool("javac"))
        .args(["--release", "17", "-g", "-XDrawDiagnostics", "-cp"])
        .arg(emitted.path())
        .arg("-d")
        .arg(emitted.path())
        .arg(&sneak)
        .output()
        .expect("javac runs");
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    // javac's own sealed diagnostic, naming the root it refused to extend; nothing else counts.
    let inherit_refused = stderr.contains(&format!(
        "compiler.err.cant.inherit.from.sealed: {package}.{root}"
    ));
    assert!(
        !out.status.success() && inherit_refused,
        "sealed proof: javac must refuse a new direct subclass of {package}.{root} with `compiler.err.cant.inherit.from.sealed`:\n{stderr}"
    );
}

/// A negative leg: a refusal diagnostic owned by the projection or the target, no `permits`
/// header, and the physical report and class map still published.
fn assert_refused(entries: &[(&str, &[u8])], class: &str, target: SourceTarget, why: &str) {
    let snapshot = open_snapshot(jar(entries));
    let report = present(&snapshot, class, target);
    let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(
        codes
            .iter()
            .any(|code| code.contains(SEALED_PROJECTION_REFUSED) || code.contains(TARGET_REFUSED)),
        "refusal ({why}, {class}): no `{SEALED_PROJECTION_REFUSED}`/`{TARGET_REFUSED}` diagnostic; codes {codes:?}\n{}",
        report.text
    );
    assert!(
        !report.text.contains(" permits "),
        "refusal ({why}, {class}): a `permits` header must not be written\n{}",
        report.text
    );
    assert!(
        report.declaration.is_some() && !report.methods.is_empty(),
        "refusal ({why}, {class}): the physical report must stay\n{}",
        report.text
    );
}

#[test]
fn frozen_base_family_projects_as_sealed_and_behaves_identically() {
    assert_sealed_family(
        BASE_FAMILY,
        "Base",
        "sealed class Base permits Alpha, Beta",
        &["probe7.Base", "probe7.Alpha", "probe7.Beta", "3"],
        "Sneak",
    );
}

#[test]
fn renamed_variant_with_changed_constants_projects_as_sealed() {
    let built = ScratchDir::new("java17-sealed-variant");
    let src = built.path().join("src/record/permits");
    let texts = [
        (
            "Root.java",
            "package record.permits;\npublic sealed class Root permits Left, Right {\n    public int size() { return 5; }\n}\n",
        ),
        (
            "Left.java",
            "package record.permits;\npublic final class Left extends Root {\n    public int size() { return 50; }\n}\n",
        ),
        (
            "Right.java",
            "package record.permits;\npublic final class Right extends Root {\n    public int size() { return 500; }\n}\n",
        ),
    ];
    let mut paths = Vec::new();
    for (name, text) in texts {
        let path = src.join(name);
        fs::create_dir_all(&src).unwrap();
        fs::write(&path, text).unwrap();
        paths.push(path);
    }
    let classes = built.path().join("classes");
    fs::create_dir_all(&classes).unwrap();
    javac(&classes, &paths, "compile (variant)");
    let names = ["Root", "Left", "Right"];
    let bytes: Vec<Vec<u8>> = names
        .iter()
        .map(|n| fs::read(classes.join(format!("record/permits/{n}.class"))).unwrap())
        .collect();
    let paths: Vec<String> = names
        .iter()
        .map(|n| format!("record/permits/{n}.class"))
        .collect();
    let entries: Vec<(&str, &[u8])> = paths
        .iter()
        .zip(&bytes)
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    assert_sealed_family(
        &entries,
        "Root",
        "sealed class Root permits Left, Right",
        &[
            "record.permits.Root",
            "record.permits.Left",
            "record.permits.Right",
        ],
        "Sneak",
    );
}

#[test]
fn non_sealed_member_is_proved_with_sealed_parent_and_omitted_without() {
    // With the full closed JAR, `Open` proves `sealed ... permits Leaf`, `Leaf` proves
    // `non-sealed`, and `Open` + `Leaf` + `Deep` compile verbatim under `javac --release 17`.
    let snapshot = open_snapshot(jar(OPEN_FAMILY));
    let open = present(&snapshot, "probe7/Open", SourceTarget::JAVA_17);
    let leaf = present(&snapshot, "probe7/Leaf", SourceTarget::JAVA_17);
    let deep = present(&snapshot, "probe7/Deep", SourceTarget::JAVA_17);
    assert!(
        common::non_comment_text(&open.text).contains("public sealed class Open permits Leaf"),
        "Open must emit `sealed class Open permits Leaf`:\n{}",
        open.text
    );
    let code = common::non_comment_text(&leaf.text);
    assert!(
        code.contains("public non-sealed class Leaf extends probe7.Open"),
        "Leaf with proved sealed parent Open must emit `non-sealed`:\n{}",
        leaf.text
    );
    assert!(!code.contains(" permits "), "Leaf carries no permits list");
    let emitted = ScratchDir::new("java17-open-emitted");
    let pkg = emitted.path().join("probe7");
    fs::create_dir_all(&pkg).unwrap();
    let paths = [
        (pkg.join("Open.java"), &open.text),
        (pkg.join("Leaf.java"), &leaf.text),
        (pkg.join("Deep.java"), &deep.text),
    ];
    let mut compile_paths = Vec::new();
    for (path, text) in &paths {
        fs::write(path, text).unwrap();
        compile_paths.push(path.clone());
    }
    javac(emitted.path(), &compile_paths, "compile (Open/Leaf/Deep)");

    // Counterexample: without `Open` in the JAR, `Leaf` has no proof and must not guess `non-sealed`.
    let orphan = open_snapshot(jar(&[("probe7/Leaf.class", LEAF)]));
    let orphan_leaf = present(&orphan, "probe7/Leaf", SourceTarget::JAVA_17);
    let orphan_code = common::non_comment_text(&orphan_leaf.text);
    assert!(
        !orphan_code.contains("sealed"),
        "Leaf must not be written sealed or non-sealed without a proved sealed parent:\n{}",
        orphan_leaf.text
    );
}

#[test]
fn missing_permitted_class_duplicate_entry_and_java8_target_are_refused() {
    // Base alone: Alpha/Beta are permitted by the attribute but physically absent.
    assert_refused(
        &[("probe7/Base.class", BASE)],
        "probe7/Base",
        SourceTarget::JAVA_17,
        "permitted classes absent",
    );
    // Two raw entries of the same name `probe7/Beta.class`: the permitted class is no longer
    // a unique physical binding and must be refused as absent or ambiguous.
    assert_refused(
        &[
            ("probe7/Base.class", BASE),
            ("probe7/Alpha.class", ALPHA),
            ("probe7/Beta.class", BETA),
            ("probe7/Beta.class", BETA),
        ],
        "probe7/Base",
        SourceTarget::JAVA_17,
        "two raw entries named probe7/Beta.class",
    );
    for (class, bytes) in [("probe7/Base", BASE), ("probe7/Open", OPEN)] {
        let entry = format!("{class}.class");
        assert_refused(
            &[(entry.as_str(), bytes)],
            class,
            SourceTarget::JAVA_8,
            "sealed needs a Java 17 target",
        );
    }
}

/// The header is charged once (2.1): one output byte short of the successful run is a stop, and
/// the stopped report never carries a partial `permits` list.
#[test]
fn one_byte_short_output_budget_stops_before_any_permits_text() {
    let snapshot = open_snapshot(jar(BASE_FAMILY));
    let full = present(&snapshot, "probe7/Base", SourceTarget::JAVA_17);
    let spent = full.usage.output_bytes;
    assert!(spent > 0, "the successful header run charges output bytes");
    let mut request = class_source_request(&snapshot, "probe7/Base", EnvironmentPolicy::PlainJar);
    request.source_target = SourceTarget::JAVA_17;
    request.environment.profile.java_release = 17;
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[BudgetOverride::OutputBytes { limit: spent - 1 }]).expect("bounded"),
        )
        .expect("request valid");
    let execution = match &outcome {
        OperationOutcome::Performed(report) => {
            assert!(
                !report.text.contains("permits"),
                "a stopped class must not carry a partial header:\n{}",
                report.text
            );
            &report.execution
        }
        OperationOutcome::Incomplete(candidates) => &candidates.execution,
        OperationOutcome::Ambiguous(candidates) => {
            panic!("one class is not ambiguous: {candidates:?}")
        }
    };
    assert!(
        matches!(
            execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes
                },
                ..
            }
        ),
        "the one-byte-short output limit is an OutputBytes stop: {execution:?}"
    );
}
