//! Public Engine end-to-end verification for Step 6 (P2 — Modern Java 17/21):
//! 1. Generalized Java 17/21 `record` with String, primitive, and array components, compact
//!    canonical constructor validation, static fields, extra methods, `implements`, and a negative
//!    counterexample (custom `equals()` must refuse record projection).
//! 2. Generalized Java 17/21 `sealed interface` with folded `static final` and `static non-sealed`
//!    nested subtypes (`permits SealedShape.Circle, SealedShape.Rect`), runtime reflection parity,
//!    and `javac --release 17` rejection of an unauthorized direct subtype.
//! 3. Generalized Java 21 `SwitchBootstraps.typeSwitch` multi-arm guarded pattern switches
//!    returning `String` (`case null`, guarded + unguarded duplicate `String`/`Integer` labels,
//!    `int[]`, short-circuit `&&`/`||` guard, `makeConcatWithConstants`), a renamed metamorphic
//!    variant, and a side-effect counterexample that must refuse rather than drop state updates.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const RECORD_SOURCE: &str = r#"package p2;

import java.io.Serializable;

public record MetricRecord(String label, int score, int[] tags) implements Serializable {
    public static int created = 0;

    public MetricRecord {
        if (label == null) {
            throw new IllegalArgumentException("null label");
        }
        if (score < 0) {
            score = 0;
        }
        created = created + 1;
    }

    public String summary() {
        return label + ":" + score + ":" + tags.length;
    }

    public static void main(String[] args) {
        MetricRecord a = new MetricRecord("alpha", -5, new int[]{1, 2});
        MetricRecord b = new MetricRecord("alpha", 0, a.tags());
        System.out.println(a.summary() + "|eq=" + a.equals(b)
            + "|rec=" + MetricRecord.class.isRecord()
            + "|comps=" + MetricRecord.class.getRecordComponents().length
            + "|created=" + created);
    }
}
"#;

const RECORD_OVERRIDE_EQUALS_NEGATIVE: &str = r#"package p2;

public record CustomEq(String name, int v) {
    @Override
    public boolean equals(Object other) {
        return other instanceof CustomEq && ((CustomEq) other).v == this.v;
    }
}
"#;

const SEALED_INTERFACE_SOURCE: &str = r#"package p2;

public sealed interface SealedShape permits SealedShape.Circle, SealedShape.Rect {
    double area();

    final class Circle implements SealedShape {
        final double r;
        public Circle(double r) { this.r = r; }
        public double area() { return 3.0 * r * r; }
    }

    non-sealed class Rect implements SealedShape {
        final double w;
        final double h;
        public Rect(double w, double h) { this.w = w; this.h = h; }
        public double area() { return w * h; }
    }

    static void main(String[] args) {
        SealedShape c = new Circle(2.0);
        SealedShape r = new Rect(3.0, 4.0);
        Class<?>[] p = SealedShape.class.getPermittedSubclasses();
        System.out.println("areas=" + c.area() + "," + r.area()
            + "|sealed=" + SealedShape.class.isSealed()
            + "|permits=" + (p == null ? -1 : p.length)
            + "|rectFinal=" + java.lang.reflect.Modifier.isFinal(Rect.class.getModifiers()));
    }
}
"#;

const PATTERN_SWITCH_SOURCE: &str = r#"package p2;

public class SwitchRouter {
    public static String describe(Object input) {
        return switch (input) {
            case null -> "null";
            case String s when s.isEmpty() || s.length() == 1 -> "tiny:" + s.length();
            case String s -> "str:" + s.length();
            case Integer n when n > 0 -> "pos:" + n;
            case Integer n -> "nonpos:" + n;
            case int[] arr -> "arr:" + arr.length;
            default -> "other";
        };
    }

    public static void main(String[] args) {
        Object[] inputs = new Object[]{null, "", "x", "hello", 9, -3, new int[]{4, 5, 6}, 2.5};
        StringBuilder sb = new StringBuilder();
        for (Object item : inputs) {
            sb.append(describe(item)).append(';');
        }
        System.out.println(sb);
    }
}
"#;

const PATTERN_SWITCH_SIDE_EFFECT_NEGATIVE: &str = r#"package p2;

public class GuardSideEffect {
    static int counter = 0;

    static int touch(Object input) {
        return switch (input) {
            case String s -> {
                counter = counter + 1;
                yield s.length();
            }
            default -> -1;
        };
    }
}
"#;

fn compile_to_jar(
    scratch: &ScratchDir,
    subdir: &str,
    release: &str,
    file_name: &str,
    source: &str,
) -> (Vec<u8>, PathBuf) {
    let src_dir = scratch.path().join(format!("{subdir}/src/p2"));
    let cls_dir = scratch.path().join(format!("{subdir}/orig"));
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();
    let java_path = src_dir.join(file_name);
    fs::write(&java_path, source).unwrap();
    let out = Command::new(java_tool("javac"))
        .args(["--release", release, "-d"])
        .arg(&cls_dir)
        .arg(&java_path)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "javac {file_name} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in fs::read_dir(cls_dir.join("p2")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("class") {
            let name = format!("p2/{}", path.file_name().unwrap().to_str().unwrap());
            entries.push((name, fs::read(&path).unwrap()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_bytes(), b.as_slice()))
        .collect();
    (store_jar(&refs), cls_dir)
}

fn run_java(classpath: &Path, main_class: &str) -> String {
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg(main_class)
        .output()
        .expect("java runs");
    assert!(
        out.status.success(),
        "java {main_class} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn decompile_tree_and_verify(
    scratch: &ScratchDir,
    subdir: &str,
    jar_bytes: Vec<u8>,
    orig_cls_dir: &Path,
    release: u16,
    target: SourceTarget,
    main_class: &str,
) -> Vec<(String, String)> {
    let snapshot = open_snapshot(jar_bytes);
    let mut env =
        class_source_request(&snapshot, "p2/Host", EnvironmentPolicy::PlainJar).environment;
    env.profile.java_release = release;
    let request = SourceTreeRequest {
        source_target: target,
        environment: env,
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: Some(task_limits(&[]).unwrap()),
        style: EmissionStyle::Ergonomic,
    };
    let out_dir = scratch.path().join(format!("{subdir}/decompiled"));
    let mut budget = bulk_budget(&[]).unwrap();
    let report = Engine::new()
        .export_source_tree(slice::from_ref(&snapshot), &request, &out_dir, &mut budget)
        .expect("export_source_tree runs");
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "source_tree did not complete: {:?}",
        report.execution
    );

    let mut emitted = Vec::new();
    let mut java_files = Vec::new();
    for entry in fs::read_dir(out_dir.join("sources/p2")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("java") {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let text = fs::read_to_string(&path).unwrap();
            assert!(
                !text.contains("// @bytecode"),
                "{name} unexpectedly contains fallback quote:\n{text}"
            );
            emitted.push((name, text));
            java_files.push(path);
        }
    }
    java_files.sort();
    emitted.sort_by(|a, b| a.0.cmp(&b.0));

    let recomp_dir = scratch.path().join(format!("{subdir}/recomp"));
    fs::create_dir_all(&recomp_dir).unwrap();
    let release_str = release.to_string();
    let c = Command::new(java_tool("javac"))
        .args(["--release", &release_str, "-d"])
        .arg(&recomp_dir)
        .args(&java_files)
        .output()
        .expect("javac runs");
    assert!(
        c.status.success(),
        "recompilation failed for {main_class}:\n{}\nsources:\n{emitted:#?}",
        String::from_utf8_lossy(&c.stderr)
    );

    let orig_out = run_java(orig_cls_dir, main_class);
    let recomp_out = run_java(&recomp_dir, main_class);
    assert_eq!(recomp_out, orig_out, "behavioral mismatch for {main_class}");
    emitted
}

#[test]
fn java17_generalized_record_projects_and_rejects_overridden_equals() {
    let scratch = ScratchDir::new("p2-record");
    let (jar, orig_dir) =
        compile_to_jar(&scratch, "metric", "17", "MetricRecord.java", RECORD_SOURCE);
    let emitted = decompile_tree_and_verify(
        &scratch,
        "metric",
        jar,
        &orig_dir,
        17,
        SourceTarget::JAVA_17,
        "p2.MetricRecord",
    );
    let [(_, text)] = emitted.as_slice() else {
        panic!("expected one emitted record file, got {:?}", emitted);
    };
    assert!(
        text.contains("import java.io.Serializable;")
            && text.contains(
                "public record MetricRecord(java.lang.String label, int score, int[] tags) implements Serializable"
            ),
        "expected full record header with fail-closed component scope under implements:\n{text}"
    );
    assert!(
        text.contains("public MetricRecord(java.lang.String label, int score, int[] tags)"),
        "expected custom canonical constructor with component names:\n{text}"
    );
    assert!(
        !text.contains("super();"),
        "custom canonical record constructor must not emit super():\n{text}"
    );

    // Negative counterexample: overridden `equals` must refuse record projection cleanly.
    let (neg_jar, _) = compile_to_jar(
        &scratch,
        "neg-eq",
        "17",
        "CustomEq.java",
        RECORD_OVERRIDE_EQUALS_NEGATIVE,
    );
    let snapshot = open_snapshot(neg_jar);
    let mut req = class_source_request(&snapshot, "p2/CustomEq", EnvironmentPolicy::PlainJar);
    req.source_target = SourceTarget::JAVA_17;
    req.environment.profile.java_release = 17;
    let OperationOutcome::Performed(report) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &req,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("request valid")
    else {
        panic!("expected Performed");
    };
    assert!(
        !common::non_comment_text(&report.text).contains("record CustomEq("),
        "overridden equals() must refuse record header:\n{}",
        report.text
    );
}

#[test]
fn java17_sealed_interface_folds_final_and_non_sealed_nested_subtypes() {
    let scratch = ScratchDir::new("p2-sealed");
    let (jar, orig_dir) = compile_to_jar(
        &scratch,
        "sealed",
        "17",
        "SealedShape.java",
        SEALED_INTERFACE_SOURCE,
    );
    let emitted = decompile_tree_and_verify(
        &scratch,
        "sealed",
        jar,
        &orig_dir,
        17,
        SourceTarget::JAVA_17,
        "p2.SealedShape",
    );
    assert_eq!(
        emitted.len(),
        1,
        "nested sealed subtypes must fold into SealedShape.java without standalone files: {:?}",
        emitted.iter().map(|(n, _)| n).collect::<Vec<_>>()
    );
    let text = &emitted[0].1;
    assert!(
        text.contains(
            "public sealed interface SealedShape permits SealedShape.Circle, SealedShape.Rect"
        ),
        "expected sealed interface header with nested permits:\n{text}"
    );
    assert!(
        text.contains("public static final class Circle"),
        "expected nested final Circle:\n{text}"
    );
    assert!(
        text.contains("public static non-sealed class Rect"),
        "expected nested non-sealed Rect:\n{text}"
    );

    // Adversarial check: javac --release 17 MUST reject an unpermitted direct implementor.
    let recomp_dir = scratch.path().join("sealed/recomp");
    let intruder = scratch.path().join("sealed/Intruder.java");
    fs::write(
        &intruder,
        "package p2; public final class Intruder implements SealedShape { public double area() { return 0.0; } }\n",
    )
    .unwrap();
    let reject = Command::new(java_tool("javac"))
        .args(["--release", "17", "-XDrawDiagnostics", "-cp"])
        .arg(&recomp_dir)
        .arg("-d")
        .arg(&recomp_dir)
        .arg(&intruder)
        .output()
        .expect("javac runs");
    let stderr = String::from_utf8_lossy(&reject.stderr);
    assert!(
        !reject.status.success() && stderr.contains("compiler.err.cant.inherit.from.sealed"),
        "javac must reject unpermitted subclass of emitted SealedShape:\n{stderr}"
    );
}

#[test]
fn java21_multi_arm_guarded_pattern_switch_recovers_and_rejects_side_effects() {
    let scratch = ScratchDir::new("p2-switch");
    let (jar, orig_dir) = compile_to_jar(
        &scratch,
        "router",
        "21",
        "SwitchRouter.java",
        PATTERN_SWITCH_SOURCE,
    );
    let emitted = decompile_tree_and_verify(
        &scratch,
        "router",
        jar,
        &orig_dir,
        21,
        SourceTarget::JAVA_21,
        "p2.SwitchRouter",
    );
    let text = &emitted[0].1;
    assert!(
        text.contains("case null -> \"null\";")
            && text.contains("when")
            && text.contains("||")
            && text.contains("case int[]"),
        "expected multi-arm guarded pattern switch:\n{text}"
    );

    // Metamorphic check: rename class, method, labels, and swap constant strings.
    let morphed = PATTERN_SWITCH_SOURCE
        .replace("SwitchRouter", "AltRouter21")
        .replace("describe", "classify")
        .replace("tiny:", "sm:")
        .replace("nonpos:", "le0:");
    let (morph_jar, morph_orig) =
        compile_to_jar(&scratch, "morph", "21", "AltRouter21.java", &morphed);
    decompile_tree_and_verify(
        &scratch,
        "morph",
        morph_jar,
        &morph_orig,
        21,
        SourceTarget::JAVA_21,
        "p2.AltRouter21",
    );

    // Negative counterexample: side-effecting `putstatic` inside switch arm MUST be refused.
    let (neg_jar, _) = compile_to_jar(
        &scratch,
        "neg-side-effect",
        "21",
        "GuardSideEffect.java",
        PATTERN_SWITCH_SIDE_EFFECT_NEGATIVE,
    );
    let snapshot = open_snapshot(neg_jar);
    let mut req =
        class_source_request(&snapshot, "p2/GuardSideEffect", EnvironmentPolicy::PlainJar);
    req.source_target = SourceTarget::JAVA_21;
    req.environment.profile.java_release = 21;
    let OperationOutcome::Performed(report) = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &req,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("request valid")
    else {
        panic!("expected Performed");
    };
    assert!(
        !common::non_comment_text(&report.text).contains("return switch"),
        "side-effecting switch arm must refuse pure expression projection:\n{}",
        report.text
    );
}

#[test]
fn java17_package_private_record_constructor_visibilities_roundtrip_both_styles() {
    let scratch = ScratchDir::new("p2-pkg-record-vis");
    let src_dir = scratch.path().join("pkgrec/src/p2pkg");
    let orig_dir = scratch.path().join("pkgrec/orig");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&orig_dir).unwrap();

    let sources = [
        (
            "Entry.java",
            r#"package p2pkg;

record Entry(int id) {
    public Entry(int id) {
        this.id = id;
    }
}
"#,
        ),
        (
            "Plain.java",
            r#"package p2pkg;

record Plain(int id) {}
"#,
        ),
        (
            "Checked.java",
            r#"package p2pkg;

record Checked(int id) {
    Checked(int id) {
        if (id < 0) {
            throw new IllegalArgumentException("neg:" + id);
        }
        this.id = id;
    }
}
"#,
        ),
        (
            "ProtectedCtor.java",
            r#"package p2pkg;

record ProtectedCtor(int id) {
    protected ProtectedCtor(int id) {
        this.id = id;
    }
}
"#,
        ),
        (
            "Driver.java",
            r#"package p2pkg;

public class Driver {
    public static void main(String[] args) {
        Entry e = new Entry(7);
        Plain p = new Plain(8);
        Checked c = new Checked(9);
        ProtectedCtor pr = new ProtectedCtor(10);
        String bad;
        try {
            new Checked(-1);
            bad = "none";
        } catch (IllegalArgumentException ex) {
            bad = ex.getMessage();
        }
        System.out.println(
            "entry=" + e.id() + ":" + Entry.class.isRecord()
                + ":" + Entry.class.getConstructors().length
                + ":" + Entry.class.getDeclaredConstructors().length
                + "|plain=" + p.id() + ":" + Plain.class.isRecord()
                + ":" + Plain.class.getConstructors().length
                + ":" + Plain.class.getDeclaredConstructors().length
                + "|checked=" + c.id() + ":" + Checked.class.isRecord()
                + ":" + Checked.class.getConstructors().length
                + ":" + Checked.class.getDeclaredConstructors().length
                + ":" + bad
                + "|prot=" + pr.id() + ":" + ProtectedCtor.class.isRecord()
                + ":" + ProtectedCtor.class.getConstructors().length
                + ":" + java.lang.reflect.Modifier.isProtected(
                    ProtectedCtor.class.getDeclaredConstructors()[0].getModifiers()
                )
        );
    }
}
"#,
        ),
    ];

    let mut java_paths = Vec::new();
    for (name, content) in sources {
        let p = src_dir.join(name);
        fs::write(&p, content).unwrap();
        java_paths.push(p);
    }
    let out = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&orig_dir)
        .args(&java_paths)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in fs::read_dir(orig_dir.join("p2pkg")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let name = format!("p2pkg/{}", path.file_name().unwrap().to_str().unwrap());
            entries.push((name, fs::read(&path).unwrap()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_bytes(), b.as_slice()))
        .collect();
    let jar = store_jar(&refs);
    let orig_stdout = run_java(&orig_dir, "p2pkg.Driver");
    assert_eq!(
        orig_stdout.trim(),
        "entry=7:true:1:1|plain=8:true:0:1|checked=9:true:0:1:neg:-1|prot=10:true:0:true"
    );

    for (tag, style) in [
        ("canonical", EmissionStyle::Canonical),
        ("ergonomic", EmissionStyle::Ergonomic),
    ] {
        let snapshot = open_snapshot(jar.clone());
        let mut env = class_source_request(&snapshot, "p2pkg/Driver", EnvironmentPolicy::PlainJar)
            .environment;
        env.profile.java_release = 17;
        let request = SourceTreeRequest {
            source_target: SourceTarget::JAVA_17,
            environment: env,
            copy_resources: false,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers: 1,
            class_limits: Some(task_limits(&[]).unwrap()),
            style,
        };
        let out_dir = scratch.path().join(format!("out_{tag}"));
        let mut budget = bulk_budget(&[]).unwrap();
        let report = Engine::new()
            .export_source_tree(slice::from_ref(&snapshot), &request, &out_dir, &mut budget)
            .expect("export_source_tree runs");
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{tag}: did not complete: {:?}",
            report.execution
        );

        let entry_src = fs::read_to_string(out_dir.join("sources/p2pkg/Entry.java")).unwrap();
        let plain_src = fs::read_to_string(out_dir.join("sources/p2pkg/Plain.java")).unwrap();
        let checked_src = fs::read_to_string(out_dir.join("sources/p2pkg/Checked.java")).unwrap();
        let prot_src =
            fs::read_to_string(out_dir.join("sources/p2pkg/ProtectedCtor.java")).unwrap();

        assert!(
            entry_src.contains("record Entry(int id)")
                && !entry_src.contains("public record Entry")
                && entry_src.contains("    public Entry(int id)"),
            "{tag} Entry:\n{entry_src}"
        );
        assert!(
            plain_src.contains("record Plain(int id)")
                && !plain_src.contains("public record Plain")
                && !plain_src.contains("    Plain(int id)")
                && !plain_src.contains("    public Plain(int id)"),
            "{tag} Plain:\n{plain_src}"
        );
        assert!(
            checked_src.contains("record Checked(int id)")
                && checked_src.contains("    Checked(int id)")
                && !checked_src.contains("public Checked("),
            "{tag} Checked:\n{checked_src}"
        );
        assert!(
            prot_src.contains("record ProtectedCtor(int id)")
                && prot_src.contains("    protected ProtectedCtor(int id)"),
            "{tag} ProtectedCtor:\n{prot_src}"
        );

        let mut recomp_files = Vec::new();
        for entry in fs::read_dir(out_dir.join("sources/p2pkg")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) == Some("java") {
                recomp_files.push(path);
            }
        }
        recomp_files.sort();
        let recomp_dir = scratch.path().join(format!("recomp_{tag}"));
        fs::create_dir_all(&recomp_dir).unwrap();
        let c = Command::new(java_tool("javac"))
            .args(["--release", "17", "-d"])
            .arg(&recomp_dir)
            .args(&recomp_files)
            .output()
            .expect("javac runs");
        assert!(
            c.status.success(),
            "{tag} recomp failed:\n{}",
            String::from_utf8_lossy(&c.stderr)
        );
        assert_eq!(run_java(&recomp_dir, "p2pkg.Driver"), orig_stdout, "{tag}");
    }
}

type CompiledJarFixture = (Vec<u8>, PathBuf, Vec<(String, Vec<u8>)>);

/// Compile one or more Java source files under `package_dir` with `javac --release <release>` and
/// return `(jar_bytes, compiled_classes_dir, entries)`.
fn compile_package_to_jar(
    scratch: &ScratchDir,
    subdir: &str,
    release: &str,
    package_dir: &str,
    sources: &[(&str, &str)],
) -> CompiledJarFixture {
    let src_dir = scratch.path().join(format!("{subdir}/src/{package_dir}"));
    let orig_dir = scratch.path().join(format!("{subdir}/orig"));
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&orig_dir).unwrap();
    let mut java_paths = Vec::with_capacity(sources.len());
    for (file_name, text) in sources {
        let p = src_dir.join(file_name);
        fs::write(&p, text).unwrap();
        java_paths.push(p);
    }
    let out = Command::new(java_tool("javac"))
        .args(["--release", release, "-d"])
        .arg(&orig_dir)
        .args(&java_paths)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "{subdir}: javac --release {release} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut entries = Vec::new();
    for entry in fs::read_dir(orig_dir.join(package_dir)).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let name = format!(
                "{package_dir}/{}",
                path.file_name().unwrap().to_str().unwrap()
            );
            entries.push((name, fs::read(&path).unwrap()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_bytes(), b.as_slice()))
        .collect();
    let jar = store_jar(&refs);
    (jar, orig_dir, entries)
}

fn export_jar_tree(
    jar: Vec<u8>,
    probe_class: &str,
    target: SourceTarget,
    out_dir: &Path,
) -> SourceTreeManifest {
    let snapshot = open_snapshot(jar);
    let mut env =
        class_source_request(&snapshot, probe_class, EnvironmentPolicy::PlainJar).environment;
    env.profile.java_release = target.java_release();
    let request = SourceTreeRequest {
        source_target: target,
        environment: env,
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: Some(task_limits(&[]).unwrap()),
        style: EmissionStyle::Canonical,
    };
    let mut budget = bulk_budget(&[]).unwrap();
    let report = Engine::new()
        .export_source_tree(slice::from_ref(&snapshot), &request, out_dir, &mut budget)
        .expect("export_source_tree succeeds");
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "export_source_tree did not complete: {:?}",
        report.execution
    );
    report
}

fn recompile_exported_package(
    out_dir: &Path,
    package_dir: &str,
    release: &str,
    recomp_dir: &Path,
    stage: &str,
) {
    fs::create_dir_all(recomp_dir).unwrap();
    let mut java_files = Vec::new();
    for entry in fs::read_dir(out_dir.join("sources").join(package_dir)).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("java") {
            java_files.push(path);
        }
    }
    java_files.sort();
    assert!(!java_files.is_empty(), "{stage}: no .java files exported");
    let out = Command::new(java_tool("javac"))
        .args(["--release", release, "-d"])
        .arg(recomp_dir)
        .args(&java_files)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "{stage}: javac --release {release} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn class_cp_end_offset(bytes: &[u8]) -> usize {
    let cp_count = u16::from_be_bytes([bytes[8], bytes[9]]) as usize;
    let mut pos = 10usize;
    let mut idx = 1usize;
    while idx < cp_count {
        let tag = bytes[pos];
        pos += 1;
        match tag {
            1 => {
                let len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                pos += 2 + len;
            }
            7 | 8 | 16 | 19 | 20 => pos += 2,
            15 => pos += 3,
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => pos += 4,
            5 | 6 => {
                pos += 8;
                idx += 1;
            }
            other => panic!("unexpected CP tag {other}"),
        }
        idx += 1;
    }
    pos
}

/// Rewrite a classfile's `NestHost` attribute to point at a freshly appended `CONSTANT_Class` for
/// `new_host_internal` without hardcoded CP numbers or offsets.
fn rewrite_nest_host(bytes: &[u8], new_host_internal: &[u8]) -> Vec<u8> {
    let mut budget = task_budget(&[]).unwrap();
    let facts = jarde_reader::classfile::class_facts(bytes, &mut budget).expect("class_facts");
    let nest_host = facts
        .attributes
        .iter()
        .find(|attr| attr.name.raw().0 == b"NestHost")
        .expect("NestHost present");
    let content_at = nest_host.content_span.start as usize;
    let cp_count = u16::from_be_bytes([bytes[8], bytes[9]]);
    let cp_end = class_cp_end_offset(bytes);

    let utf8_idx = cp_count;
    let class_idx = cp_count + 1;
    let mut extra_cp = Vec::new();
    extra_cp.push(1u8); // CONSTANT_Utf8
    extra_cp.extend_from_slice(&(new_host_internal.len() as u16).to_be_bytes());
    extra_cp.extend_from_slice(new_host_internal);
    extra_cp.push(7u8); // CONSTANT_Class
    extra_cp.extend_from_slice(&utf8_idx.to_be_bytes());

    let mut out = Vec::with_capacity(bytes.len() + extra_cp.len());
    out.extend_from_slice(&bytes[..8]);
    out.extend_from_slice(&(cp_count + 2).to_be_bytes());
    out.extend_from_slice(&bytes[10..cp_end]);
    out.extend_from_slice(&extra_cp);
    out.extend_from_slice(&bytes[cp_end..]);
    let shifted_content_at = content_at + extra_cp.len();
    out[shifted_content_at..shifted_content_at + 2].copy_from_slice(&class_idx.to_be_bytes());
    out
}

/// Remove `target_internal` from a root classfile's `NestMembers` attribute by rewriting its
/// entry list (preserving valid classfile attribute length).
fn remove_from_nest_members(bytes: &[u8], target_internal: &[u8]) -> Vec<u8> {
    let mut budget = task_budget(&[]).unwrap();
    let facts = jarde_reader::classfile::class_facts(bytes, &mut budget).expect("class_facts");
    let nm_attr = facts
        .attributes
        .iter()
        .find(|attr| attr.name.raw().0 == b"NestMembers")
        .expect("NestMembers present");
    let span_start = nm_attr.span.start as usize;
    let content_start = nm_attr.content_span.start as usize;
    let span_end = span_start + nm_attr.span.length as usize;
    let count = u16::from_be_bytes([bytes[content_start], bytes[content_start + 1]]) as usize;
    let mut kept = Vec::new();
    for i in 0..count {
        let idx = u16::from_be_bytes([
            bytes[content_start + 2 + i * 2],
            bytes[content_start + 2 + i * 2 + 1],
        ]);
        let name = jarde_reader::classfile::cp_class_name(&facts.constant_pool, idx).unwrap();
        if name.0 != target_internal {
            kept.push(idx);
        }
    }
    assert_eq!(kept.len(), count - 1, "target must exist in NestMembers");
    let new_len = (2 + kept.len() * 2) as u32;
    let mut replacement = Vec::with_capacity(6 + new_len as usize);
    replacement.extend_from_slice(&bytes[span_start..span_start + 2]); // attr_name_index
    replacement.extend_from_slice(&new_len.to_be_bytes());
    replacement.extend_from_slice(&(kept.len() as u16).to_be_bytes());
    for idx in kept {
        replacement.extend_from_slice(&idx.to_be_bytes());
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[..span_start]);
    out.extend_from_slice(&replacement);
    out.extend_from_slice(&bytes[span_end..]);
    out
}

#[test]
fn java17_21_static_nested_records_fold_across_visibilities_constructors_empty_and_sealed() {
    const SINGLE_HOST_SRC: &str = r#"package p2nest;

public class SingleHost {
    public record Pair(int a, String b) {}

    public static Pair make(int a, String b) {
        return new Pair(a, b);
    }

    public static void main(String[] args) {
        Pair p = make(7, "ok");
        System.out.println(
            p.a() + ":" + p.b()
                + "|rec=" + Pair.class.isRecord()
                + "|ctors=" + Pair.class.getConstructors().length
                + "|str=" + p
        );
    }
}
"#;

    const SINGLE_EMPTY_SRC: &str = r#"package p2nest;

public class SingleEmptyHost {
    public record Empty() {}

    public static Empty make() {
        return new Empty();
    }

    public static void main(String[] args) {
        Empty e = make();
        System.out.println(
            "empty=" + e
                + "|rec=" + Empty.class.isRecord()
                + "|comps=" + Empty.class.getRecordComponents().length
                + "|ctors=" + Empty.class.getConstructors().length
        );
    }
}
"#;

    const ALL_VIS_HOST_SRC: &str = r#"package p2nest;

import java.lang.reflect.Modifier;

public class AllVisHost {
    public record PubRec(int a) {}
    protected record ProtRec(int a) {}
    record PkgRec(int a) {}
    private record PrivRec(int a) {}

    private record PrivPubCtor(int a) {
        public PrivPubCtor(int a) {
            this.a = a;
        }
    }

    record PkgPubCtor(int a) {
        public PkgPubCtor(int a) {
            this.a = a;
        }
    }

    protected record ProtPubCtor(int a) {
        public ProtPubCtor(int a) {
            this.a = a;
        }
    }

    private record PrivCompact(int a) {
        private PrivCompact {
            if (a < 0) {
                a = 0;
            }
        }
    }

    public record Validated(String label, int n) {
        public Validated {
            if (label == null) {
                throw new IllegalArgumentException("null");
            }
            if (n < 0) {
                n = -n;
            }
        }
    }

    public record Empty() {}

    static String describe(Class<?> c) {
        int m = c.getModifiers();
        int cm = c.getDeclaredConstructors()[0].getModifiers();
        return c.getSimpleName()
            + ":" + c.isRecord()
            + ":pub=" + Modifier.isPublic(m)
            + ":prot=" + Modifier.isProtected(m)
            + ":priv=" + Modifier.isPrivate(m)
            + ":pubCtors=" + c.getConstructors().length
            + ":ctorMod=" + cm;
    }

    public static void main(String[] args) {
        PubRec pub = new PubRec(1);
        ProtRec prot = new ProtRec(2);
        PkgRec pkg = new PkgRec(3);
        PrivRec priv = new PrivRec(4);
        PrivPubCtor pp = new PrivPubCtor(5);
        PkgPubCtor kp = new PkgPubCtor(6);
        ProtPubCtor prp = new ProtPubCtor(7);
        PrivCompact pc = new PrivCompact(-9);
        Validated v = new Validated("hi", -3);
        Empty e = new Empty();
        String err;
        try {
            new Validated(null, 1);
            err = "none";
        } catch (IllegalArgumentException ex) {
            err = ex.getMessage();
        }
        System.out.println(
            pub.a() + "," + prot.a() + "," + pkg.a() + "," + priv.a()
                + "," + pp.a() + "," + kp.a() + "," + prp.a()
                + "," + pc.a() + "," + v.label() + ":" + v.n() + "," + e + "," + err
                + "|" + describe(PubRec.class)
                + "|" + describe(ProtRec.class)
                + "|" + describe(PkgRec.class)
                + "|" + describe(PrivRec.class)
                + "|" + describe(PrivPubCtor.class)
                + "|" + describe(PkgPubCtor.class)
                + "|" + describe(ProtPubCtor.class)
                + "|" + describe(PrivCompact.class)
                + "|" + describe(Validated.class)
                + "|" + describe(Empty.class)
        );
    }
}
"#;

    const SEALED_RECORD_SRC: &str = r#"package p2nest;

public sealed interface SealedExpr permits SealedExpr.Lit, SealedExpr.Sum {
    int eval();

    record Lit(int v) implements SealedExpr {
        public int eval() {
            return v;
        }
    }

    record Sum(int left, int right) implements SealedExpr {
        public int eval() {
            return left + right;
        }
    }

    static void main(String[] args) {
        SealedExpr a = new Lit(10);
        SealedExpr b = new Sum(4, 9);
        Class<?>[] p = SealedExpr.class.getPermittedSubclasses();
        System.out.println(
            "eval=" + a.eval() + "," + b.eval()
                + "|sealed=" + SealedExpr.class.isSealed()
                + "|permits=" + (p == null ? -1 : p.length)
                + "|recs=" + Lit.class.isRecord() + "," + Sum.class.isRecord()
        );
    }
}
"#;

    const METAMORPHIC_SRC: &str = r#"package p2meta;

public class RenamedContainer {
    private record TokenVault(long stamp, String key, int[] weights) {
        public TokenVault {
            if (stamp < 0L) {
                stamp = 0L;
            }
        }
    }

    public record Marker() {}

    public static void main(String[] args) {
        TokenVault tv = new TokenVault(-11L, "k9", new int[]{3, 8});
        Marker m = new Marker();
        System.out.println(
            tv.stamp() + ":" + tv.key() + ":" + tv.weights().length
                + "|m=" + m
                + "|pubCtors=" + TokenVault.class.getConstructors().length
                + "|rec=" + TokenVault.class.isRecord() + "," + Marker.class.isRecord()
        );
    }
}
"#;

    let scratch = ScratchDir::new("p2-nested-records-e2e");

    for (release, target) in [("17", SourceTarget::JAVA_17), ("21", SourceTarget::JAVA_21)] {
        // 1. Single nested record (`SingleHost$Pair`) -> FoldedIntoOwner, zero standalone file.
        let (single_jar, single_orig, _) = compile_package_to_jar(
            &scratch,
            &format!("single_{release}"),
            release,
            "p2nest",
            &[("SingleHost.java", SINGLE_HOST_SRC)],
        );
        let single_expected = run_java(&single_orig, "p2nest.SingleHost");
        let single_out = scratch.path().join(format!("single_out_{release}"));
        let single_report = export_jar_tree(single_jar, "p2nest/SingleHost", target, &single_out);
        assert!(
            single_report.units.iter().any(|u| {
                u.declared_class.raw().0 == b"p2nest/SingleHost$Pair"
                    && matches!(
                        &u.outcome,
                        SourceUnitOutcome::FoldedIntoOwner { owner_path, .. }
                            if owner_path == "sources/p2nest/SingleHost.java"
                    )
            }),
            "release {release}: Pair must be FoldedIntoOwner: {:?}",
            single_report.units
        );
        assert!(
            !single_out
                .join("sources/p2nest/SingleHost$Pair.java")
                .exists(),
            "folded Pair must have no standalone file"
        );
        let single_src =
            fs::read_to_string(single_out.join("sources/p2nest/SingleHost.java")).unwrap();
        assert!(
            single_src.contains("public record Pair(int a, java.lang.String b)")
                && !single_src.contains("static record Pair"),
            "release {release} SingleHost:\n{single_src}"
        );
        let single_recomp = scratch.path().join(format!("single_recomp_{release}"));
        recompile_exported_package(&single_out, "p2nest", release, &single_recomp, "single");
        assert_eq!(
            run_java(&single_recomp, "p2nest.SingleHost"),
            single_expected
        );

        // 2. Single 0-component nested record (`SingleEmptyHost$Empty`) -> MUST route via MemberFold!
        let (empty_jar, empty_orig, _) = compile_package_to_jar(
            &scratch,
            &format!("empty_{release}"),
            release,
            "p2nest",
            &[("SingleEmptyHost.java", SINGLE_EMPTY_SRC)],
        );
        let empty_expected = run_java(&empty_orig, "p2nest.SingleEmptyHost");
        let empty_out = scratch.path().join(format!("empty_out_{release}"));
        let empty_report = export_jar_tree(empty_jar, "p2nest/SingleEmptyHost", target, &empty_out);
        assert!(
            empty_report.units.iter().any(|u| {
                u.declared_class.raw().0 == b"p2nest/SingleEmptyHost$Empty"
                    && matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
            }),
            "release {release}: Empty must be FoldedIntoOwner: {:?}",
            empty_report.units
        );
        assert!(
            !empty_out
                .join("sources/p2nest/SingleEmptyHost$Empty.java")
                .exists()
        );
        let empty_src =
            fs::read_to_string(empty_out.join("sources/p2nest/SingleEmptyHost.java")).unwrap();
        assert!(
            empty_src.contains("public record Empty()")
                && !empty_src.contains("extends java.lang.Record"),
            "release {release} SingleEmptyHost:\n{empty_src}"
        );
        let empty_recomp = scratch.path().join(format!("empty_recomp_{release}"));
        recompile_exported_package(&empty_out, "p2nest", release, &empty_recomp, "empty");
        assert_eq!(
            run_java(&empty_recomp, "p2nest.SingleEmptyHost"),
            empty_expected
        );

        // 3. Multi-sibling all-4-visibilities + explicit wider ctors + compact ctors + Empty.
        let (vis_jar, vis_orig, _) = compile_package_to_jar(
            &scratch,
            &format!("allvis_{release}"),
            release,
            "p2nest",
            &[("AllVisHost.java", ALL_VIS_HOST_SRC)],
        );
        let vis_expected = run_java(&vis_orig, "p2nest.AllVisHost");
        let vis_out = scratch.path().join(format!("allvis_out_{release}"));
        let vis_report = export_jar_tree(vis_jar, "p2nest/AllVisHost", target, &vis_out);
        for nested in [
            "PubRec",
            "ProtRec",
            "PkgRec",
            "PrivRec",
            "PrivPubCtor",
            "PkgPubCtor",
            "ProtPubCtor",
            "PrivCompact",
            "Validated",
            "Empty",
        ] {
            let bin = format!("p2nest/AllVisHost${nested}");
            assert!(
                vis_report.units.iter().any(|u| {
                    u.declared_class.raw().0 == bin.as_bytes()
                        && matches!(
                            &u.outcome,
                            SourceUnitOutcome::FoldedIntoOwner { owner_path, .. }
                                if owner_path == "sources/p2nest/AllVisHost.java"
                        )
                }),
                "release {release}: {bin} must be FoldedIntoOwner"
            );
            assert!(!vis_out.join(format!("sources/{bin}.java")).exists());
        }
        let vis_src = fs::read_to_string(vis_out.join("sources/p2nest/AllVisHost.java")).unwrap();
        for expected_snippet in [
            "    public record PubRec(int a) {",
            "    protected record ProtRec(int a) {",
            "    record PkgRec(int a) {",
            "    private record PrivRec(int a) {",
            "    private record PrivPubCtor(int a) {",
            "        public PrivPubCtor(int a) {",
            "    record PkgPubCtor(int a) {",
            "        public PkgPubCtor(int a) {",
            "    protected record ProtPubCtor(int a) {",
            "        public ProtPubCtor(int a) {",
            "    private record PrivCompact(int a) {",
            "        private PrivCompact(int a) {",
            "    public record Validated(java.lang.String label, int n) {",
            "    public record Empty() {",
        ] {
            assert!(
                vis_src.contains(expected_snippet),
                "release {release} missing `{expected_snippet}` in:\n{vis_src}"
            );
        }
        assert!(!vis_src.contains("static record "));
        let vis_recomp = scratch.path().join(format!("allvis_recomp_{release}"));
        recompile_exported_package(&vis_out, "p2nest", release, &vis_recomp, "allvis");
        assert_eq!(run_java(&vis_recomp, "p2nest.AllVisHost"), vis_expected);

        // 4. `sealed interface` with nested `record` subtypes (`permits` + `implements` + FoldedIntoOwner).
        let (sealed_jar, sealed_orig, _) = compile_package_to_jar(
            &scratch,
            &format!("sealed_{release}"),
            release,
            "p2nest",
            &[("SealedExpr.java", SEALED_RECORD_SRC)],
        );
        let sealed_expected = run_java(&sealed_orig, "p2nest.SealedExpr");
        let sealed_out = scratch.path().join(format!("sealed_out_{release}"));
        let sealed_report = export_jar_tree(sealed_jar, "p2nest/SealedExpr", target, &sealed_out);
        for nested in ["Lit", "Sum"] {
            let bin = format!("p2nest/SealedExpr${nested}");
            assert!(
                sealed_report.units.iter().any(|u| {
                    u.declared_class.raw().0 == bin.as_bytes()
                        && matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
                }),
                "release {release}: {bin} must be FoldedIntoOwner"
            );
            assert!(!sealed_out.join(format!("sources/{bin}.java")).exists());
        }
        let sealed_src =
            fs::read_to_string(sealed_out.join("sources/p2nest/SealedExpr.java")).unwrap();
        assert!(
            sealed_src.contains(
                "public sealed interface SealedExpr permits SealedExpr.Lit, SealedExpr.Sum"
            ) && sealed_src.contains("public record Lit(int v) implements p2nest.SealedExpr")
                && sealed_src.contains(
                    "public record Sum(int left, int right) implements p2nest.SealedExpr"
                ),
            "release {release} SealedExpr:\n{sealed_src}"
        );
        let sealed_recomp = scratch.path().join(format!("sealed_recomp_{release}"));
        recompile_exported_package(&sealed_out, "p2nest", release, &sealed_recomp, "sealed");
        assert_eq!(
            run_java(&sealed_recomp, "p2nest.SealedExpr"),
            sealed_expected
        );
    }

    // 5. Metamorphic rename/reorder variant (different package, names, component order & types).
    let (meta_jar, meta_orig, _) = compile_package_to_jar(
        &scratch,
        "meta",
        "17",
        "p2meta",
        &[("RenamedContainer.java", METAMORPHIC_SRC)],
    );
    let meta_expected = run_java(&meta_orig, "p2meta.RenamedContainer");
    let meta_out = scratch.path().join("meta_out");
    let meta_report = export_jar_tree(
        meta_jar,
        "p2meta/RenamedContainer",
        SourceTarget::JAVA_17,
        &meta_out,
    );
    assert!(
        meta_report
            .units
            .iter()
            .filter(|u| matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. }))
            .count()
            == 2
    );
    let meta_recomp = scratch.path().join("meta_recomp");
    recompile_exported_package(&meta_out, "p2meta", "17", &meta_recomp, "meta");
    assert_eq!(
        run_java(&meta_recomp, "p2meta.RenamedContainer"),
        meta_expected
    );
}

#[test]
fn java17_nested_record_negative_counterexamples_refuse_and_isolate_siblings() {
    const PAIR_HOST: &str = r#"package p2neg;

public class PairHost {
    public record Pair(int a, int b) {}
}
"#;

    const LOCAL_HOST: &str = r#"package p2neg;

public class LocalHost {
    public static int run() {
        record LocalRec(int x) {}
        return new LocalRec(5).x();
    }
}
"#;

    const SIBLING_HOST: &str = r#"package p2neg;

public class SiblingHost {
    public static class GoodHelper {
        public static int one() {
            return 1;
        }
    }

    public record BadRec(int a) {
        @Override
        public boolean equals(Object other) {
            return false;
        }
    }

    public static void main(String[] args) {
        System.out.println("helper=" + GoodHelper.one());
    }
}
"#;

    let scratch = ScratchDir::new("p2-nested-records-neg");
    let (pair_jar, _, pair_entries) = compile_package_to_jar(
        &scratch,
        "pair",
        "17",
        "p2neg",
        &[("PairHost.java", PAIR_HOST)],
    );
    let host_bytes = pair_entries
        .iter()
        .find(|(n, _)| n == "p2neg/PairHost.class")
        .unwrap()
        .1
        .clone();
    let pair_bytes = pair_entries
        .iter()
        .find(|(n, _)| n == "p2neg/PairHost$Pair.class")
        .unwrap()
        .1
        .clone();

    let present_class = |jar: Vec<u8>, internal: &str| {
        let snap = open_snapshot(jar);
        let mut req = class_source_request(&snap, internal, EnvironmentPolicy::PlainJar);
        req.source_target = SourceTarget::JAVA_17;
        req.environment.profile.java_release = 17;
        let mut b = task_budget(&[]).unwrap();
        match Engine::new()
            .class_source_with_evidence(
                slice::from_ref(&snap),
                &req,
                &RecoveryEvidenceRequest::all(),
                &mut b,
            )
            .expect("request valid")
        {
            OperationOutcome::Performed(r) => r,
            other => panic!("expected Performed for {internal}, got {other:?}"),
        }
    };

    // 1. Standalone `class_source("p2neg/PairHost$Pair")` MUST NOT claim top-level `record`!
    let standalone = present_class(pair_jar, "p2neg/PairHost$Pair");
    assert!(
        !common::non_comment_text(&standalone.text).contains("record Pair("),
        "standalone nested record must not project as top-level record:\n{}",
        standalone.text
    );
    assert!(
        standalone
            .diagnostics
            .iter()
            .any(|d| d.code == "record_projection_refused"),
        "standalone nested record must record refusal diagnostic: {:?}",
        standalone.diagnostics
    );

    // 2. Mutated same-package `NestHost` on child -> MUST refuse folding into PairHost.
    let bad_nest_host = rewrite_nest_host(&pair_bytes, b"p2neg/OtherHost");
    let mutated_host_jar = store_jar(&[
        (b"p2neg/PairHost.class", host_bytes.as_slice()),
        (b"p2neg/PairHost$Pair.class", bad_nest_host.as_slice()),
    ]);
    let report = present_class(mutated_host_jar, "p2neg/PairHost");
    assert!(
        !common::non_comment_text(&report.text).contains("record Pair(")
            && !common::non_comment_text(&report.text).contains("class Pair "),
        "mutated NestHost must refuse folding:\n{}",
        report.text
    );

    // 3. Cross-package `NestHost` on child -> MUST refuse folding into PairHost.
    let cross_pkg_host = rewrite_nest_host(&pair_bytes, b"otherpkg/PairHost");
    let cross_pkg_jar = store_jar(&[
        (b"p2neg/PairHost.class", host_bytes.as_slice()),
        (b"p2neg/PairHost$Pair.class", cross_pkg_host.as_slice()),
    ]);
    let report = present_class(cross_pkg_jar, "p2neg/PairHost");
    assert!(
        !common::non_comment_text(&report.text).contains("record Pair(")
            && !common::non_comment_text(&report.text).contains("class Pair "),
        "cross-package NestHost must refuse folding:\n{}",
        report.text
    );

    // 4. Missing `NestMembers` entry on root -> MUST refuse folding into PairHost.
    let missing_nm_root = remove_from_nest_members(&host_bytes, b"p2neg/PairHost$Pair");
    let missing_nm_jar = store_jar(&[
        (b"p2neg/PairHost.class", missing_nm_root.as_slice()),
        (b"p2neg/PairHost$Pair.class", pair_bytes.as_slice()),
    ]);
    let report = present_class(missing_nm_jar, "p2neg/PairHost");
    assert!(
        !common::non_comment_text(&report.text).contains("record Pair(")
            && !common::non_comment_text(&report.text).contains("class Pair "),
        "missing NestMembers entry must refuse folding:\n{}",
        report.text
    );

    // 5. Local record inside a method (`EnclosingMethod`) -> MUST refuse both host fold and standalone.
    let (local_jar, _, _) = compile_package_to_jar(
        &scratch,
        "local",
        "17",
        "p2neg",
        &[("LocalHost.java", LOCAL_HOST)],
    );
    let local_host = present_class(local_jar.clone(), "p2neg/LocalHost");
    assert!(
        !common::non_comment_text(&local_host.text).contains("record LocalRec("),
        "local record must not fold into LocalHost:\n{}",
        local_host.text
    );
    let local_child = present_class(local_jar, "p2neg/LocalHost$1LocalRec");
    assert!(
        !common::non_comment_text(&local_child.text).contains("record LocalRec(")
            && local_child
                .diagnostics
                .iter()
                .any(|d| d.code == "record_projection_refused"),
        "local record standalone must refuse:\n{}\n{:?}",
        local_child.text,
        local_child.diagnostics
    );

    // 6. Sibling static member (`GoodHelper`) STILL folds when a malformed nested record (`BadRec`)
    //    refuses — tested for both unproved record body (custom `equals`) AND broken `NestHost`!
    let (sib_jar, sib_orig, sib_entries) = compile_package_to_jar(
        &scratch,
        "sibling",
        "17",
        "p2neg",
        &[("SiblingHost.java", SIBLING_HOST)],
    );
    let sib_expected = run_java(&sib_orig, "p2neg.SiblingHost");
    assert_eq!(sib_expected.trim(), "helper=1");

    // 6a. Malformed record body (custom `equals`): GoodHelper folds, BadRec does NOT fold.
    let sib_out = scratch.path().join("sibling_out");
    let sib_report = export_jar_tree(
        sib_jar,
        "p2neg/SiblingHost",
        SourceTarget::JAVA_17,
        &sib_out,
    );
    assert!(
        sib_report.units.iter().any(|u| {
            u.declared_class.raw().0 == b"p2neg/SiblingHost$GoodHelper"
                && matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
        }),
        "GoodHelper must still fold into SiblingHost: {:?}",
        sib_report.units
    );
    assert!(
        sib_report.units.iter().any(|u| {
            u.declared_class.raw().0 == b"p2neg/SiblingHost$BadRec"
                && !matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
        }),
        "BadRec must NOT fold into SiblingHost: {:?}",
        sib_report.units
    );
    let sib_src = fs::read_to_string(sib_out.join("sources/p2neg/SiblingHost.java")).unwrap();
    let sib_code = common::non_comment_text(&sib_src);
    assert!(
        sib_code.contains("public static class GoodHelper")
            && !sib_code.contains("record BadRec(")
            && !sib_code.contains("class BadRec "),
        "SiblingHost must fold GoodHelper only:\n{sib_src}"
    );
    // Compile & run `SiblingHost.java` standalone (proving valid Java output).
    let sib_recomp = scratch.path().join("sibling_recomp");
    fs::create_dir_all(&sib_recomp).unwrap();
    let c = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&sib_recomp)
        .arg(sib_out.join("sources/p2neg/SiblingHost.java"))
        .output()
        .expect("javac runs");
    assert!(
        c.status.success(),
        "SiblingHost.java must compile:\n{}",
        String::from_utf8_lossy(&c.stderr)
    );
    assert_eq!(run_java(&sib_recomp, "p2neg.SiblingHost"), sib_expected);

    // 6b. Broken `NestHost` on sibling nested record: GoodHelper still folds!
    let mut mutated_sib_entries: Vec<(&[u8], Vec<u8>)> = sib_entries
        .iter()
        .map(|(n, b)| {
            if n == "p2neg/SiblingHost$BadRec.class" {
                (n.as_bytes(), rewrite_nest_host(b, b"p2neg/Other"))
            } else {
                (n.as_bytes(), b.clone())
            }
        })
        .collect();
    let mutated_refs: Vec<(&[u8], &[u8])> = mutated_sib_entries
        .iter_mut()
        .map(|(n, b)| (*n, b.as_slice()))
        .collect();
    let sib_broken_nest_report = present_class(store_jar(&mutated_refs), "p2neg/SiblingHost");
    let broken_code = common::non_comment_text(&sib_broken_nest_report.text);
    assert!(
        broken_code.contains("public static class GoodHelper")
            && !broken_code.contains("record BadRec(")
            && !broken_code.contains("class BadRec "),
        "broken NestHost on sibling record must still fold GoodHelper:\n{}",
        sib_broken_nest_report.text
    );
}

#[test]
fn java21_d1_record_pattern_full_roundtrip() {
    const D1_SOURCE: &str = r#"package p2d1;

public class RecordPattern21 {
    public record Pair(int a, String b) {}

    public static String describe(Object o) {
        return switch (o) {
            case Pair(int x, String s) when x > 0 -> s + ":" + x;
            case Pair(int x, String s) -> "neg:" + s + ":" + x;
            default -> "other";
        };
    }

    public static void main(String[] args) {
        System.out.println(
            describe(new Pair(3, "hi"))
                + "|" + describe(new Pair(-1, "lo"))
                + "|" + describe("x")
        );
    }
}
"#;

    let scratch = ScratchDir::new("p2-d1-record-pattern");
    let (jar, orig_dir, _) = compile_package_to_jar(
        &scratch,
        "d1",
        "21",
        "p2d1",
        &[("RecordPattern21.java", D1_SOURCE)],
    );
    let expected = run_java(&orig_dir, "p2d1.RecordPattern21");
    assert_eq!(expected.trim(), "hi:3|neg:lo:-1|other");

    // 1. Direct public `Engine::class_source_with_evidence` confirms `describe` is Structured
    //    with zero fallbacks and `Pair` folded inside `RecordPattern21`.
    let snap = open_snapshot(jar.clone());
    let mut cs_req =
        class_source_request(&snap, "p2d1/RecordPattern21", EnvironmentPolicy::PlainJar);
    cs_req.source_target = SourceTarget::JAVA_21;
    cs_req.environment.profile.java_release = 21;
    let mut cs_budget = task_budget(&[]).unwrap();
    let cs_report = match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snap),
            &cs_req,
            &RecoveryEvidenceRequest::all(),
            &mut cs_budget,
        )
        .expect("class_source valid")
    {
        OperationOutcome::Performed(r) => r,
        other => panic!("expected Performed for RecordPattern21, got {other:?}"),
    };
    let describe_method = cs_report
        .methods
        .iter()
        .find(|m| m.item.identity.name.0 == b"describe")
        .expect("describe method present");
    let ClassSourceOutcome::Recovered {
        report: describe_recovery,
        ..
    } = &describe_method.outcome
    else {
        panic!("describe must be recovered");
    };
    assert_eq!(
        describe_recovery.quality,
        Quality::Structured,
        "describe must recover as Structured:\n{}",
        describe_recovery.text
    );
    assert!(
        describe_recovery.fallbacks.is_empty(),
        "describe must have 0 fallbacks: {:?}",
        describe_recovery.fallbacks
    );

    // 2. Full `export_source_tree` (both Canonical and Ergonomic styles) -> `javac --release 21`
    //    -> `java -Xverify:all` with identical stdout and `Pair` marked `FoldedIntoOwner`.
    for (label, style) in [
        ("canonical", EmissionStyle::Canonical),
        ("ergonomic", EmissionStyle::Ergonomic),
    ] {
        let out_dir = scratch.path().join(format!("d1_out_{label}"));
        let snap = open_snapshot(jar.clone());
        let mut env =
            class_source_request(&snap, "p2d1/RecordPattern21", EnvironmentPolicy::PlainJar)
                .environment;
        env.profile.java_release = 21;
        let req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_21,
            environment: env,
            copy_resources: false,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers: 1,
            class_limits: Some(task_limits(&[]).unwrap()),
            style,
        };
        let mut budget = bulk_budget(&[]).unwrap();
        let manifest = Engine::new()
            .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
            .expect("export_source_tree succeeds");
        assert!(
            matches!(manifest.execution, ExecutionReport::Complete { .. }),
            "{label}: did not complete: {:?}",
            manifest.execution
        );
        assert!(
            manifest.units.iter().any(|u| {
                u.declared_class.raw().0 == b"p2d1/RecordPattern21$Pair"
                    && matches!(
                        &u.outcome,
                        SourceUnitOutcome::FoldedIntoOwner { owner_path, .. }
                            if owner_path == "sources/p2d1/RecordPattern21.java"
                    )
            }),
            "{label}: RecordPattern21$Pair must be FoldedIntoOwner: {:?}",
            manifest.units
        );
        assert!(
            !out_dir
                .join("sources/p2d1/RecordPattern21$Pair.java")
                .exists(),
            "{label}: folded Pair must not produce a standalone .java file"
        );
        let src = fs::read_to_string(out_dir.join("sources/p2d1/RecordPattern21.java")).unwrap();
        assert!(
            !src.contains("// @bytecode"),
            "{label}: unexpected fallback quote:\n{src}"
        );
        assert!(
            src.contains("public record Pair(int a, ")
                && src.contains("case Pair(int ")
                && src.contains(" when ")
                && !src.contains("RecordPattern21.Pair")
                && !src.contains("RecordPattern21$Pair"),
            "{label}: expected folded record + re-spelled Pair pattern:\n{src}"
        );
        let recomp_dir = scratch.path().join(format!("d1_recomp_{label}"));
        recompile_exported_package(&out_dir, "p2d1", "21", &recomp_dir, label);
        assert_eq!(
            run_java(&recomp_dir, "p2d1.RecordPattern21"),
            expected,
            "{label}: behavioral mismatch"
        );
    }
}

#[test]
fn java21_record_pattern_switch_positive_and_metamorphic_matrix() {
    // 1. Single primitive, acyclic reference-only (`StrPair`), and `boolean` component patterns.
    const BASIC_PATTERNS_SRC: &str = r#"package p2pat;

public class BasicPatterns {
    public record IntPair(int a, int b) {}
    public record StrPair(String first, String second) {}
    public record FlagVal(boolean ok, int v) {}

    public static int sumInts(Object o) {
        return switch (o) {
            case IntPair(int x, int y) -> x + y;
            default -> -1;
        };
    }

    public static String joinStrs(Object o) {
        return switch (o) {
            case StrPair(String a, String b) -> a + "+" + b;
            default -> "none";
        };
    }

    public static int checkFlag(Object o) {
        return switch (o) {
            case FlagVal(boolean ok, int v) when ok -> v * 2;
            case FlagVal(boolean ok, int v) -> -v;
            default -> 0;
        };
    }

    public static void main(String[] args) {
        System.out.println(
            sumInts(new IntPair(4, 9))
                + "," + sumInts("nope")
                + "|" + joinStrs(new StrPair("foo", "bar"))
                + "," + joinStrs(42)
                + "|" + checkFlag(new FlagVal(true, 7))
                + "," + checkFlag(new FlagVal(false, 7))
                + "," + checkFlag("z")
        );
    }
}
"#;

    // 2. Breadth-first nested `Box(Pair(int x, String s), int k)` AND sibling leaf binding
    //    `Box(Pair p, int k)` (exercising `MethodRef` return-descriptor fold anchor!).
    const NESTED_BOX_SRC: &str = r##"package p2pat;

public class NestedBoxHost {
    public record Pair(int a, String b) {}
    public record Box(Pair p, int k) {}

    public static String describeDeep(Object o) {
        return switch (o) {
            case Box(Pair(int x, String s), int k) when x > 0 -> s + ":" + (x + k);
            case Box(Pair(int x, String s), int k) -> "nonpos:" + s + ":" + (x - k);
            default -> "other";
        };
    }

    public static String describeLeaf(Object o) {
        return switch (o) {
            case Box(Pair p, int k) -> p.b() + "#" + (p.a() + k);
            default -> "miss";
        };
    }

    public static void main(String[] args) {
        Box b1 = new Box(new Pair(5, "up"), 2);
        Box b2 = new Box(new Pair(-3, "dn"), 4);
        Box bNullInner = new Box(null, 9);
        System.out.println(
            describeDeep(b1)
                + "|" + describeDeep(b2)
                + "|" + describeDeep(bNullInner)
                + "|" + describeDeep("x")
                + "|" + describeLeaf(b1)
                + "|" + describeLeaf("y")
        );
    }
}
"##;

    // 3. `sealed interface` with nested `record` subtypes — exhaustive switch with NO `default`!
    const SEALED_EXHAUSTIVE_SRC: &str = r#"package p2pat;

public sealed interface SealedSwitchShape permits SealedSwitchShape.Circle, SealedSwitchShape.Rect {
    record Circle(int r) implements SealedSwitchShape {}
    record Rect(int w, int h) implements SealedSwitchShape {}

    static int area(SealedSwitchShape s) {
        return switch (s) {
            case Circle(int r) -> r * r * 3;
            case Rect(int w, int h) -> w * h;
        };
    }

    static void main(String[] args) {
        String npe = "none";
        try {
            area(null);
        } catch (NullPointerException ex) {
            npe = "npe";
        }
        System.out.println(area(new Circle(4)) + "|" + area(new Rect(5, 6)) + "|" + npe);
    }
}
"#;

    // 4. Mixed arms: `case null`, guarded record pattern, plain type pattern, and unconditional
    //    `case Object other` fallthrough (no `default`).
    const MIXED_ARMS_SRC: &str = r#"package p2pat;

public class MixedArmsHost {
    public record Pair(int a, String b) {}

    public static String route(Object o) {
        return switch (o) {
            case null -> "null";
            case Pair(int x, String s) when x > 10 -> "big:" + s + ":" + x;
            case Pair(int x, String s) -> "small:" + s + ":" + x;
            case String text -> "str:" + text.length();
            case Object other -> "obj:" + other.getClass().getSimpleName();
        };
    }

    public static void main(String[] args) {
        Object[] inputs = new Object[]{null, new Pair(20, "hi"), new Pair(2, "lo"), "abc", 99};
        StringBuilder sb = new StringBuilder();
        for (Object item : inputs) {
            sb.append(route(item)).append(';');
        }
        System.out.println(sb);
    }
}
"#;

    // 5. External throwing-accessor `MatchException` propagation.
    const THROWING_PAIR_SRC: &str = r#"package p2throw;

public record ThrowingPair(int a, String b) {
    @Override
    public int a() {
        throw new IllegalStateException("accessor-boom:" + this.b);
    }
}
"#;

    const THROWING_CALLER_SRC: &str = r#"package p2throw;

public class ThrowingCaller {
    public static String describe(Object o) {
        return switch (o) {
            case ThrowingPair(int x, String s) -> s + ":" + x;
            default -> "other";
        };
    }
}
"#;

    const THROWING_DRIVER_SRC: &str = r#"package p2throw;

public class ThrowingDriver {
    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        sb.append("other=").append(ThrowingCaller.describe("hello")).append('|');
        try {
            sb.append(ThrowingCaller.describe(new ThrowingPair(1, "kaboom")));
        } catch (MatchException ex) {
            Throwable cause = ex.getCause();
            sb.append("ex=").append(ex.getClass().getName())
                .append("|cause=").append(cause == null ? "null" : cause.getClass().getName() + ":" + cause.getMessage());
        }
        System.out.println(sb);
    }
}
"#;

    // 6. Metamorphic variant: renamed package/classes/records/components/methods/constants +
    //    extra helper/fields shifting bytecode offsets, verified under BOTH `-g` and `-g:none`.
    const METAMORPHIC_SRC: &str = r#"package p2meta21;

public class OmegaRouter {
    public static int salt = 17;

    public record Alpha(long code, String tag) {}
    public record Envelope(Alpha inner, short weight) {}

    public static int pad(int n) {
        return n + salt;
    }

    public static String dispatch(Object candidate) {
        return switch (candidate) {
            case null -> "absent";
            case Envelope(Alpha(long c, String t), short w) when c > 100L -> t + "=" + (c + w);
            case Envelope(Alpha(long c, String t), short w) -> "low:" + t + ":" + (c - w);
            case Alpha(long c, String t) -> "solo:" + t + ":" + c;
            default -> "fallback:" + pad(3);
        };
    }

    public static void main(String[] args) {
        System.out.println(
            dispatch(null)
                + "|" + dispatch(new Envelope(new Alpha(250L, "k1"), (short) 5))
                + "|" + dispatch(new Envelope(new Alpha(12L, "k2"), (short) 3))
                + "|" + dispatch(new Alpha(7L, "k3"))
                + "|" + dispatch(3.14)
        );
    }
}
"#;

    let scratch = ScratchDir::new("p2-record-pattern-matrix");

    // A. Basic primitive, acyclic reference-only, and boolean record patterns.
    {
        let (jar, orig, _) = compile_package_to_jar(
            &scratch,
            "basic",
            "21",
            "p2pat",
            &[("BasicPatterns.java", BASIC_PATTERNS_SRC)],
        );
        let expected = run_java(&orig, "p2pat.BasicPatterns");
        assert_eq!(expected.trim(), "13,-1|foo+bar,none|14,-7,0");
        let out = scratch.path().join("basic_out");
        let manifest = export_jar_tree(jar, "p2pat/BasicPatterns", SourceTarget::JAVA_21, &out);
        for nested in ["IntPair", "StrPair", "FlagVal"] {
            let bin = format!("p2pat/BasicPatterns${nested}");
            assert!(
                manifest.units.iter().any(|u| {
                    u.declared_class.raw().0 == bin.as_bytes()
                        && matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
                }),
                "{bin} must be FoldedIntoOwner"
            );
        }
        let src = fs::read_to_string(out.join("sources/p2pat/BasicPatterns.java")).unwrap();
        assert!(
            !src.contains("// @bytecode")
                && src.contains("case IntPair(int ")
                && src.contains("case StrPair(")
                && src.contains("case FlagVal(boolean "),
            "BasicPatterns:\n{src}"
        );
        let recomp = scratch.path().join("basic_recomp");
        recompile_exported_package(&out, "p2pat", "21", &recomp, "basic");
        assert_eq!(run_java(&recomp, "p2pat.BasicPatterns"), expected);
    }

    // B. Breadth-first nested `Box(Pair(x, s), k)` + sibling leaf `Box(Pair p, k)`.
    {
        let (jar, orig, _) = compile_package_to_jar(
            &scratch,
            "nested_box",
            "21",
            "p2pat",
            &[("NestedBoxHost.java", NESTED_BOX_SRC)],
        );
        let expected = run_java(&orig, "p2pat.NestedBoxHost");
        assert_eq!(expected.trim(), "up:7|nonpos:dn:-7|other|other|up#7|miss");
        let out = scratch.path().join("nested_box_out");
        let manifest = export_jar_tree(jar, "p2pat/NestedBoxHost", SourceTarget::JAVA_21, &out);
        for nested in ["Pair", "Box"] {
            let bin = format!("p2pat/NestedBoxHost${nested}");
            assert!(
                manifest.units.iter().any(|u| {
                    u.declared_class.raw().0 == bin.as_bytes()
                        && matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
                }),
                "{bin} must be FoldedIntoOwner"
            );
            assert!(!out.join(format!("sources/{bin}.java")).exists());
        }
        let src = fs::read_to_string(out.join("sources/p2pat/NestedBoxHost.java")).unwrap();
        assert!(
            !src.contains("// @bytecode")
                && src.contains("case Box(Pair(int ")
                && src.contains("case Box(Pair ")
                && !src.contains("NestedBoxHost.Pair")
                && !src.contains("NestedBoxHost.Box")
                && !src.contains("NestedBoxHost$"),
            "NestedBoxHost must recover nested and leaf Box/Pair patterns with re-spelled names:\n{src}"
        );
        let recomp = scratch.path().join("nested_box_recomp");
        recompile_exported_package(&out, "p2pat", "21", &recomp, "nested_box");
        assert_eq!(run_java(&recomp, "p2pat.NestedBoxHost"), expected);
    }

    // C. Exhaustive `sealed interface` switch over nested `record` subtypes — NO `default`.
    {
        let (jar, orig, _) = compile_package_to_jar(
            &scratch,
            "sealed_sw",
            "21",
            "p2pat",
            &[("SealedSwitchShape.java", SEALED_EXHAUSTIVE_SRC)],
        );
        let expected = run_java(&orig, "p2pat.SealedSwitchShape");
        assert_eq!(expected.trim(), "48|30|npe");
        let out = scratch.path().join("sealed_sw_out");
        let manifest = export_jar_tree(jar, "p2pat/SealedSwitchShape", SourceTarget::JAVA_21, &out);
        for nested in ["Circle", "Rect"] {
            let bin = format!("p2pat/SealedSwitchShape${nested}");
            assert!(
                manifest.units.iter().any(|u| {
                    u.declared_class.raw().0 == bin.as_bytes()
                        && matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
                }),
                "{bin} must be FoldedIntoOwner"
            );
        }
        let src = fs::read_to_string(out.join("sources/p2pat/SealedSwitchShape.java")).unwrap();
        assert!(
            !src.contains("// @bytecode")
                && src.contains("public sealed interface SealedSwitchShape permits SealedSwitchShape.Circle, SealedSwitchShape.Rect")
                && src.contains("case Circle(int ")
                && src.contains("case Rect(int ")
                && !src.contains("default ->"),
            "SealedSwitchShape must omit synthetic default under proved sealed exhaustiveness:\n{src}"
        );
        let recomp = scratch.path().join("sealed_sw_recomp");
        recompile_exported_package(&out, "p2pat", "21", &recomp, "sealed_sw");
        assert_eq!(run_java(&recomp, "p2pat.SealedSwitchShape"), expected);
    }

    // D. Mixed arms (`case null`, guarded record, plain type pattern, total `case Object other`).
    {
        let (jar, orig, _) = compile_package_to_jar(
            &scratch,
            "mixed",
            "21",
            "p2pat",
            &[("MixedArmsHost.java", MIXED_ARMS_SRC)],
        );
        let expected = run_java(&orig, "p2pat.MixedArmsHost");
        assert_eq!(
            expected.trim(),
            "null;big:hi:20;small:lo:2;str:3;obj:Integer;"
        );
        let out = scratch.path().join("mixed_out");
        let _manifest = export_jar_tree(jar, "p2pat/MixedArmsHost", SourceTarget::JAVA_21, &out);
        let src = fs::read_to_string(out.join("sources/p2pat/MixedArmsHost.java")).unwrap();
        assert!(
            !src.contains("// @bytecode")
                && src.contains("case null ->")
                && src.contains("case Pair(int ")
                && src.contains("case java.lang.String ")
                && src.contains("case java.lang.Object ")
                && !src.contains("default ->"),
            "MixedArmsHost:\n{src}"
        );
        let recomp = scratch.path().join("mixed_recomp");
        recompile_exported_package(&out, "p2pat", "21", &recomp, "mixed");
        assert_eq!(run_java(&recomp, "p2pat.MixedArmsHost"), expected);
    }

    // E. External throwing-accessor `MatchException` propagation.
    {
        let (jar, orig, _) = compile_package_to_jar(
            &scratch,
            "throwing",
            "21",
            "p2throw",
            &[
                ("ThrowingPair.java", THROWING_PAIR_SRC),
                ("ThrowingCaller.java", THROWING_CALLER_SRC),
                ("ThrowingDriver.java", THROWING_DRIVER_SRC),
            ],
        );
        let expected = run_java(&orig, "p2throw.ThrowingDriver");
        assert_eq!(
            expected.trim(),
            "other=other|ex=java.lang.MatchException|cause=java.lang.IllegalStateException:accessor-boom:kaboom"
        );

        let snap = open_snapshot(jar);
        // ThrowingPair itself must NOT project as a record declaration (custom accessor refused).
        let mut pair_req =
            class_source_request(&snap, "p2throw/ThrowingPair", EnvironmentPolicy::PlainJar);
        pair_req.source_target = SourceTarget::JAVA_21;
        pair_req.environment.profile.java_release = 21;
        let pair_report = match Engine::new()
            .class_source_with_evidence(
                slice::from_ref(&snap),
                &pair_req,
                &RecoveryEvidenceRequest::all(),
                &mut task_budget(&[]).unwrap(),
            )
            .expect("ThrowingPair class_source valid")
        {
            OperationOutcome::Performed(r) => r,
            other => panic!("expected Performed for ThrowingPair, got {other:?}"),
        };
        assert!(
            !common::non_comment_text(&pair_report.text).contains("public record ThrowingPair("),
            "ThrowingPair with custom accessor must refuse record declaration:\n{}",
            pair_report.text
        );

        // ThrowingCaller MUST recover `case ThrowingPair(...)` cleanly and preserve MatchException!
        let mut caller_req =
            class_source_request(&snap, "p2throw/ThrowingCaller", EnvironmentPolicy::PlainJar);
        caller_req.source_target = SourceTarget::JAVA_21;
        caller_req.environment.profile.java_release = 21;
        let caller_report = match Engine::new()
            .class_source_with_evidence(
                slice::from_ref(&snap),
                &caller_req,
                &RecoveryEvidenceRequest::all(),
                &mut task_budget(&[]).unwrap(),
            )
            .expect("ThrowingCaller class_source valid")
        {
            OperationOutcome::Performed(r) => r,
            other => panic!("expected Performed for ThrowingCaller, got {other:?}"),
        };
        assert!(
            !caller_report.text.contains("// @bytecode")
                && caller_report
                    .text
                    .contains("case p2throw.ThrowingPair(int "),
            "ThrowingCaller must recover record pattern:\n{}",
            caller_report.text
        );
        let caller_src_dir = scratch.path().join("throwing_recomp_src/p2throw");
        let caller_recomp_dir = scratch.path().join("throwing_recomp_cls");
        fs::create_dir_all(&caller_src_dir).unwrap();
        fs::create_dir_all(&caller_recomp_dir).unwrap();
        let caller_java = caller_src_dir.join("ThrowingCaller.java");
        fs::write(&caller_java, &caller_report.text).unwrap();
        let c = Command::new(java_tool("javac"))
            .args(["--release", "21", "-cp"])
            .arg(&orig)
            .arg("-d")
            .arg(&caller_recomp_dir)
            .arg(&caller_java)
            .output()
            .expect("javac runs");
        assert!(
            c.status.success(),
            "ThrowingCaller recompilation against external ThrowingPair failed:\n{}\n{}",
            String::from_utf8_lossy(&c.stderr),
            caller_report.text
        );
        // Put recompiled `ThrowingCaller.class` BEFORE `orig` on classpath so the JVM loads
        // our recompiled `ThrowingCaller` alongside the external precompiled `ThrowingPair` and
        // `ThrowingDriver`.
        let cp = std::env::join_paths([&caller_recomp_dir, &orig]).expect("join classpath");
        let out = Command::new(java_tool("java"))
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(&cp)
            .arg("p2throw.ThrowingDriver")
            .output()
            .expect("java runs");
        assert!(
            out.status.success(),
            "ThrowingDriver execution against recompiled ThrowingCaller failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    }

    // F. Metamorphic variant (renamed classes/records/methods/components/constants + `-g` & `-g:none`).
    for (tag, debug_flag) in [("meta_debug", None), ("meta_nodebug", Some("-g:none"))] {
        let src_dir = scratch.path().join(format!("{tag}/src/p2meta21"));
        let cls_dir = scratch.path().join(format!("{tag}/orig"));
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&cls_dir).unwrap();
        let java_path = src_dir.join("OmegaRouter.java");
        fs::write(&java_path, METAMORPHIC_SRC).unwrap();
        let mut cmd = Command::new(java_tool("javac"));
        cmd.args(["--release", "21"]);
        if let Some(flag) = debug_flag {
            cmd.arg(flag);
        }
        let compiled = cmd
            .arg("-d")
            .arg(&cls_dir)
            .arg(&java_path)
            .output()
            .expect("javac runs");
        assert!(
            compiled.status.success(),
            "{tag}: javac failed:\n{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let mut entries = Vec::new();
        for entry in fs::read_dir(cls_dir.join("p2meta21")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) == Some("class") {
                let name = format!("p2meta21/{}", path.file_name().unwrap().to_str().unwrap());
                entries.push((name, fs::read(&path).unwrap()));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let refs: Vec<(&[u8], &[u8])> = entries
            .iter()
            .map(|(n, b)| (n.as_bytes(), b.as_slice()))
            .collect();
        let jar = store_jar(&refs);
        let expected = run_java(&cls_dir, "p2meta21.OmegaRouter");
        assert_eq!(
            expected.trim(),
            "absent|k1=255|low:k2:9|solo:k3:7|fallback:20"
        );

        let out = scratch.path().join(format!("{tag}_out"));
        let manifest = export_jar_tree(jar, "p2meta21/OmegaRouter", SourceTarget::JAVA_21, &out);
        for nested in ["Alpha", "Envelope"] {
            let bin = format!("p2meta21/OmegaRouter${nested}");
            assert!(
                manifest.units.iter().any(|u| {
                    u.declared_class.raw().0 == bin.as_bytes()
                        && matches!(u.outcome, SourceUnitOutcome::FoldedIntoOwner { .. })
                }),
                "{tag}: {bin} must be FoldedIntoOwner"
            );
        }
        let src = fs::read_to_string(out.join("sources/p2meta21/OmegaRouter.java")).unwrap();
        assert!(
            !src.contains("// @bytecode")
                && src.contains("case null ->")
                && src.contains("case Envelope(Alpha(long ")
                && src.contains("case Alpha(long "),
            "{tag}: OmegaRouter:\n{src}"
        );
        let recomp = scratch.path().join(format!("{tag}_recomp"));
        recompile_exported_package(&out, "p2meta21", "21", &recomp, tag);
        assert_eq!(run_java(&recomp, "p2meta21.OmegaRouter"), expected);
    }
}

#[test]
fn java21_record_pattern_switch_negative_counterexamples() {
    const NEGATIVE_SWITCH_SRC: &str = r#"package p2negsw;

public class NegativeSwitchHost {
    public record Pair(int a, String b) {}
    public static int logCount = 0;

    static int helper() {
        logCount = logCount + 1;
        return logCount;
    }

    // 1. Custom catch(Throwable) with side effect / logging.
    public static String catchWithSideEffect(Object o) {
        return switch (o) {
            case Pair p -> {
                int x;
                try {
                    x = p.a();
                } catch (Throwable t) {
                    logCount = logCount + 1;
                    throw new MatchException(t.toString(), t);
                }
                yield p.b() + ":" + x;
            }
            default -> "other";
        };
    }

    // 2. Custom MatchException("custom-msg", t) literal message.
    public static String customMatchMessage(Object o) {
        return switch (o) {
            case Pair p -> {
                int x;
                try {
                    x = p.a();
                } catch (Throwable t) {
                    throw new MatchException("custom-msg", t);
                }
                yield p.b() + ":" + x;
            }
            default -> "other";
        };
    }

    // 3. Non-accessor method call inside accessor try range.
    public static String nonAccessorInTry(Object o) {
        return switch (o) {
            case Pair p -> {
                try {
                    int x = p.a();
                    int y = helper();
                    yield p.b() + ":" + (x + y);
                } catch (Throwable t) {
                    throw new MatchException(t.toString(), t);
                }
            }
            default -> "other";
        };
    }

    // 4. Non-exhaustive default -> throw new MatchException(null, null) on non-sealed Object selector.
    public static String unsealedMatchDefault(Object o) {
        return switch (o) {
            case Pair(int x, String s) -> s + ":" + x;
            default -> throw new MatchException(null, null);
        };
    }

    public sealed interface Shape permits Circle, Rect {}
    public record Circle(int r) implements Shape {}
    public record Rect(int w, int h) implements Shape {}

    // 5. Guarded permitted subtype + explicit MatchException(null, null) default (NOT unconditionally exhaustive).
    public static int guardedSealedMatchDefault(Shape s) {
        return switch (s) {
            case Circle(int r) when r > 0 -> r;
            case Rect(int w, int h) -> w * h;
            default -> throw new MatchException(null, null);
        };
    }
}
"#;

    const SEALED_MISSING_SUB_SRC: &str = r#"package p2negsw;

public sealed interface IncompleteSealed permits IncompleteSealed.One, IncompleteSealed.Two {
    record One(int a) implements IncompleteSealed {}
    record Two(int b) implements IncompleteSealed {}

    static int eval(IncompleteSealed s) {
        return switch (s) {
            case One(int a) -> a;
            case Two(int b) -> b;
        };
    }
}
"#;

    let scratch = ScratchDir::new("p2-record-pattern-neg");
    let (neg_jar, _, _) = compile_package_to_jar(
        &scratch,
        "neg",
        "21",
        "p2negsw",
        &[("NegativeSwitchHost.java", NEGATIVE_SWITCH_SRC)],
    );
    let snap = open_snapshot(neg_jar);
    let mut req = class_source_request(
        &snap,
        "p2negsw/NegativeSwitchHost",
        EnvironmentPolicy::PlainJar,
    );
    req.source_target = SourceTarget::JAVA_21;
    req.environment.profile.java_release = 21;
    let report = match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snap),
            &req,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("class_source valid")
    {
        OperationOutcome::Performed(r) => r,
        other => panic!("expected Performed for NegativeSwitchHost, got {other:?}"),
    };

    for method_name in [
        "catchWithSideEffect",
        "customMatchMessage",
        "nonAccessorInTry",
        "unsealedMatchDefault",
        "guardedSealedMatchDefault",
    ] {
        let method = report
            .methods
            .iter()
            .find(|m| m.item.identity.name.0 == method_name.as_bytes())
            .unwrap_or_else(|| panic!("missing method {method_name}"));
        let ClassSourceOutcome::Recovered {
            report: recovery, ..
        } = &method.outcome
        else {
            panic!("{method_name} must be attempted");
        };
        let code = common::non_comment_text(&recovery.text);
        assert!(
            !code.contains("case Pair(")
                && !code.contains("case p2negsw.NegativeSwitchHost.Pair(")
                && !code.contains("case Circle(")
                && !code.contains("case p2negsw.NegativeSwitchHost.Circle("),
            "negative method `{method_name}` MUST NOT collapse into a record-pattern switch or omit default:\n{}",
            recovery.text
        );
    }

    // 6. Sealed selector whose permitted subclass `Two` is absent from the JAR ->
    //    `HeaderDemandScope` fails closed -> MUST NOT emit a default-less record-pattern switch!
    let (_, _, sealed_entries) = compile_package_to_jar(
        &scratch,
        "missing_sub",
        "21",
        "p2negsw",
        &[("IncompleteSealed.java", SEALED_MISSING_SUB_SRC)],
    );
    let partial_entries: Vec<(&[u8], &[u8])> = sealed_entries
        .iter()
        .filter(|(name, _)| name != "p2negsw/IncompleteSealed$Two.class")
        .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
        .collect();
    assert_eq!(partial_entries.len(), 2, "kept IncompleteSealed + One only");
    let partial_snap = open_snapshot(store_jar(&partial_entries));
    let mut partial_req = class_source_request(
        &partial_snap,
        "p2negsw/IncompleteSealed",
        EnvironmentPolicy::PlainJar,
    );
    partial_req.source_target = SourceTarget::JAVA_21;
    partial_req.environment.profile.java_release = 21;
    let partial_report = match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&partial_snap),
            &partial_req,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("partial sealed class_source valid")
    {
        OperationOutcome::Performed(r) => r,
        other => panic!("expected Performed for IncompleteSealed, got {other:?}"),
    };
    let eval_method = partial_report
        .methods
        .iter()
        .find(|m| m.item.identity.name.0 == b"eval")
        .expect("eval method present");
    let ClassSourceOutcome::Recovered {
        report: eval_recovery,
        ..
    } = &eval_method.outcome
    else {
        panic!("eval must be attempted");
    };
    let eval_code = common::non_comment_text(&eval_recovery.text);
    assert!(
        !eval_code.contains("return switch"),
        "sealed selector with missing permitted subclass MUST NOT omit default / recover switch:\n{}",
        eval_recovery.text
    );

    // 7. Concrete (non-abstract) `sealed class` selector with `default -> throw new MatchException(null, null)` ->
    //    `new ConcreteSealedAnimal()` is legal in Java 21, so covering only `Dog` & `Cat` is NOT exhaustive;
    //    `HeaderDemandScope` MUST NOT emit `SealedSelectorInput` and `default` MUST NOT be stripped!
    const CONCRETE_SEALED_CLASS_SRC: &str = r#"package p2negsw;

public sealed class ConcreteSealedAnimal permits ConcreteSealedAnimal.Dog, ConcreteSealedAnimal.Cat {
    public static final class Dog extends ConcreteSealedAnimal {
        public int bark() {
            return 1;
        }
    }

    public static final class Cat extends ConcreteSealedAnimal {
        public int meow() {
            return 2;
        }
    }

    public static int sound(ConcreteSealedAnimal a) {
        return switch (a) {
            case Dog d -> d.bark();
            case Cat c -> c.meow();
            default -> throw new MatchException(null, null);
        };
    }
}
"#;
    let (concrete_jar, _, _) = compile_package_to_jar(
        &scratch,
        "concrete_sealed",
        "21",
        "p2negsw",
        &[("ConcreteSealedAnimal.java", CONCRETE_SEALED_CLASS_SRC)],
    );
    let concrete_snap = open_snapshot(concrete_jar);
    let mut concrete_req = class_source_request(
        &concrete_snap,
        "p2negsw/ConcreteSealedAnimal",
        EnvironmentPolicy::PlainJar,
    );
    concrete_req.source_target = SourceTarget::JAVA_21;
    concrete_req.environment.profile.java_release = 21;
    let concrete_report = match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&concrete_snap),
            &concrete_req,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).unwrap(),
        )
        .expect("concrete sealed class_source valid")
    {
        OperationOutcome::Performed(r) => r,
        other => panic!("expected Performed for ConcreteSealedAnimal, got {other:?}"),
    };
    let sound_method = concrete_report
        .methods
        .iter()
        .find(|m| m.item.identity.name.0 == b"sound")
        .expect("sound method present");
    let ClassSourceOutcome::Recovered {
        report: sound_recovery,
        ..
    } = &sound_method.outcome
    else {
        panic!("sound must be attempted");
    };
    let sound_code = common::non_comment_text(&sound_recovery.text);
    assert!(
        !(sound_code.contains("return switch") && !sound_code.contains("default ->")),
        "concrete (non-abstract) sealed class MUST NOT strip default from switch expression:\n{}",
        sound_recovery.text
    );
}

#[test]
fn java21_folded_nested_record_custom_and_compact_ctor_sibling_refs_roundtrip() {
    const CTOR_SIBLING_REF_SRC: &str = r#"package p2ctor;

public class Outer {
    public record Pair(int a, String b) {}

    public record Box(Pair p) {
        public Box {
            if (p == null) {
                p = new Pair(0, "empty");
            }
        }
    }

    public record ExplicitBox(Pair p, int k) {
        public ExplicitBox(Pair p, int k) {
            if (p == null) {
                p = new Pair(k, "fallback");
            }
            this.p = p;
            this.k = k;
        }
    }

    public static void main(String[] args) {
        Box b1 = new Box(null);
        Box b2 = new Box(new Pair(7, "ok"));
        ExplicitBox e1 = new ExplicitBox(null, 9);
        ExplicitBox e2 = new ExplicitBox(new Pair(3, "hi"), 4);
        System.out.println(
            b1.p().a() + ":" + b1.p().b()
                + "|" + b2.p().a() + ":" + b2.p().b()
                + "|" + e1.p().a() + ":" + e1.p().b() + ":" + e1.k()
                + "|" + e2.p().a() + ":" + e2.p().b() + ":" + e2.k()
        );
    }
}
"#;

    let scratch = ScratchDir::new("p2-folded-record-ctor-sibling");
    let (jar, orig_dir, _) = compile_package_to_jar(
        &scratch,
        "ctor_sibling",
        "21",
        "p2ctor",
        &[("Outer.java", CTOR_SIBLING_REF_SRC)],
    );
    let expected = run_java(&orig_dir, "p2ctor.Outer");
    assert_eq!(expected.trim(), "0:empty|7:ok|9:fallback:9|3:hi:4");

    for (label, style) in [
        ("canonical", EmissionStyle::Canonical),
        ("ergonomic", EmissionStyle::Ergonomic),
    ] {
        let out_dir = scratch.path().join(format!("ctor_out_{label}"));
        let snap = open_snapshot(jar.clone());
        let mut env =
            class_source_request(&snap, "p2ctor/Outer", EnvironmentPolicy::PlainJar).environment;
        env.profile.java_release = 21;
        let req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_21,
            environment: env,
            copy_resources: false,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers: 1,
            class_limits: Some(task_limits(&[]).unwrap()),
            style,
        };
        let mut budget = bulk_budget(&[]).unwrap();
        let manifest = Engine::new()
            .export_source_tree(slice::from_ref(&snap), &req, &out_dir, &mut budget)
            .expect("export_source_tree succeeds");
        assert!(
            matches!(manifest.execution, ExecutionReport::Complete { .. }),
            "{label}: did not complete: {:?}",
            manifest.execution
        );
        for nested in ["Pair", "Box", "ExplicitBox"] {
            let bin = format!("p2ctor/Outer${nested}");
            assert!(
                manifest.units.iter().any(|u| {
                    u.declared_class.raw().0 == bin.as_bytes()
                        && matches!(
                            &u.outcome,
                            SourceUnitOutcome::FoldedIntoOwner { owner_path, .. }
                                if owner_path == "sources/p2ctor/Outer.java"
                        )
                }),
                "{label}: {bin} must be FoldedIntoOwner: {:?}",
                manifest.units
            );
            assert!(
                !out_dir.join(format!("sources/{bin}.java")).exists(),
                "{label}: folded {bin} must not produce standalone file"
            );
        }
        let src = fs::read_to_string(out_dir.join("sources/p2ctor/Outer.java")).unwrap();
        assert!(
            !src.contains("// @bytecode")
                && src.contains("public record Pair(int a, ")
                && src.contains("public record Box(Pair p)")
                && src.contains("public record ExplicitBox(Pair p, int k)")
                && src.contains("new Pair(0, \"empty\")")
                && src.contains("new Pair(k, \"fallback\")")
                && !src.contains("Outer$Pair")
                && !src.contains("Outer$Box")
                && !src.contains("Outer$ExplicitBox"),
            "{label}: folded nested record constructors must rewrite sibling Pair references cleanly:\n{src}"
        );
        let recomp_dir = scratch.path().join(format!("ctor_recomp_{label}"));
        recompile_exported_package(&out_dir, "p2ctor", "21", &recomp_dir, label);
        assert_eq!(
            run_java(&recomp_dir, "p2ctor.Outer"),
            expected,
            "{label}: runtime mismatch"
        );
    }
}
