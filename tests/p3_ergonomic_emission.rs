//! Public Engine end-to-end verification for Step 7 (P3 — Proof-Preserving Ergonomic Emission):
//! 1. Bit-exact decimal float/double roundtrip (`Double.doubleToRawLongBits`, `Float.floatToRawIntBits`,
//!    `-0.0`, subnormals, `NaN` comparison non-inversion).
//! 2. Collision-free import planning (`java.util.Date` vs `java.sql.Date`, same-package `String`
//!    shadowing `java.lang.String`, `java.lang.reflect.Modifier`, explicit overload cast `(Object)`).
//! 3. Both `EmissionStyle::Ergonomic` and `EmissionStyle::Canonical` compile cleanly and execute
//!    with bit-for-bit identical output under `java -Xverify:all`.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const FLOAT_AND_OVERLOAD_SOURCE: &str = r#"package p3;

import java.lang.reflect.Modifier;

public class ErgonomicProbe {
    static String pick(Object o) { return "obj:" + o; }
    static String pick(String s) { return "str:" + s; }

    public static String checkFloats(double d) {
        double pi = 3.14;
        double negZero = -0.0;
        double minSub = Double.MIN_VALUE;
        float tenth = 0.1f;
        float minSubF = Float.MIN_VALUE;
        return Double.doubleToRawLongBits(pi)
            + "," + Double.doubleToRawLongBits(negZero)
            + "," + Double.doubleToRawLongBits(minSub)
            + "," + Float.floatToRawIntBits(tenth)
            + "," + Float.floatToRawIntBits(minSubF)
            + "," + (!(d < 3.14))
            + "," + Modifier.isPublic(ErgonomicProbe.class.getModifiers());
    }

    public static void main(String[] args) {
        java.util.Date u = new java.util.Date(1000L);
        java.sql.Date s = new java.sql.Date(1000L);
        System.out.println(checkFloats(Double.NaN)
            + "|" + checkFloats(2.0)
            + "|" + pick((Object) "hi")
            + "|" + pick("hi")
            + "|" + (u.getTime() == s.getTime()));
    }
}
"#;

const SAME_PKG_SHADOW_STRING: &str = r#"package p3shadow;

public class String {
    public final int tag;
    public String(int tag) { this.tag = tag; }
}
"#;

const SAME_PKG_SHADOW_USER: &str = r#"package p3shadow;

public class ShadowUser {
    public static void main(java.lang.String[] args) {
        String local = new String(77);
        java.lang.String jdk = "ok";
        java.lang.System.out.println(jdk + ":" + local.tag);
    }
}
"#;

fn compile_files_to_jar(
    scratch: &ScratchDir,
    subdir: &str,
    pkg: &str,
    files: &[(&str, &str)],
) -> (Vec<u8>, PathBuf) {
    let src_dir = scratch.path().join(format!("{subdir}/src/{pkg}"));
    let cls_dir = scratch.path().join(format!("{subdir}/orig"));
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();
    let mut paths = Vec::new();
    for (name, content) in files {
        let p = src_dir.join(name);
        fs::write(&p, content).unwrap();
        paths.push(p);
    }
    let out = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&cls_dir)
        .args(&paths)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut entries = Vec::new();
    for entry in fs::read_dir(cls_dir.join(pkg)).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let name = format!("{pkg}/{}", path.file_name().unwrap().to_str().unwrap());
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

fn run_java(cp: &Path, main: &str) -> String {
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(cp)
        .arg(main)
        .output()
        .expect("java runs");
    assert!(
        out.status.success(),
        "java {main} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn export_and_verify(
    scratch: &ScratchDir,
    subdir: &str,
    pkg: &str,
    jar: Vec<u8>,
    orig_dir: &Path,
    style: EmissionStyle,
    main_class: &str,
) -> Vec<(String, String)> {
    let snapshot = open_snapshot(jar);
    let mut env = class_source_request(
        &snapshot,
        &format!("{pkg}/Main"),
        EnvironmentPolicy::PlainJar,
    )
    .environment;
    env.profile.java_release = 17;
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_17,
        environment: env,
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: Some(task_limits(&[]).unwrap()),
        style,
    };
    let out_dir = scratch.path().join(format!("{subdir}/out"));
    let mut budget = bulk_budget(&[]).unwrap();
    let report = Engine::new()
        .export_source_tree(slice::from_ref(&snapshot), &req, &out_dir, &mut budget)
        .expect("export_source_tree");
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

    let mut files = Vec::new();
    let mut paths = Vec::new();
    for entry in fs::read_dir(out_dir.join(format!("sources/{pkg}"))).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("java") {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let text = fs::read_to_string(&path).unwrap();
            files.push((name, text));
            paths.push(path);
        }
    }
    paths.sort();
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let recomp = scratch.path().join(format!("{subdir}/recomp"));
    fs::create_dir_all(&recomp).unwrap();
    let cc = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&recomp)
        .args(&paths)
        .output()
        .expect("javac");
    assert!(
        cc.status.success(),
        "recomp failed ({subdir}):\n{}\n{files:#?}",
        String::from_utf8_lossy(&cc.stderr)
    );
    assert_eq!(
        run_java(&recomp, main_class),
        run_java(orig_dir, main_class)
    );
    files
}

#[test]
fn ergonomic_and_canonical_match_bit_exact_floats_overloads_and_collisions() {
    let scratch = ScratchDir::new("p3-ergonomic");
    let (jar, orig) = compile_files_to_jar(
        &scratch,
        "probe",
        "p3",
        &[("ErgonomicProbe.java", FLOAT_AND_OVERLOAD_SOURCE)],
    );
    let erg = export_and_verify(
        &scratch,
        "erg",
        "p3",
        jar.clone(),
        &orig,
        EmissionStyle::Ergonomic,
        "p3.ErgonomicProbe",
    );
    let can = export_and_verify(
        &scratch,
        "can",
        "p3",
        jar,
        &orig,
        EmissionStyle::Canonical,
        "p3.ErgonomicProbe",
    );
    let erg_text = &erg[0].1;
    let can_text = &can[0].1;
    // Ergonomic style emits clean decimal floats, imports Modifier, avoids Date collision, omits extends Object.
    assert!(
        erg_text.contains("import java.lang.reflect.Modifier;"),
        "{erg_text}"
    );
    assert!(erg_text.contains("3.14"), "{erg_text}");
    assert!(erg_text.contains("0.1f"), "{erg_text}");
    assert!(!erg_text.contains("0x1.91eb851eb851fp1d"), "{erg_text}");
    assert!(!erg_text.contains("extends java.lang.Object"), "{erg_text}");
    assert!(!erg_text.contains("import java.util.Date;"), "{erg_text}");
    assert!(!erg_text.contains("import java.sql.Date;"), "{erg_text}");
    assert!(erg_text.contains("java.util.Date"), "{erg_text}");
    assert!(erg_text.contains("java.sql.Date"), "{erg_text}");
    assert!(erg_text.contains("(Object)"), "{erg_text}");
    // Canonical style preserves hex floats and provenance banners.
    assert!(can_text.contains("0x1.91eb851eb851fp1d"), "{can_text}");
    assert!(can_text.contains("extends java.lang.Object"), "{can_text}");
}

#[test]
fn ergonomic_import_planner_guards_same_package_java_lang_shadowing() {
    let scratch = ScratchDir::new("p3-shadow");
    let (jar, orig) = compile_files_to_jar(
        &scratch,
        "shadow",
        "p3shadow",
        &[
            ("String.java", SAME_PKG_SHADOW_STRING),
            ("ShadowUser.java", SAME_PKG_SHADOW_USER),
        ],
    );
    let erg = export_and_verify(
        &scratch,
        "shadow-erg",
        "p3shadow",
        jar,
        &orig,
        EmissionStyle::Ergonomic,
        "p3shadow.ShadowUser",
    );
    let user = erg
        .iter()
        .find(|(n, _)| n == "ShadowUser.java")
        .map(|(_, t)| t)
        .unwrap();
    // Because `p3shadow.String` exists in the same package, `java.lang.String` MUST stay qualified!
    assert!(user.contains("java.lang.String"), "{user}");
    // Meanwhile `java.lang.System` is not shadowed and cleanly shortens.
    assert!(user.contains("System.out.println"), "{user}");
}

fn collect_files_with_ext(root: &Path, base: &Path, ext: &str, out: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files_with_ext(&path, base, ext, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
}

fn compile_multi_pkg_to_jar(
    scratch: &ScratchDir,
    subdir: &str,
    files: &[(&str, &str)],
) -> (Vec<u8>, PathBuf) {
    compile_multi_pkg_to_jar_release(scratch, subdir, "17", files)
}

fn compile_multi_pkg_to_jar_release(
    scratch: &ScratchDir,
    subdir: &str,
    release: &str,
    files: &[(&str, &str)],
) -> (Vec<u8>, PathBuf) {
    let src_dir = scratch.path().join(format!("{subdir}/src"));
    let cls_dir = scratch.path().join(format!("{subdir}/orig"));
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();
    let mut paths = Vec::new();
    for (rel_path, content) in files {
        let p = src_dir.join(rel_path);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, content).unwrap();
        paths.push(p);
    }
    let out = Command::new(java_tool("javac"))
        .args(["--release", release, "-d"])
        .arg(&cls_dir)
        .args(&paths)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "javac failed ({subdir}):\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut found = Vec::new();
    collect_files_with_ext(&cls_dir, &cls_dir, "class", &mut found);
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let entries: Vec<(String, Vec<u8>)> = found
        .into_iter()
        .map(|(rel, p)| (rel, fs::read(p).unwrap()))
        .collect();
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_bytes(), b.as_slice()))
        .collect();
    (store_jar(&refs), cls_dir)
}

fn export_multi_pkg_and_verify(
    scratch: &ScratchDir,
    subdir: &str,
    jar: Vec<u8>,
    orig_dir: &Path,
    style: EmissionStyle,
    main_class: &str,
) -> Vec<(String, String)> {
    let snapshot = open_snapshot(jar);
    let mut env = class_source_request(
        &snapshot,
        &main_class.replace('.', "/"),
        EnvironmentPolicy::PlainJar,
    )
    .environment;
    env.profile.java_release = 17;
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_17,
        environment: env,
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: Some(task_limits(&[]).unwrap()),
        style,
    };
    let out_dir = scratch.path().join(format!("{subdir}/out"));
    let mut budget = bulk_budget(&[]).unwrap();
    let report = Engine::new()
        .export_source_tree(slice::from_ref(&snapshot), &req, &out_dir, &mut budget)
        .expect("export_source_tree");
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "export_source_tree did not complete: {:?}",
        report.execution
    );

    let sources_root = out_dir.join("sources");
    let mut found = Vec::new();
    collect_files_with_ext(&sources_root, &sources_root, "java", &mut found);
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let mut files = Vec::new();
    let mut paths = Vec::new();
    for (rel, path) in found {
        files.push((rel, fs::read_to_string(&path).unwrap()));
        paths.push(path);
    }

    let recomp = scratch.path().join(format!("{subdir}/recomp"));
    fs::create_dir_all(&recomp).unwrap();
    let cc = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&recomp)
        .args(&paths)
        .output()
        .expect("javac");
    assert!(
        cc.status.success(),
        "recomp failed ({subdir}):\n{}\n{files:#?}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let orig_stdout = run_java(orig_dir, main_class);
    let recomp_stdout = run_java(&recomp, main_class);
    assert_eq!(
        recomp_stdout, orig_stdout,
        "runtime output mismatch ({subdir}):\n{files:#?}"
    );
    files
}

#[test]
fn ergonomic_inherited_scope_guard_prevents_silent_shadowing_end_to_end() {
    let scratch = ScratchDir::new("p3-m0-inherited-scope");

    // 1. Subclass `Probe extends Thread`: `javax.swing.plaf.nimbus.State` MUST NOT bind to `Thread$State`.
    let (jar, orig) = compile_multi_pkg_to_jar(
        &scratch,
        "thread-sub",
        &[(
            "p3inherit/Probe.java",
            r#"package p3inherit;

public class Probe extends Thread {
    public static String stateName() {
        return javax.swing.plaf.nimbus.State.class.getName();
    }

    public static void main(String[] args) {
        System.out.println(stateName());
    }
}
"#,
        )],
    );
    let files = export_multi_pkg_and_verify(
        &scratch,
        "thread-sub-erg",
        jar,
        &orig,
        EmissionStyle::Ergonomic,
        "p3inherit.Probe",
    );
    let probe_src = &files[0].1;
    assert!(
        probe_src.contains("javax.swing.plaf.nimbus.State.class"),
        "{probe_src}"
    );
    assert!(
        !probe_src.contains("import javax.swing.plaf.nimbus.State;"),
        "{probe_src}"
    );
    assert_eq!(
        run_java(
            &scratch.path().join("thread-sub-erg/recomp"),
            "p3inherit.Probe"
        )
        .trim(),
        "javax.swing.plaf.nimbus.State"
    );

    // 2. Enum `E`: multi-segment `other.pkg.EnumDesc` MUST NOT bind to `java.lang.Enum$EnumDesc`.
    let (jar, orig) = compile_multi_pkg_to_jar(
        &scratch,
        "enum-desc",
        &[
            (
                "other/pkg/EnumDesc.java",
                "package other.pkg;\npublic class EnumDesc {}\n",
            ),
            (
                "p3enum/E.java",
                r#"package p3enum;

public enum E {
    A;

    static String probe() {
        return other.pkg.EnumDesc.class.getName();
    }

    public static void main(String[] args) {
        System.out.println(probe());
    }
}
"#,
            ),
        ],
    );
    let files = export_multi_pkg_and_verify(
        &scratch,
        "enum-desc-erg",
        jar,
        &orig,
        EmissionStyle::Ergonomic,
        "p3enum.E",
    );
    let enum_src = &files.iter().find(|(n, _)| n == "p3enum/E.java").unwrap().1;
    assert!(enum_src.contains("other.pkg.EnumDesc.class"), "{enum_src}");
    assert!(
        !enum_src.contains("import other.pkg.EnumDesc;"),
        "{enum_src}"
    );
    assert_eq!(
        run_java(&scratch.path().join("enum-desc-erg/recomp"), "p3enum.E").trim(),
        "other.pkg.EnumDesc"
    );

    // 3. Record `Rec(other.pkg.State s) implements HasState`: component type MUST NOT bind to `HasState$State`.
    let (jar, orig) = compile_multi_pkg_to_jar(
        &scratch,
        "rec-impl",
        &[
            (
                "other/pkg/State.java",
                "package other.pkg;\npublic class State {}\n",
            ),
            (
                "p3rec/HasState.java",
                "package p3rec;\npublic interface HasState {\n    class State {}\n}\n",
            ),
            (
                "p3rec/Rec.java",
                r#"package p3rec;

public record Rec(other.pkg.State s) implements HasState {
    public static void main(String[] args) {
        System.out.println(Rec.class.getRecordComponents()[0].getType().getName());
    }
}
"#,
            ),
        ],
    );
    let files = export_multi_pkg_and_verify(
        &scratch,
        "rec-impl-erg",
        jar,
        &orig,
        EmissionStyle::Ergonomic,
        "p3rec.Rec",
    );
    let rec_src = &files.iter().find(|(n, _)| n == "p3rec/Rec.java").unwrap().1;
    assert!(rec_src.contains("(other.pkg.State s)"), "{rec_src}");
    assert!(!rec_src.contains("import other.pkg.State;"), "{rec_src}");
    assert_eq!(
        run_java(&scratch.path().join("rec-impl-erg/recomp"), "p3rec.Rec").trim(),
        "other.pkg.State"
    );

    // 4. Same-package field shadowing: `static Other Helper = ...; return p3field.Helper.VAL;`.
    let (jar, orig) = compile_multi_pkg_to_jar(
        &scratch,
        "same-pkg-field",
        &[
            (
                "p3field/Other.java",
                "package p3field;\npublic class Other {\n    public int VAL = 999;\n}\n",
            ),
            (
                "p3field/Helper.java",
                "package p3field;\npublic class Helper {\n    public static int VAL = 42;\n}\n",
            ),
            (
                "p3field/FieldShadow.java",
                r#"package p3field;

public class FieldShadow {
    public static Other Helper = new Other();

    public static int probe() {
        return p3field.Helper.VAL;
    }

    public static void main(String[] args) {
        System.out.println(probe() + ":" + Helper.VAL);
    }
}
"#,
            ),
        ],
    );
    let files = export_multi_pkg_and_verify(
        &scratch,
        "same-pkg-field-erg",
        jar,
        &orig,
        EmissionStyle::Ergonomic,
        "p3field.FieldShadow",
    );
    let shadow_src = &files
        .iter()
        .find(|(n, _)| n == "p3field/FieldShadow.java")
        .unwrap()
        .1;
    assert!(shadow_src.contains("p3field.Helper.VAL"), "{shadow_src}");
    assert_eq!(
        run_java(
            &scratch.path().join("same-pkg-field-erg/recomp"),
            "p3field.FieldShadow"
        )
        .trim(),
        "42:999"
    );

    // 5. Anonymous subclass:
    //    (a) Public Engine end-to-end inline-folded anonymous subclass `return new Base(label) { ... }`
    //        where `Base` declares inherited `static class State {}`: ergonomic emission MUST keep
    //        `javax.swing.plaf.nimbus.State.class` FQCN inside the folded anonymous body, recompile
    //        with `javac --release 17`, and print `javax.swing.plaf.nimbus.State` (NOT `Base$State`).
    let (jar, orig) = compile_multi_pkg_to_jar_release(
        &scratch,
        "anon-base",
        "8",
        &[
            (
                "p3anon/Base.java",
                r#"package p3anon;

public class Base {
    public static class State {}

    public final String label;

    public Base(String label) {
        this.label = label;
    }

    public String eval() {
        return this.label;
    }
}
"#,
            ),
            (
                "p3anon/AnonProbe.java",
                r#"package p3anon;

public class AnonProbe {
    static Base make() {
        return new Base("a") {
            @Override
            public String eval() {
                return javax.swing.plaf.nimbus.State.class.getName();
            }
        };
    }

    public static void main(String[] args) {
        Base b = make();
        System.out.println(b.label + ":" + b.eval());
    }
}
"#,
            ),
        ],
    );
    let files = export_multi_pkg_and_verify(
        &scratch,
        "anon-base-erg",
        jar,
        &orig,
        EmissionStyle::Ergonomic,
        "p3anon.AnonProbe",
    );
    let anon_src = &files
        .iter()
        .find(|(n, _)| n == "p3anon/AnonProbe.java")
        .unwrap()
        .1;
    assert!(
        anon_src.contains("new Base(\"a\") {")
            && anon_src.contains("javax.swing.plaf.nimbus.State.class"),
        "expected inline folded anonymous subclass with FQCN inside body:\n{anon_src}"
    );
    assert!(
        !anon_src.contains("import javax.swing.plaf.nimbus.State;"),
        "{anon_src}"
    );
    assert_eq!(
        run_java(
            &scratch.path().join("anon-base-erg/recomp"),
            "p3anon.AnonProbe"
        )
        .trim(),
        "a:javax.swing.plaf.nimbus.State"
    );

    //    (b) Inline `new java.lang.Thread(x > y ? "a" : "b") { ... }` with `>` inside `(...)`
    //        verified directly through `format_ergonomic_source` + `javac --release 17` + `java -Xverify:all`.
    let inline_anon_canonical = r#"package p3anon2;

public class InlineAnonProbe extends java.lang.Object {
    static java.lang.String LAST;

    public static java.lang.String probe(int x, int y) {
        java.lang.Thread t = new java.lang.Thread(x > y ? "a" : "b") {
            public void run() {
                p3anon2.InlineAnonProbe.LAST = this.getName() + ":" + javax.swing.plaf.nimbus.State.class.getName();
            }
        };
        t.run();
        return p3anon2.InlineAnonProbe.LAST;
    }

    public static void main(java.lang.String[] args) {
        java.lang.System.out.println(probe(2, 1) + "|" + probe(1, 2));
    }
}
"#;
    let inline_anon_erg =
        format_ergonomic_source(inline_anon_canonical, &std::collections::BTreeSet::new());
    assert!(
        inline_anon_erg.contains("javax.swing.plaf.nimbus.State.class"),
        "{inline_anon_erg}"
    );
    assert!(
        !inline_anon_erg.contains("import javax.swing.plaf.nimbus.State;"),
        "{inline_anon_erg}"
    );
    assert!(
        inline_anon_erg.contains("System.out.println"),
        "outer class outside anonymous body still shortens:\n{inline_anon_erg}"
    );
    let inline_src = scratch
        .path()
        .join("inline-anon/src/p3anon2/InlineAnonProbe.java");
    let inline_cls = scratch.path().join("inline-anon/cls");
    fs::create_dir_all(inline_src.parent().unwrap()).unwrap();
    fs::create_dir_all(&inline_cls).unwrap();
    fs::write(&inline_src, &inline_anon_erg).unwrap();
    let cc = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&inline_cls)
        .arg(&inline_src)
        .output()
        .expect("javac");
    assert!(
        cc.status.success(),
        "inline anon javac failed:\n{}\n{inline_anon_erg}",
        String::from_utf8_lossy(&cc.stderr)
    );
    assert_eq!(
        run_java(&inline_cls, "p3anon2.InlineAnonProbe").trim(),
        "a:javax.swing.plaf.nimbus.State|b:javax.swing.plaf.nimbus.State"
    );

    // 6. Reviewer B1/B2/B3 differential verification under `javac --release 17` + `java -Xverify:all`:
    //    - B1a: `public class when extends Thread` referencing `javax.swing.plaf.nimbus.State.class`
    //    - B1b: `new org.example.record.RecBase() { ... }` where `RecBase` declares `static class State {}`
    //    - B2:  varargs parameter `Object... Helper` shadowing same-package `Helper.length`
    //    - B3:  `@Ann(value = Double.NaN)` alongside `other.pkg.Double ref`
    let (jar, orig) = compile_multi_pkg_to_jar(
        &scratch,
        "b1-when",
        &[(
            "p3when/when.java",
            r#"package p3when;

public class when extends Thread {
    public static String probe() {
        return javax.swing.plaf.nimbus.State.class.getName();
    }

    public static void main(String[] args) {
        System.out.println(probe());
    }
}
"#,
        )],
    );
    let files = export_multi_pkg_and_verify(
        &scratch,
        "b1-when-erg",
        jar,
        &orig,
        EmissionStyle::Ergonomic,
        "p3when.when",
    );
    let when_src = &files[0].1;
    assert!(
        when_src.contains("javax.swing.plaf.nimbus.State.class"),
        "{when_src}"
    );
    assert!(
        !when_src.contains("import javax.swing.plaf.nimbus.State;"),
        "{when_src}"
    );
    assert_eq!(
        run_java(&scratch.path().join("b1-when-erg/recomp"), "p3when.when").trim(),
        "javax.swing.plaf.nimbus.State"
    );

    // B1b + B2 + B3 direct `format_ergonomic_source` -> `javac --release 17` -> `java -Xverify:all`.
    let b1b2b3_dir = scratch.path().join("b1b2b3/src");
    let b1b2b3_cls = scratch.path().join("b1b2b3/cls");
    fs::create_dir_all(b1b2b3_dir.join("org/example/record")).unwrap();
    fs::create_dir_all(b1b2b3_dir.join("other/pkg")).unwrap();
    fs::create_dir_all(b1b2b3_dir.join("p3guards")).unwrap();
    fs::create_dir_all(&b1b2b3_cls).unwrap();

    let rec_base_path = b1b2b3_dir.join("org/example/record/RecBase.java");
    fs::write(
        &rec_base_path,
        "package org.example.record;\npublic class RecBase {\n    public static class State {}\n    public String eval() { return \"base\"; }\n}\n",
    )
    .unwrap();
    let other_double_path = b1b2b3_dir.join("other/pkg/Double.java");
    fs::write(
        &other_double_path,
        "package other.pkg;\npublic class Double {\n    public static final double NaN = 123.0;\n}\n",
    )
    .unwrap();
    let ann_path = b1b2b3_dir.join("p3guards/Ann.java");
    fs::write(
        &ann_path,
        "package p3guards;\nimport java.lang.annotation.Retention;\nimport java.lang.annotation.RetentionPolicy;\n@Retention(RetentionPolicy.RUNTIME)\npublic @interface Ann { double value(); }\n",
    )
    .unwrap();
    let helper_path = b1b2b3_dir.join("p3guards/Helper.java");
    fs::write(
        &helper_path,
        "package p3guards;\npublic class Helper {\n    public static int length = 42;\n}\n",
    )
    .unwrap();

    let guard_host_canonical = r#"package p3guards;

@p3guards.Ann(value = Double.NaN)
public class GuardHost extends java.lang.Object {
    public static other.pkg.Double ref = new other.pkg.Double();

    public static int varargsProbe(java.lang.Object... Helper) {
        return p3guards.Helper.length * 10 + Helper.length;
    }

    public static java.lang.String anonRecordPkgProbe() {
        org.example.record.RecBase b = new org.example.record.RecBase() {
            public java.lang.String eval() {
                return javax.swing.plaf.nimbus.State.class.getName();
            }
        };
        return b.eval();
    }

    public static void main(java.lang.String[] args) {
        double annVal = p3guards.GuardHost.class.getAnnotation(p3guards.Ann.class).value();
        java.lang.System.out.println(
            java.lang.Double.isNaN(annVal)
                + "|" + varargsProbe("x", "y")
                + "|" + anonRecordPkgProbe()
                + "|" + (ref != null)
        );
    }
}
"#;
    let same_pkg = std::collections::BTreeSet::from([
        "Ann".to_owned(),
        "GuardHost".to_owned(),
        "Helper".to_owned(),
    ]);
    let guard_host_erg = format_ergonomic_source(guard_host_canonical, &same_pkg);
    assert!(
        !guard_host_erg.contains("import other.pkg.Double;"),
        "{guard_host_erg}"
    );
    assert!(
        !guard_host_erg.contains("import javax.swing.plaf.nimbus.State;"),
        "{guard_host_erg}"
    );
    assert!(
        guard_host_erg.contains("p3guards.Helper.length * 10 + Helper.length"),
        "{guard_host_erg}"
    );
    let guard_host_path = b1b2b3_dir.join("p3guards/GuardHost.java");
    fs::write(&guard_host_path, &guard_host_erg).unwrap();
    let cc = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&b1b2b3_cls)
        .args([
            &rec_base_path,
            &other_double_path,
            &ann_path,
            &helper_path,
            &guard_host_path,
        ])
        .output()
        .expect("javac");
    assert!(
        cc.status.success(),
        "b1b2b3 javac failed:\n{}\n{guard_host_erg}",
        String::from_utf8_lossy(&cc.stderr)
    );
    assert_eq!(
        run_java(&b1b2b3_cls, "p3guards.GuardHost").trim(),
        "true|422|javax.swing.plaf.nimbus.State|true"
    );
}
