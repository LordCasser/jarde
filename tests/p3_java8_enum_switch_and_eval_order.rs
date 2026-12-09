//! Public Engine end-to-end verification for Part A of `recover-live-postfix-and-array-compounds`:
//! - Task 1.1: Disjoint catch-clause local-slot reuse (`A3` synthetic `$1` switch-map class +
//!   sequential catches with same/distinct exception types).
//! - Task 4.1: Native Java 8 enum ordinal & `$SwitchMap` folding (custom constructor + constant
//!   subclasses + inline `$VALUES` array publication) under BOTH Corretto 8 and JDK `--release 8`,
//!   plus metamorphic variant and negative external-reference counterexample.
//! - Task 2.1: Unified indirect overwritten-local snapshot proof (`C5::evalOrder`, `bump`,
//!   `x++ + ++x + x`, `x + x++ + x`, `f(x + 1, x = 2, x)`, Cat-2 `long`/`double` `dup2` Form 2,
//!   narrow `byte`/`short`/`char` `b++ + b`, `String` ref eval, non-entry short-circuit gating),
//!   recompiled and executed under `java -Xverify:all` with metamorphic variants.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

struct JavaToolchain {
    label: &'static str,
    javac: PathBuf,
    java: PathBuf,
    release_8_flag: bool,
}

fn available_java8_toolchains() -> Vec<JavaToolchain> {
    let mut toolchains = Vec::new();
    let corretto_home =
        Path::new("/Library/Java/JavaVirtualMachines/corretto-1.8.0_432/Contents/Home");
    if corretto_home.join("bin/javac").is_file() && corretto_home.join("bin/java").is_file() {
        toolchains.push(JavaToolchain {
            label: "corretto8",
            javac: corretto_home.join("bin/javac"),
            java: corretto_home.join("bin/java"),
            release_8_flag: false,
        });
    }
    toolchains.push(JavaToolchain {
        label: "jdk_release8",
        javac: java_tool("javac"),
        java: java_tool("java"),
        release_8_flag: true,
    });
    toolchains
}

fn compile_java_files(tc: &JavaToolchain, out_dir: &Path, sources: &[PathBuf]) {
    fs::create_dir_all(out_dir).expect("create classes dir");
    let mut cmd = Command::new(&tc.javac);
    cmd.arg("-g:none");
    if tc.release_8_flag {
        cmd.args(["--release", "8"]);
    }
    let output = cmd
        .arg("-d")
        .arg(out_dir)
        .args(sources)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", tc.javac.display()));
    assert!(
        output.status.success(),
        "{} javac failed:\nstdout:\n{}\nstderr:\n{}",
        tc.label,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_java(tc: &JavaToolchain, classpath: &Path, main_class: &str) -> String {
    let output = Command::new(&tc.java)
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(classpath)
        .arg(main_class)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", tc.java.display()));
    assert!(
        output.status.success(),
        "{} java -Xverify:all {} failed:\nstdout:\n{}\nstderr:\n{}",
        tc.label,
        main_class,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

fn collect_class_entries(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in fs::read_dir(dir).expect("read class dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_class_entries(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, fs::read(&path).expect("read class bytes")));
        }
    }
}

fn collect_java_files(dir: &Path, out: &mut Vec<(String, PathBuf, String)>) {
    for entry in fs::read_dir(dir).expect("read source dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_java_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("java") {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let text = fs::read_to_string(&path).expect("read recovered java");
            out.push((name, path, text));
        }
    }
}

fn export_jar_java8_with_report(
    jar: &[u8],
    anchor_class: &str,
    out_dir: &Path,
) -> (SourceTreeManifest, Vec<(String, PathBuf, String)>) {
    let snapshot = open_snapshot(jar.to_vec());
    let mut env =
        class_source_request(&snapshot, anchor_class, EnvironmentPolicy::PlainJar).environment;
    env.profile.java_release = 8;
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: env,
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
        workers: 1,
        class_limits: Some(task_limits(&[]).unwrap()),
        style: EmissionStyle::Ergonomic,
    };
    let mut budget = bulk_budget(&[]).unwrap();
    let report = Engine::new()
        .export_source_tree(slice::from_ref(&snapshot), &req, out_dir, &mut budget)
        .expect("export_source_tree succeeds");
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "export_source_tree did not complete: {:?}",
        report.execution
    );
    let mut files = Vec::new();
    collect_java_files(&out_dir.join("sources"), &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    (report, files)
}

fn export_jar_java8(
    jar: &[u8],
    anchor_class: &str,
    out_dir: &Path,
) -> Vec<(String, PathBuf, String)> {
    export_jar_java8_with_report(jar, anchor_class, out_dir).1
}

/// Locate the `access_flags` u16 offset immediately following the constant pool of a valid classfile
/// (JVMS §4.1, §4.4) and return a copy with `transform` applied.
fn patch_class_access_flags(bytes: &[u8], transform: impl FnOnce(u16) -> u16) -> Vec<u8> {
    let pos = class_access_flags_offset(bytes);
    let mut patched = bytes.to_vec();
    let orig = u16::from_be_bytes([patched[pos], patched[pos + 1]]);
    let updated = transform(orig);
    patched[pos..pos + 2].copy_from_slice(&updated.to_be_bytes());
    patched
}

/// Clear `ACC_SYNTHETIC` on both the class header and every field header in a scratch copy so
/// `javac` can compile a spy class referencing synthetic `$SwitchMap` fields directly.
fn strip_class_and_field_synthetic_flags(bytes: &[u8]) -> Vec<u8> {
    const ACC_SYNTHETIC: u16 = 0x1000;
    let mut patched = bytes.to_vec();
    let mut pos = class_access_flags_offset(&patched);
    let class_flags = u16::from_be_bytes([patched[pos], patched[pos + 1]]) & !ACC_SYNTHETIC;
    patched[pos..pos + 2].copy_from_slice(&class_flags.to_be_bytes());
    // Skip access_flags (2), this_class (2), super_class (2), interfaces_count (2) + 2 * interfaces_count.
    pos += 6;
    let interfaces_count = u16::from_be_bytes([patched[pos], patched[pos + 1]]) as usize;
    pos += 2 + interfaces_count * 2;
    let fields_count = u16::from_be_bytes([patched[pos], patched[pos + 1]]) as usize;
    pos += 2;
    for _ in 0..fields_count {
        let field_flags = u16::from_be_bytes([patched[pos], patched[pos + 1]]) & !ACC_SYNTHETIC;
        patched[pos..pos + 2].copy_from_slice(&field_flags.to_be_bytes());
        pos += 6; // access_flags + name_index + descriptor_index
        let attrs_count = u16::from_be_bytes([patched[pos], patched[pos + 1]]) as usize;
        pos += 2;
        for _ in 0..attrs_count {
            let attr_len = u32::from_be_bytes([
                patched[pos + 2],
                patched[pos + 3],
                patched[pos + 4],
                patched[pos + 5],
            ]) as usize;
            pos += 6 + attr_len;
        }
    }
    patched
}

fn class_access_flags_offset(bytes: &[u8]) -> usize {
    assert!(bytes.len() >= 10 && &bytes[0..4] == b"\xca\xfe\xba\xbe");
    let cp_count = u16::from_be_bytes([bytes[8], bytes[9]]) as usize;
    let mut pos = 10usize;
    let mut index = 1usize;
    while index < cp_count {
        let tag = bytes[pos];
        pos += 1;
        match tag {
            1 => {
                let len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                pos += 2 + len;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => pos += 4,
            5 | 6 => {
                pos += 8;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => pos += 2,
            15 => pos += 3,
            other => panic!("unexpected constant pool tag {other} at offset {}", pos - 1),
        }
        index += 1;
    }
    pos
}

fn assert_switchmap_helper_folded(
    label: &str,
    manifest: &SourceTreeManifest,
    files: &[(String, PathBuf, String)],
    owner_internal: &str,
    owner_file_name: &str,
    helper_internal: &str,
    helper_file_name: &str,
) {
    assert!(
        !files.iter().any(|(name, _, _)| name == helper_file_name),
        "{label}: exclusively consumed synthetic helper {helper_file_name} must be ABSENT from exported files: {:?}",
        files.iter().map(|(n, _, _)| n.as_str()).collect::<Vec<_>>()
    );
    let owner_unit = manifest
        .units
        .iter()
        .find(|u| u.declared_class.raw().0 == owner_internal.as_bytes())
        .unwrap_or_else(|| panic!("{label}: missing owner unit {owner_internal}"));
    assert_eq!(
        owner_unit.outcome,
        SourceUnitOutcome::Written,
        "{label}: owner {owner_internal} must be Written"
    );
    let helper_unit = manifest
        .units
        .iter()
        .find(|u| u.declared_class.raw().0 == helper_internal.as_bytes())
        .unwrap_or_else(|| panic!("{label}: missing helper unit {helper_internal}"));
    assert!(
        matches!(
            &helper_unit.outcome,
            SourceUnitOutcome::FoldedIntoOwner { owner, owner_path }
                if owner == &owner_unit.definition && owner_path.ends_with(owner_file_name)
        ),
        "{label}: expected {helper_internal} FoldedIntoOwner({owner_file_name}), got {:?}",
        helper_unit.outcome
    );
}

const A3_ENUM_SWITCH_SOURCE: &str = r#"package p3a3;

public class EnumAndSwitch {
    public enum Op {
        ADD("+") {
            @Override
            public int apply(int a, int b) {
                return a + b;
            }
        },
        MUL("*") {
            @Override
            public int apply(int a, int b) {
                return a * b;
            }
        },
        SUB("-") {
            @Override
            public int apply(int a, int b) {
                return a - b;
            }
        };

        public final String sym;

        Op(String sym) {
            this.sym = sym;
        }

        public abstract int apply(int a, int b);
    }

    public static String describe(Op op) {
        switch (op) {
            case ADD:
                return "add:" + op.sym;
            case MUL:
                return "mul:" + op.sym;
            default:
                return "other:" + op.sym;
        }
    }

    public static String sequentialCatches(int mode) {
        String out = "";
        try {
            if (mode == 1) {
                throw new IllegalArgumentException("bad");
            }
        } catch (IllegalArgumentException e) {
            out = out + "c1:" + e.getMessage();
        }
        try {
            if (mode == 2) {
                throw new ArithmeticException("div0");
            }
        } catch (ArithmeticException e) {
            out = out + "c2:" + e.getMessage();
        }
        try {
            if (mode == 3) {
                throw new IllegalStateException("st");
            }
        } catch (IllegalStateException e) {
            out = out + "c3:" + e.getMessage();
        }
        return out;
    }

    public static void main(String[] args) {
        for (Op op : Op.values()) {
            System.out.println(describe(op) + "=" + op.apply(7, 3));
        }
        System.out.println(sequentialCatches(0) + "|" + sequentialCatches(1) + "|" + sequentialCatches(2) + "|" + sequentialCatches(3));
    }
}
"#;

const A3_METAMORPHIC_SOURCE: &str = r#"package p3a3meta;

public class CalcSwitch {
    public static int paddingOffset(int seed) {
        int acc = seed * 3 + 7;
        return acc ^ (acc >>> 1);
    }

    public enum CalcKind {
        PLUS("p") {
            @Override
            public int eval(int x, int y) {
                return x + y + 10;
            }
        },
        TIMES("t") {
            @Override
            public int eval(int x, int y) {
                return x * y + 20;
            }
        },
        MINUS("m") {
            @Override
            public int eval(int x, int y) {
                return x - y + 30;
            }
        },
        XOR("x") {
            @Override
            public int eval(int x, int y) {
                return (x ^ y) + 40;
            }
        };

        public final String tag;

        CalcKind(String tag) {
            this.tag = tag;
        }

        public abstract int eval(int x, int y);
    }

    public static String labelOf(CalcKind kind) {
        int extra = paddingOffset(kind.tag.charAt(0));
        switch (kind) {
            case PLUS:
                return "P:" + kind.tag + ":" + extra;
            case TIMES:
                return "T:" + kind.tag + ":" + extra;
            case XOR:
                return "X:" + kind.tag + ":" + extra;
            default:
                return "D:" + kind.tag + ":" + extra;
        }
    }

    public static void main(String[] args) {
        for (CalcKind k : CalcKind.values()) {
            System.out.println(labelOf(k) + "=>" + k.eval(9, 4));
        }
    }
}
"#;

const C5_EVAL_ORDER_SOURCE: &str = r#"package p3c5;

public class EvalOrderSuite {
    static int log = 0;

    static int bump(int v) {
        log = log * 31 + v;
        return v;
    }

    static long bumpLong(long v) {
        log = log * 31 + (int) v;
        return v + 1L;
    }

    static double bumpDouble(double v) {
        log = log * 31 + (int) (v * 2.0);
        return v + 1.5;
    }

    static int f(int a, int b, int c) {
        return a * 1000 + b * 100 + c;
    }

    static String g(String a, String b, String c) {
        return a + "|" + b + "|" + c;
    }

    public static int evalOrder(int x) {
        int y = x + (x = 10) + x;
        return y * 100 + x;
    }

    public static int evalOrderBump(int x) {
        return x + (x = bump(10)) + x;
    }

    public static int postAndPre(int x) {
        return x++ + ++x + x;
    }

    public static int addPostfix(int x) {
        return x + x++ + x;
    }

    public static int callArgs(int x) {
        return f(x + 1, x = 2, x);
    }

    public static long longEval(long x) {
        return x + (x = 10L) + x;
    }

    public static long longEvalBump(long x) {
        return x + (x = bumpLong(10L)) + x;
    }

    public static double doubleEval(double x) {
        return x + (x = 10.5) + x;
    }

    public static double doubleEvalBump(double x) {
        return x + (x = bumpDouble(10.5)) + x;
    }

    public static float floatEval(float x) {
        return x + (x = 2.5f) + x;
    }

    public static int bytePostfix(byte b) {
        return b++ + b;
    }

    public static int shortPostfix(short s) {
        return s++ + s;
    }

    public static int charPostfix(char c) {
        return c++ + c;
    }

    public static String refEval(String s) {
        return g(s, s = "next", s);
    }

    public static int shortCircuitAnd(boolean cond, int x) {
        if (cond && (x + (x = bump(10)) + x > 0)) {
            return x + 100;
        }
        return x;
    }

    public static int shortCircuitOr(boolean cond, int x) {
        if (cond || (x + (x = bump(10)) + x > 0)) {
            return x + 100;
        }
        return x;
    }

    public static int localNonEntry(boolean cond) {
        int x = 3;
        if (cond) {
            return x + (x = 10) + x;
        }
        return x;
    }

    public static void main(String[] args) {
        log = 0;
        System.out.println("evalOrder=" + evalOrder(1) + "," + evalOrder(-5));
        System.out.println("evalOrderBump=" + evalOrderBump(3) + ",log=" + log);
        System.out.println("postAndPre=" + postAndPre(1) + "," + postAndPre(7));
        System.out.println("addPostfix=" + addPostfix(1) + "," + addPostfix(7));
        System.out.println("callArgs=" + callArgs(4));
        System.out.println("longEval=" + longEval(3L) + "," + longEvalBump(3L) + ",log=" + log);
        System.out.println("doubleEval=" + doubleEval(2.25) + "," + doubleEvalBump(2.25) + ",log=" + log);
        System.out.println("floatEval=" + floatEval(1.25f));
        System.out.println("narrow=" + bytePostfix((byte) 127) + "," + shortPostfix((short) 32767) + "," + charPostfix((char) 65535));
        System.out.println("refEval=" + refEval("init"));
        int logBeforeAndFalse = log;
        int andFalse = shortCircuitAnd(false, 5);
        int deltaAndFalse = log - logBeforeAndFalse;
        int logBeforeAndTrue = log;
        int andTrue = shortCircuitAnd(true, 5);
        int deltaAndTrue = log - logBeforeAndTrue;
        int logBeforeOrTrue = log;
        int orTrue = shortCircuitOr(true, 5);
        int deltaOrTrue = log - logBeforeOrTrue;
        int orFalse = shortCircuitOr(false, -30);
        System.out.println("scAnd=" + andFalse + "," + deltaAndFalse + "," + andTrue + "," + deltaAndTrue);
        System.out.println("scOr=" + orTrue + "," + deltaOrTrue + "," + orFalse + ",log=" + log);
        System.out.println("localNonEntry=" + localNonEntry(true) + "," + localNonEntry(false));
    }
}
"#;

const C5_METAMORPHIC_SOURCE: &str = r#"package p3c5meta;

public class OrderAlt {
    static int trace = 1;

    static int step(int delta) {
        trace = trace * 17 + delta;
        return delta + 2;
    }

    static int combine(int p, int q, int r) {
        return p * 500 + q * 50 + r;
    }

    static String join3(String u, String v, String w) {
        return u + "/" + v + "/" + w;
    }

    public static int shiftedEval(int pad, int n) {
        int bias = pad * 2 + 1;
        int acc = n + (n = 37) + n;
        return acc + n + bias;
    }

    public static int shiftedBump(int n) {
        int head = 7;
        return head + n + (n = step(19)) + n;
    }

    public static int shiftedCalls(int n) {
        return combine(n + 5, n = 19, n);
    }

    public static long shiftedLong(long v) {
        return v + (v = 41L) + v;
    }

    public static double shiftedDouble(double d) {
        return d + (d = 22.25) + d;
    }

    public static String shiftedRef(String text) {
        return join3(text, text = "after", text);
    }

    public static int shiftedGate(boolean flag, int v) {
        int base = 9;
        if (flag && (v + (v = step(13)) + v > 0)) {
            return base + v;
        }
        return base - v;
    }

    public static void main(String[] args) {
        trace = 1;
        System.out.println(shiftedEval(3, 5) + "|" + shiftedBump(4) + "|" + shiftedCalls(6));
        System.out.println(shiftedLong(7L) + "|" + shiftedDouble(3.5) + "|" + shiftedRef("before"));
        int before = trace;
        int gatedOff = shiftedGate(false, 8);
        int afterOff = trace;
        int gatedOn = shiftedGate(true, 8);
        System.out.println(gatedOff + "|" + (before == afterOff) + "|" + gatedOn + "|" + trace);
    }
}
"#;

#[test]
fn a3_enum_switch_and_disjoint_catch_corretto8_and_jdk23_release8() {
    let toolchains = available_java8_toolchains();
    assert!(!toolchains.is_empty());

    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("a3_{}", tc.label));
        let src_dir = scratch.path().join("src/p3a3");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("EnumAndSwitch.java");
        fs::write(&src_file, A3_ENUM_SWITCH_SOURCE).unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[src_file]);
        let orig_stdout = run_java(tc, &orig_classes, "p3a3.EnumAndSwitch");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let (manifest, files) = export_jar_java8_with_report(&jar, "p3a3/EnumAndSwitch", &out_dir);
        assert!(
            files
                .iter()
                .any(|(name, _, _)| name == "EnumAndSwitch.java"),
            "{}: expected EnumAndSwitch.java in exported tree",
            tc.label
        );
        for (name, _, text) in &files {
            assert!(
                !text.contains("@bytecode"),
                "{}: recovered {name} must have zero @bytecode fallbacks:\n{text}",
                tc.label
            );
        }

        let main_java = &files
            .iter()
            .find(|(name, _, _)| name == "EnumAndSwitch.java")
            .unwrap()
            .2;
        let has_switchmap = class_entries
            .iter()
            .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("$SwitchMap$"));
        if tc.label == "corretto8" {
            assert!(
                has_switchmap,
                "corretto8 must emit a synthetic $SwitchMap helper for nested enum switch"
            );
        }

        let main_code: String = main_java
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        if has_switchmap {
            assert!(
                main_code.contains("case ADD:") && main_code.contains("case MUL:"),
                "{}: describe(Op) must fold $SwitchMap into enum case labels:\n{main_java}",
                tc.label
            );
            assert_switchmap_helper_folded(
                tc.label,
                &manifest,
                &files,
                "p3a3/EnumAndSwitch",
                "EnumAndSwitch.java",
                "p3a3/EnumAndSwitch$1",
                "EnumAndSwitch$1.java",
            );
            // Also verify Task 1.1 disjoint catch-clause local-slot reuse directly on $1 via
            // `Engine::class_source` now that `source-tree` folds $1 into `EnumAndSwitch.java`.
            let snapshot = open_snapshot(jar.clone());
            let mut helper_req = class_source_request(
                &snapshot,
                "p3a3/EnumAndSwitch$1",
                EnvironmentPolicy::PlainJar,
            );
            helper_req.source_target = SourceTarget::JAVA_8;
            helper_req.environment.profile.java_release = 8;
            let mut helper_budget = bulk_budget(&[]).unwrap();
            let OperationOutcome::Performed(helper_report) = Engine::new()
                .class_source(slice::from_ref(&snapshot), &helper_req, &mut helper_budget)
                .expect("class_source on $1 succeeds")
            else {
                panic!("{}: expected Performed for $1", tc.label);
            };
            assert!(
                helper_report
                    .text
                    .contains("catch (java.lang.NoSuchFieldError"),
                "{}: expected sequential NoSuchFieldError catches in $1:\n{}",
                tc.label,
                helper_report.text
            );
        }
        assert!(
            !main_code.contains("$SwitchMap"),
            "{}: folded enum switch must not leak $SwitchMap lookup:\n{main_java}",
            tc.label
        );

        // Compile ALL exported `.java` files together under this toolchain and verify runtime
        // equivalence under `java -Xverify:all`.
        let all_exported_paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, &all_exported_paths);
        let recomp_stdout = run_java(tc, &recomp_classes, "p3a3.EnumAndSwitch");
        assert_eq!(
            recomp_stdout, orig_stdout,
            "{}: recovered A3 runtime behavior diverged",
            tc.label
        );
    }
}

#[test]
fn a3_metamorphic_renamed_shifted_and_external_switchmap_refusal() {
    let toolchains = available_java8_toolchains();
    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("a3_meta_{}", tc.label));
        let src_dir = scratch.path().join("src/p3a3meta");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("CalcSwitch.java");
        fs::write(&src_file, A3_METAMORPHIC_SOURCE).unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[src_file]);
        let orig_stdout = run_java(tc, &orig_classes, "p3a3meta.CalcSwitch");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let (manifest, files) = export_jar_java8_with_report(&jar, "p3a3meta/CalcSwitch", &out_dir);
        for (name, _, text) in &files {
            assert!(
                !text.contains("@bytecode"),
                "{}: metamorphic {name} must have zero @bytecode fallbacks:\n{text}",
                tc.label
            );
        }
        let main_java = &files
            .iter()
            .find(|(name, _, _)| name == "CalcSwitch.java")
            .unwrap()
            .2;
        let has_switchmap = class_entries
            .iter()
            .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("$SwitchMap$"));
        if tc.label == "corretto8" {
            assert!(
                has_switchmap,
                "corretto8 must emit a synthetic $SwitchMap helper for CalcSwitch"
            );
        }
        let main_code: String = main_java
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        if has_switchmap {
            assert!(
                main_code.contains("case PLUS:")
                    && main_code.contains("case TIMES:")
                    && main_code.contains("case XOR:")
                    && !main_code.contains("$SwitchMap"),
                "{}: metamorphic enum switch must fold:\n{main_java}",
                tc.label
            );
            assert_switchmap_helper_folded(
                tc.label,
                &manifest,
                &files,
                "p3a3meta/CalcSwitch",
                "CalcSwitch.java",
                "p3a3meta/CalcSwitch$1",
                "CalcSwitch$1.java",
            );
        } else {
            assert!(!main_code.contains("$SwitchMap"));
        }

        let all_paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, &all_paths);
        let recomp_stdout = run_java(tc, &recomp_classes, "p3a3meta.CalcSwitch");
        assert_eq!(recomp_stdout, orig_stdout);
    }

    // Also test a separately compiled enum + switch class so BOTH Corretto 8 and JDK 23
    // `--release 8` emit a synthetic `$SwitchMap` class and fold it cleanly.
    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("a3_sep_{}", tc.label));
        let src_dir = scratch.path().join("src/p3a3sep");
        fs::create_dir_all(&src_dir).unwrap();
        let enum_file = src_dir.join("ExtOp.java");
        let switch_file = src_dir.join("ExtSwitch.java");
        fs::write(
            &enum_file,
            r#"package p3a3sep;
public enum ExtOp {
    ADD("+") { @Override public int run(int a, int b) { return a + b; } },
    MUL("*") { @Override public int run(int a, int b) { return a * b; } },
    SUB("-") { @Override public int run(int a, int b) { return a - b; } };
    public final String sym;
    ExtOp(String sym) { this.sym = sym; }
    public abstract int run(int a, int b);
}
"#,
        )
        .unwrap();
        fs::write(
            &switch_file,
            r#"package p3a3sep;
public class ExtSwitch {
    public static String describe(ExtOp op) {
        switch (op) {
            case ADD: return "add:" + op.sym;
            case MUL: return "mul:" + op.sym;
            default: return "other:" + op.sym;
        }
    }
    public static void main(String[] args) {
        for (ExtOp op : ExtOp.values()) {
            System.out.println(describe(op) + "=" + op.run(7, 3));
        }
    }
}
"#,
        )
        .unwrap();
        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[enum_file]);
        // Compile ExtSwitch separately against compiled ExtOp.class so javac MUST generate $SwitchMap!
        let mut cmd = Command::new(&tc.javac);
        cmd.arg("-g:none").arg("-cp").arg(&orig_classes);
        if tc.release_8_flag {
            cmd.args(["--release", "8"]);
        }
        let out = cmd
            .arg("-d")
            .arg(&orig_classes)
            .arg(&switch_file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}: separate ExtSwitch compile failed:\n{}",
            tc.label,
            String::from_utf8_lossy(&out.stderr)
        );
        let orig_stdout = run_java(tc, &orig_classes, "p3a3sep.ExtSwitch");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        assert!(
            class_entries
                .iter()
                .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("$SwitchMap$")),
            "{}: separate ExtSwitch compilation must produce a $SwitchMap helper",
            tc.label
        );
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let (manifest, files) = export_jar_java8_with_report(&jar, "p3a3sep/ExtSwitch", &out_dir);
        for (name, _, text) in &files {
            assert!(
                !text.contains("@bytecode"),
                "{}: recovered {name} must have zero @bytecode fallbacks:\n{text}",
                tc.label
            );
        }
        assert_switchmap_helper_folded(
            tc.label,
            &manifest,
            &files,
            "p3a3sep/ExtSwitch",
            "ExtSwitch.java",
            "p3a3sep/ExtSwitch$1",
            "ExtSwitch$1.java",
        );
        let sw_java = &files
            .iter()
            .find(|(name, _, _)| name == "ExtSwitch.java")
            .unwrap()
            .2;
        let sw_code: String = sw_java
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            sw_code.contains("case ADD:")
                && sw_code.contains("case MUL:")
                && !sw_code.contains("$SwitchMap"),
            "{}: separate-CU $SwitchMap must fold to enum case labels:\n{sw_java}",
            tc.label
        );

        let recomp_paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, &recomp_paths);
        let recomp_stdout = run_java(tc, &recomp_classes, "p3a3sep.ExtSwitch");
        assert_eq!(
            recomp_stdout, orig_stdout,
            "{}: recovered ExtSwitch runtime behavior diverged",
            tc.label
        );
    }

    // Negative counterexample via public Engine: an extra external class reading the synthetic
    // `$SwitchMap` field MUST prevent folding `describe` into enum case labels.
    let tc = &toolchains[0];
    let scratch = ScratchDir::new("a3_neg_ext_ref");
    let src_dir = scratch.path().join("src/p3a3");
    fs::create_dir_all(&src_dir).unwrap();
    let src_file = src_dir.join("EnumAndSwitch.java");
    fs::write(&src_file, A3_ENUM_SWITCH_SOURCE).unwrap();
    let orig_classes = scratch.path().join("orig_classes");
    compile_java_files(tc, &orig_classes, &[src_file]);

    // Locate the synthetic `$SwitchMap` owner + field name from the compiled classes, then compile
    // a tiny same-package class that reads that `$SwitchMap` field externally.
    let mut class_entries = Vec::new();
    collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
    let mut spy_class = None;
    for (entry_name, bytes) in &class_entries {
        if entry_name.contains("$1.class") {
            let text = String::from_utf8_lossy(bytes);
            if let Some(pos) = text.find("$SwitchMap$") {
                let end = text[pos..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '$' || c == '_'))
                    .map_or(text.len(), |n| pos + n);
                let field_name = &text[pos..end];
                let spy_src = format!(
                    "package p3a3;\npublic class SwitchMapSpy {{\n    public static int peek() {{ return EnumAndSwitch$1.{field_name}[0]; }}\n}}\n"
                );
                let spy_path = src_dir.join("SwitchMapSpy.java");
                fs::write(&spy_path, spy_src).unwrap();
                let mut cmd = Command::new(&tc.javac);
                cmd.arg("-g:none").arg("-cp").arg(&orig_classes);
                if tc.release_8_flag {
                    cmd.args(["--release", "8"]);
                }
                let out = cmd
                    .arg("-d")
                    .arg(&orig_classes)
                    .arg(&spy_path)
                    .output()
                    .unwrap();
                if out.status.success() {
                    let bytes = fs::read(orig_classes.join("p3a3/SwitchMapSpy.class")).unwrap();
                    spy_class = Some(("p3a3/SwitchMapSpy.class".to_owned(), bytes));
                }
            }
        }
    }
    if let Some(spy) = spy_class {
        class_entries.push(spy);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);
        let out_dir = scratch.path().join("recovered");
        let files = export_jar_java8(&jar, "p3a3/EnumAndSwitch", &out_dir);
        let main_java = &files
            .iter()
            .find(|(name, _, _)| name == "EnumAndSwitch.java")
            .unwrap()
            .2;
        assert!(
            !main_java.contains("case ADD:"),
            "external reference to $SwitchMap must refuse folding into enum case labels:\n{main_java}"
        );
    }
}

#[test]
fn c5_eval_order_and_overwritten_snapshots_corretto8_and_jdk23_release8() {
    let toolchains = available_java8_toolchains();
    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("c5_{}", tc.label));
        let src_dir = scratch.path().join("src/p3c5");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("EvalOrderSuite.java");
        fs::write(&src_file, C5_EVAL_ORDER_SOURCE).unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[src_file]);
        let orig_stdout = run_java(tc, &orig_classes, "p3c5.EvalOrderSuite");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let files = export_jar_java8(&jar, "p3c5/EvalOrderSuite", &out_dir);
        assert_eq!(files.len(), 1);
        let (_, _, text) = &files[0];
        assert!(
            !text.contains("@bytecode"),
            "{}: EvalOrderSuite must recover with zero @bytecode fallbacks:\n{text}",
            tc.label
        );
        // Verify shortCircuitAnd keeps its snapshot inside `if (arg0)` (never hoisted across gate).
        let sc_start = text
            .find("shortCircuitAnd(")
            .expect("shortCircuitAnd present");
        let sc_end = text[sc_start..]
            .find("shortCircuitOr(")
            .map_or(text.len(), |n| sc_start + n);
        let sc_body = &text[sc_start..sc_end];
        let if_pos = sc_body
            .find("if (arg0)")
            .expect("shortCircuitAnd must keep outer `if (arg0)` gate");
        let saved_pos = sc_body
            .find("saved0")
            .expect("shortCircuitAnd must emit snapshot local");
        assert!(
            saved_pos > if_pos,
            "{}: snapshot must not hoist above short-circuit gate:\n{sc_body}",
            tc.label
        );

        let paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, &paths);
        let recomp_stdout = run_java(tc, &recomp_classes, "p3c5.EvalOrderSuite");
        assert_eq!(
            recomp_stdout, orig_stdout,
            "{}: recovered EvalOrderSuite runtime behavior diverged",
            tc.label
        );
    }
}

#[test]
fn c5_eval_order_metamorphic_variant() {
    let toolchains = available_java8_toolchains();
    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("c5_meta_{}", tc.label));
        let src_dir = scratch.path().join("src/p3c5meta");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("OrderAlt.java");
        fs::write(&src_file, C5_METAMORPHIC_SOURCE).unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[src_file]);
        let orig_stdout = run_java(tc, &orig_classes, "p3c5meta.OrderAlt");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let files = export_jar_java8(&jar, "p3c5meta/OrderAlt", &out_dir);
        assert_eq!(files.len(), 1);
        let (_, _, text) = &files[0];
        assert!(
            !text.contains("@bytecode"),
            "{}: metamorphic OrderAlt must recover with zero @bytecode fallbacks:\n{text}",
            tc.label
        );

        let paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, &paths);
        let recomp_stdout = run_java(tc, &recomp_classes, "p3c5meta.OrderAlt");
        assert_eq!(
            recomp_stdout, orig_stdout,
            "{}: metamorphic OrderAlt runtime behavior diverged",
            tc.label
        );
    }
}

#[test]
fn a3_enum_switch_class_source_preserves_valid_source_map_and_text_of_bci() {
    let toolchains = available_java8_toolchains();
    for tc in &toolchains {
        // Test BOTH:
        // (a) nested enum + switch (`A3_ENUM_SWITCH_SOURCE`, generates $SwitchMap on Corretto 8),
        // (b) separately compiled enum + switch (`ExtOp` + `ExtSwitch`, generates $SwitchMap on
        //     BOTH Corretto 8 and JDK 23 `--release 8`).
        let scratch = ScratchDir::new(&format!("a3_smap_{}", tc.label));

        // (a) Nested enum + switch via Engine::class_source
        let nested_dir = scratch.path().join("nested_src/p3a3");
        fs::create_dir_all(&nested_dir).unwrap();
        let nested_src = nested_dir.join("EnumAndSwitch.java");
        fs::write(&nested_src, A3_ENUM_SWITCH_SOURCE).unwrap();
        let nested_classes = scratch.path().join("nested_classes");
        compile_java_files(tc, &nested_classes, &[nested_src]);

        let mut nested_entries = Vec::new();
        collect_class_entries(&nested_classes, &nested_classes, &mut nested_entries);
        let nested_jar_entries: Vec<(&[u8], &[u8])> = nested_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let nested_jar = store_jar(&nested_jar_entries);
        let nested_snapshot = open_snapshot(nested_jar);
        let mut nested_req = class_source_request(
            &nested_snapshot,
            "p3a3/EnumAndSwitch",
            EnvironmentPolicy::PlainJar,
        );
        nested_req.source_target = SourceTarget::JAVA_8;
        nested_req.environment.profile.java_release = 8;
        let mut budget = bulk_budget(&[]).unwrap();
        let OperationOutcome::Performed(nested_report) = Engine::new()
            .class_source(slice::from_ref(&nested_snapshot), &nested_req, &mut budget)
            .expect("class_source nested A3 succeeds")
        else {
            panic!("{}: expected Performed for EnumAndSwitch", tc.label);
        };

        for method in &nested_report.methods {
            if let ClassSourceOutcome::Recovered {
                report: method_report,
                ..
            } = &method.outcome
            {
                for seg in method_report.source_map.segments() {
                    assert!(
                        seg.start() <= seg.end()
                            && seg.end() <= method_report.text.len()
                            && method_report.text.is_char_boundary(seg.start())
                            && method_report.text.is_char_boundary(seg.end()),
                        "{}: out-of-bounds/invalid UTF-8 source_map segment {:?} for text len {}",
                        tc.label,
                        seg,
                        method_report.text.len()
                    );
                    let slices = method_report.text_of_bci(seg.origin().primary().bci());
                    assert!(
                        !slices.is_empty(),
                        "{}: text_of_bci({}) returned empty for mapped segment",
                        tc.label,
                        seg.origin().primary().bci()
                    );
                }
            }
        }
        if tc.label == "corretto8" {
            let projected_proof = nested_report
                .enum_switch_proofs
                .iter()
                .find(|p| p.projected)
                .expect("corretto8 nested A3 must project enum switch");
            let describe_method = nested_report
                .methods
                .iter()
                .find(|m| m.item.name.raw().0 == b"describe")
                .expect("describe method");
            let ClassSourceOutcome::Recovered {
                report: describe_report,
                ..
            } = &describe_method.outcome
            else {
                panic!("describe must recover");
            };
            assert!(
                describe_report.text.contains("case ADD:")
                    && describe_report.text.contains("case MUL:"),
                "corretto8 describe report.text must contain folded enum labels:\n{}",
                describe_report.text
            );
            let switch_slices = describe_report.text_of_bci(projected_proof.switch_bci);
            assert!(
                !switch_slices.is_empty()
                    && switch_slices
                        .iter()
                        .any(|s| s.contains("switch") || s.contains("case ADD")),
                "text_of_bci({}) must slice projected switch tokens, got: {switch_slices:?}",
                projected_proof.switch_bci
            );
            // Nested enum rewriting on EnumAndSwitch must remain intact alongside enum-switch folding.
            assert!(
                nested_report.text.contains("public enum Op")
                    && nested_report.text.contains("describe(Op arg0)")
                    && nested_report.text.contains("case ADD:")
                    && nested_report.text.contains("case MUL:"),
                "nested enum + enum switch class text must retain both projections:\n{}",
                nested_report.text
            );
        }

        // (b) Separately compiled enum + switch via Engine::class_source (forces $SwitchMap on BOTH toolchains)
        let sep_dir = scratch.path().join("sep_src/p3a3sep");
        fs::create_dir_all(&sep_dir).unwrap();
        let enum_file = sep_dir.join("ExtOp.java");
        let switch_file = sep_dir.join("ExtSwitch.java");
        fs::write(
            &enum_file,
            r#"package p3a3sep;
public enum ExtOp {
    ADD("+") { @Override public int run(int a, int b) { return a + b; } },
    MUL("*") { @Override public int run(int a, int b) { return a * b; } },
    SUB("-") { @Override public int run(int a, int b) { return a - b; } };
    public final String sym;
    ExtOp(String sym) { this.sym = sym; }
    public abstract int run(int a, int b);
}
"#,
        )
        .unwrap();
        fs::write(
            &switch_file,
            r#"package p3a3sep;
public class ExtSwitch {
    public static String describe(ExtOp op) {
        switch (op) {
            case ADD: return "add:" + op.sym;
            case MUL: return "mul:" + op.sym;
            default: return "other:" + op.sym;
        }
    }
}
"#,
        )
        .unwrap();
        let sep_classes = scratch.path().join("sep_classes");
        compile_java_files(tc, &sep_classes, &[enum_file]);
        let mut cmd = Command::new(&tc.javac);
        cmd.arg("-g:none").arg("-cp").arg(&sep_classes);
        if tc.release_8_flag {
            cmd.args(["--release", "8"]);
        }
        let out = cmd
            .arg("-d")
            .arg(&sep_classes)
            .arg(&switch_file)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}: sep compile failed", tc.label);

        let mut sep_entries = Vec::new();
        collect_class_entries(&sep_classes, &sep_classes, &mut sep_entries);
        let sep_jar_entries: Vec<(&[u8], &[u8])> = sep_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let sep_jar = store_jar(&sep_jar_entries);
        let sep_snapshot = open_snapshot(sep_jar);
        let mut sep_req = class_source_request(
            &sep_snapshot,
            "p3a3sep/ExtSwitch",
            EnvironmentPolicy::PlainJar,
        );
        sep_req.source_target = SourceTarget::JAVA_8;
        sep_req.environment.profile.java_release = 8;
        let mut budget = bulk_budget(&[]).unwrap();
        let OperationOutcome::Performed(sep_report) = Engine::new()
            .class_source(slice::from_ref(&sep_snapshot), &sep_req, &mut budget)
            .expect("class_source sep ExtSwitch succeeds")
        else {
            panic!("{}: expected Performed for ExtSwitch", tc.label);
        };

        let projected_proof = sep_report
            .enum_switch_proofs
            .iter()
            .find(|p| p.projected)
            .unwrap_or_else(|| {
                panic!(
                    "{}: expected projected enum switch proof on ExtSwitch: {:?}",
                    tc.label, sep_report.enum_switch_proofs
                )
            });
        for method in &sep_report.methods {
            if let ClassSourceOutcome::Recovered {
                report: method_report,
                ..
            } = &method.outcome
            {
                for seg in method_report.source_map.segments() {
                    assert!(
                        seg.start() <= seg.end()
                            && seg.end() <= method_report.text.len()
                            && method_report.text.is_char_boundary(seg.start())
                            && method_report.text.is_char_boundary(seg.end()),
                        "{}: invalid source_map segment {:?} for text len {}",
                        tc.label,
                        seg,
                        method_report.text.len()
                    );
                    let slices = method_report.text_of_bci(seg.origin().primary().bci());
                    assert!(!slices.is_empty());
                }
            }
        }
        let describe_method = sep_report
            .methods
            .iter()
            .find(|m| m.item.name.raw().0 == b"describe")
            .expect("ExtSwitch.describe");
        let ClassSourceOutcome::Recovered {
            report: describe_report,
            ..
        } = &describe_method.outcome
        else {
            panic!("ExtSwitch.describe must recover");
        };
        assert!(
            describe_report.text.contains("case ADD:")
                && describe_report.text.contains("case MUL:"),
            "{}: ExtSwitch.describe report.text must contain folded enum labels:\n{}",
            tc.label,
            describe_report.text
        );
        let switch_slices = describe_report.text_of_bci(projected_proof.switch_bci);
        assert!(
            !switch_slices.is_empty()
                && switch_slices
                    .iter()
                    .any(|s| s.contains("switch") || s.contains("case ADD")),
            "{}: text_of_bci({}) must slice projected switch tokens, got: {switch_slices:?}",
            tc.label,
            projected_proof.switch_bci
        );
    }
}

#[test]
fn a3_switchmap_helper_folding_metamorphic_dual_compiler() {
    let toolchains = available_java8_toolchains();
    assert!(!toolchains.is_empty());

    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("a3_route_meta_{}", tc.label));
        let src_dir = scratch.path().join("src/p3a3route");
        fs::create_dir_all(&src_dir).unwrap();
        let enum_file = src_dir.join("RouteKind.java");
        let dispatch_file = src_dir.join("RouteDispatch.java");
        fs::write(
            &enum_file,
            r#"package p3a3route;
public enum RouteKind {
    NORTH(11),
    SOUTH(23),
    EAST(37),
    WEST(41),
    HOLD(59);

    public final int weight;
    RouteKind(int weight) { this.weight = weight; }
}
"#,
        )
        .unwrap();
        fs::write(
            &dispatch_file,
            r#"package p3a3route;
public class RouteDispatch {
    public static int shiftPrologue(int x) {
        int a = (x * 5) ^ 13;
        return a + (a >>> 2);
    }

    public static String route(RouteKind kind, int seed) {
        int bias = shiftPrologue(seed + kind.weight);
        switch (kind) {
            case WEST:
                return "W:" + bias;
            case NORTH:
                return "N:" + bias;
            case HOLD:
                return "H:" + bias;
            case EAST:
                return "E:" + bias;
            default:
                return "S:" + bias;
        }
    }

    public static void main(String[] args) {
        int idx = 1;
        for (RouteKind kind : RouteKind.values()) {
            System.out.println(route(kind, idx++));
        }
    }
}
"#,
        )
        .unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[enum_file]);
        let mut cmd = Command::new(&tc.javac);
        cmd.arg("-g:none").arg("-cp").arg(&orig_classes);
        if tc.release_8_flag {
            cmd.args(["--release", "8"]);
        }
        let out = cmd
            .arg("-d")
            .arg(&orig_classes)
            .arg(&dispatch_file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}: RouteDispatch compile failed:\n{}",
            tc.label,
            String::from_utf8_lossy(&out.stderr)
        );
        let orig_stdout = run_java(tc, &orig_classes, "p3a3route.RouteDispatch");

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        assert!(
            class_entries
                .iter()
                .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("$SwitchMap$")),
            "{}: RouteDispatch must emit a synthetic $SwitchMap helper",
            tc.label
        );
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        let out_dir = scratch.path().join("recovered");
        let (manifest, files) =
            export_jar_java8_with_report(&jar, "p3a3route/RouteDispatch", &out_dir);
        assert_switchmap_helper_folded(
            tc.label,
            &manifest,
            &files,
            "p3a3route/RouteDispatch",
            "RouteDispatch.java",
            "p3a3route/RouteDispatch$1",
            "RouteDispatch$1.java",
        );

        let dispatch_java = &files
            .iter()
            .find(|(name, _, _)| name == "RouteDispatch.java")
            .unwrap()
            .2;
        let dispatch_code: String = dispatch_java
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            dispatch_code.contains("case WEST:")
                && dispatch_code.contains("case NORTH:")
                && dispatch_code.contains("case HOLD:")
                && dispatch_code.contains("case EAST:")
                && !dispatch_code.contains("$SwitchMap"),
            "{}: metamorphic RouteDispatch must fold enum switch labels:\n{dispatch_java}",
            tc.label
        );

        let all_paths: Vec<PathBuf> = files.iter().map(|(_, p, _)| p.clone()).collect();
        let recomp_classes = scratch.path().join("recomp_classes");
        compile_java_files(tc, &recomp_classes, &all_paths);
        let recomp_stdout = run_java(tc, &recomp_classes, "p3a3route.RouteDispatch");
        assert_eq!(
            recomp_stdout, orig_stdout,
            "{}: metamorphic RouteDispatch runtime behavior diverged",
            tc.label
        );
    }
}

#[test]
fn a3_switchmap_helper_folding_negative_controls() {
    let toolchains = available_java8_toolchains();
    assert!(!toolchains.is_empty());

    for tc in &toolchains {
        // --- Negative Control A: External spy class reads `$1.$SwitchMap$...` directly ---
        let scratch_spy = ScratchDir::new(&format!("a3_neg_spy_{}", tc.label));
        let src_dir = scratch_spy.path().join("src/p3a3neg");
        fs::create_dir_all(&src_dir).unwrap();
        let enum_file = src_dir.join("NegOp.java");
        let switch_file = src_dir.join("NegSwitch.java");
        fs::write(
            &enum_file,
            "package p3a3neg;\npublic enum NegOp { ALPHA, BETA, GAMMA }\n",
        )
        .unwrap();
        fs::write(
            &switch_file,
            r#"package p3a3neg;
public class NegSwitch {
    public static int code(NegOp op) {
        switch (op) {
            case ALPHA: return 10;
            case BETA: return 20;
            default: return 30;
        }
    }
}
"#,
        )
        .unwrap();
        let orig_classes = scratch_spy.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[enum_file]);
        let mut cmd = Command::new(&tc.javac);
        cmd.arg("-g:none").arg("-cp").arg(&orig_classes);
        if tc.release_8_flag {
            cmd.args(["--release", "8"]);
        }
        let out = cmd
            .arg("-d")
            .arg(&orig_classes)
            .arg(&switch_file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}: NegSwitch compile failed:\n{}",
            tc.label,
            String::from_utf8_lossy(&out.stderr)
        );

        let mut base_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut base_entries);
        let orig_helper_bytes = base_entries
            .iter()
            .find(|(name, _)| name == "p3a3neg/NegSwitch$1.class")
            .expect("NegSwitch$1.class")
            .1
            .clone();
        // Temporarily strip ACC_SYNTHETIC (0x1000) from `$1.class` in a separate classpath so
        // `javac` compiles `SwitchMapSpy` referencing `$1.$SwitchMap$...`, then pack the ORIGINAL
        // unmodified `$1.class` (with ACC_SYNTHETIC intact!) alongside `SwitchMapSpy.class`.
        let spy_cp = scratch_spy.path().join("spy_cp");
        fs::create_dir_all(spy_cp.join("p3a3neg")).unwrap();
        for (entry_name, bytes) in &base_entries {
            let dest = spy_cp.join(entry_name);
            if entry_name == "p3a3neg/NegSwitch$1.class" {
                let unsynthetic = strip_class_and_field_synthetic_flags(bytes);
                fs::write(dest, unsynthetic).unwrap();
            } else {
                fs::write(dest, bytes).unwrap();
            }
        }
        let spy_src = src_dir.join("SwitchMapSpy.java");
        fs::write(
            &spy_src,
            r#"package p3a3neg;
public class SwitchMapSpy {
    public static int peek() {
        return NegSwitch$1.$SwitchMap$p3a3neg$NegOp[0];
    }
}
"#,
        )
        .unwrap();
        let spy_out_dir = scratch_spy.path().join("spy_out");
        fs::create_dir_all(&spy_out_dir).unwrap();
        let mut spy_cmd = Command::new(&tc.javac);
        spy_cmd.arg("-g:none").arg("-cp").arg(&spy_cp);
        if tc.release_8_flag {
            spy_cmd.args(["--release", "8"]);
        }
        let spy_out = spy_cmd
            .arg("-d")
            .arg(&spy_out_dir)
            .arg(&spy_src)
            .output()
            .unwrap();
        assert!(
            spy_out.status.success(),
            "{}: SwitchMapSpy compile failed:\n{}",
            tc.label,
            String::from_utf8_lossy(&spy_out.stderr)
        );
        let spy_bytes = fs::read(spy_out_dir.join("p3a3neg/SwitchMapSpy.class")).unwrap();

        let mut spy_jar_entries = base_entries.clone();
        spy_jar_entries.push(("p3a3neg/SwitchMapSpy.class".to_owned(), spy_bytes));
        let jar_refs: Vec<(&[u8], &[u8])> = spy_jar_entries
            .iter()
            .map(|(n, b)| (n.as_bytes(), b.as_slice()))
            .collect();
        let spy_jar = store_jar(&jar_refs);
        let out_dir = scratch_spy.path().join("recovered");
        let (manifest, files) =
            export_jar_java8_with_report(&spy_jar, "p3a3neg/NegSwitch", &out_dir);
        let sw_java = &files
            .iter()
            .find(|(name, _, _)| name == "NegSwitch.java")
            .unwrap()
            .2;
        assert!(
            sw_java.contains("case ALPHA:") && sw_java.contains("case BETA:"),
            "{}: NegSwitch must still project enum switch so census refusal is exercised:\n{sw_java}",
            tc.label
        );
        assert!(
            files.iter().any(|(name, _, _)| name == "NegSwitch$1.java"),
            "{}: external SwitchMapSpy reference must keep NegSwitch$1.java emitted",
            tc.label
        );
        let helper_unit = manifest
            .units
            .iter()
            .find(|u| u.declared_class.raw().0 == b"p3a3neg/NegSwitch$1")
            .expect("NegSwitch$1 unit");
        assert_eq!(
            helper_unit.outcome,
            SourceUnitOutcome::Written,
            "{}: externally referenced NegSwitch$1 must stay Written, not FoldedIntoOwner",
            tc.label
        );

        // --- Negative Control B: Non-synthetic `$1.class` (ACC_SYNTHETIC cleared) ---
        let mut unsynth_entries = base_entries;
        for (entry_name, bytes) in &mut unsynth_entries {
            if entry_name == "p3a3neg/NegSwitch$1.class" {
                *bytes = patch_class_access_flags(&orig_helper_bytes, |flags| flags & !0x1000);
            }
        }
        let unsynth_refs: Vec<(&[u8], &[u8])> = unsynth_entries
            .iter()
            .map(|(n, b)| (n.as_bytes(), b.as_slice()))
            .collect();
        let unsynth_jar = store_jar(&unsynth_refs);
        let unsynth_out = scratch_spy.path().join("recovered_unsynth");
        let (unsynth_manifest, unsynth_files) =
            export_jar_java8_with_report(&unsynth_jar, "p3a3neg/NegSwitch", &unsynth_out);
        assert!(
            unsynth_files
                .iter()
                .any(|(name, _, _)| name == "NegSwitch$1.java"),
            "{}: non-synthetic NegSwitch$1 must stay emitted",
            tc.label
        );
        let unsynth_unit = unsynth_manifest
            .units
            .iter()
            .find(|u| u.declared_class.raw().0 == b"p3a3neg/NegSwitch$1")
            .expect("unsynthetic NegSwitch$1 unit");
        assert_eq!(
            unsynth_unit.outcome,
            SourceUnitOutcome::Written,
            "{}: non-synthetic NegSwitch$1 must stay Written, not FoldedIntoOwner",
            tc.label
        );

        // --- Negative Control C: Shared `$1` with two `$SwitchMap` tables across sibling class ---
        let scratch_shared = ScratchDir::new(&format!("a3_neg_shared_{}", tc.label));
        let shared_src = scratch_shared.path().join("src/p3a3shared");
        fs::create_dir_all(&shared_src).unwrap();
        let color_file = shared_src.join("ColorKind.java");
        let shape_file = shared_src.join("ShapeKind.java");
        let host_file = shared_src.join("SharedHost.java");
        fs::write(
            &color_file,
            "package p3a3shared;\npublic enum ColorKind { RED, GREEN, BLUE }\n",
        )
        .unwrap();
        fs::write(
            &shape_file,
            "package p3a3shared;\npublic enum ShapeKind { CIRCLE, SQUARE, TRIANGLE }\n",
        )
        .unwrap();
        fs::write(
            &host_file,
            r#"package p3a3shared;
public class SharedHost {
    public static int colorScore(ColorKind c) {
        switch (c) {
            case RED: return 1;
            case GREEN: return 2;
            default: return 3;
        }
    }
    public static class Sibling {
        public static int shapeScore(ShapeKind s) {
            switch (s) {
                case CIRCLE: return 10;
                case SQUARE: return 20;
                default: return 30;
            }
        }
    }
}
"#,
        )
        .unwrap();
        let shared_classes = scratch_shared.path().join("orig_classes");
        compile_java_files(tc, &shared_classes, &[color_file, shape_file]);
        let mut shared_cmd = Command::new(&tc.javac);
        shared_cmd.arg("-g:none").arg("-cp").arg(&shared_classes);
        if tc.release_8_flag {
            shared_cmd.args(["--release", "8"]);
        }
        let shared_out = shared_cmd
            .arg("-d")
            .arg(&shared_classes)
            .arg(&host_file)
            .output()
            .unwrap();
        assert!(
            shared_out.status.success(),
            "{}: SharedHost compile failed:\n{}",
            tc.label,
            String::from_utf8_lossy(&shared_out.stderr)
        );
        let mut shared_entries = Vec::new();
        collect_class_entries(&shared_classes, &shared_classes, &mut shared_entries);
        let shared_helper_bytes = &shared_entries
            .iter()
            .find(|(name, _)| name == "p3a3shared/SharedHost$1.class")
            .expect("SharedHost$1.class")
            .1;
        let shared_helper_lossy = String::from_utf8_lossy(shared_helper_bytes);
        assert!(
            shared_helper_lossy.contains("$SwitchMap$p3a3shared$ColorKind")
                && shared_helper_lossy.contains("$SwitchMap$p3a3shared$ShapeKind"),
            "{}: expected SharedHost$1 to carry both $SwitchMap tables",
            tc.label
        );
        let shared_jar_refs: Vec<(&[u8], &[u8])> = shared_entries
            .iter()
            .map(|(n, b)| (n.as_bytes(), b.as_slice()))
            .collect();
        let shared_jar = store_jar(&shared_jar_refs);
        let shared_rec = scratch_shared.path().join("recovered");
        let (shared_manifest, shared_files) =
            export_jar_java8_with_report(&shared_jar, "p3a3shared/SharedHost", &shared_rec);
        assert!(
            shared_files
                .iter()
                .any(|(name, _, _)| name == "SharedHost$1.java"),
            "{}: SharedHost$1 with extra sibling $SwitchMap table must NOT be folded",
            tc.label
        );
        let shared_helper_unit = shared_manifest
            .units
            .iter()
            .find(|u| u.declared_class.raw().0 == b"p3a3shared/SharedHost$1")
            .expect("SharedHost$1 unit");
        assert_eq!(
            shared_helper_unit.outcome,
            SourceUnitOutcome::Written,
            "{}: SharedHost$1 shared with sibling table must stay Written",
            tc.label
        );
    }
}

#[test]
fn a3_pool_spelled_fallback_clears_enum_switch_proof_and_blocks_helper_folding() {
    let toolchains = available_java8_toolchains();
    assert!(!toolchains.is_empty());

    for tc in &toolchains {
        let scratch = ScratchDir::new(&format!("a3_pool_fallback_{}", tc.label));
        let src_dir = scratch.path().join("src/p3a3pool");
        fs::create_dir_all(&src_dir).unwrap();
        let enum_file = src_dir.join("ExtOp.java");
        let outer_file = src_dir.join("Outer.java");
        let user_file = src_dir.join("NestedUser.java");
        fs::write(
            &enum_file,
            "package p3a3pool;\npublic enum ExtOp { FIRST, SECOND, THIRD }\n",
        )
        .unwrap();
        fs::write(
            &outer_file,
            r#"package p3a3pool;
public class Outer {
    public static class Nested {
        public int v;
    }

    public static String m(ExtOp op) {
        String tag = Nested.class.getSimpleName();
        switch (op) {
            case FIRST: return tag + ":1";
            case SECOND: return tag + ":2";
            default: return tag + ":3";
        }
    }
}
"#,
        )
        .unwrap();
        fs::write(
            &user_file,
            r#"package p3a3pool;
public class NestedUser {
    public static Outer.Nested make() {
        return new Outer.Nested();
    }
}
"#,
        )
        .unwrap();

        let orig_classes = scratch.path().join("orig_classes");
        compile_java_files(tc, &orig_classes, &[enum_file]);
        let mut cmd = Command::new(&tc.javac);
        cmd.arg("-g:none").arg("-cp").arg(&orig_classes);
        if tc.release_8_flag {
            cmd.args(["--release", "8"]);
        }
        let out = cmd
            .arg("-d")
            .arg(&orig_classes)
            .arg(&outer_file)
            .arg(&user_file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}: Outer/NestedUser compile failed:\n{}",
            tc.label,
            String::from_utf8_lossy(&out.stderr)
        );

        let mut class_entries = Vec::new();
        collect_class_entries(&orig_classes, &orig_classes, &mut class_entries);
        assert!(
            class_entries
                .iter()
                .any(|(name, bytes)| name == "p3a3pool/Outer$1.class"
                    && String::from_utf8_lossy(bytes).contains("$SwitchMap$p3a3pool$ExtOp")),
            "{}: expected p3a3pool/Outer$1.class with $SwitchMap$p3a3pool$ExtOp",
            tc.label
        );
        let jar_entries: Vec<(&[u8], &[u8])> = class_entries
            .iter()
            .map(|(n, b)| (n.as_bytes(), b.as_slice()))
            .collect();
        let jar = store_jar(&jar_entries);

        // 1. Verify `Engine::class_source`: `Outer.m` first proved and projected `Outer$1`
        //    (`helper.is_some()`), then `PoolSpelledFallback` reverted its body to raw `$SwitchMap`
        //    and cleared `proof.projected = false` with an explicit refusal, leaving
        //    `folded_enum_switch_helpers` empty.
        let snapshot = open_snapshot(jar.clone());
        let mut req =
            class_source_request(&snapshot, "p3a3pool/Outer", EnvironmentPolicy::PlainJar);
        req.source_target = SourceTarget::JAVA_8;
        req.environment.profile.java_release = 8;
        let mut cs_budget = bulk_budget(&[]).unwrap();
        let OperationOutcome::Performed(report) = Engine::new()
            .class_source(slice::from_ref(&snapshot), &req, &mut cs_budget)
            .expect("class_source on Outer succeeds")
        else {
            panic!("{}: expected Performed for p3a3pool/Outer", tc.label);
        };
        let m_proof = report
            .enum_switch_proofs
            .iter()
            .find(|p| p.member.name.0 == b"m")
            .unwrap_or_else(|| {
                panic!(
                    "{}: expected enum_switch_proof for Outer.m: {:?}",
                    tc.label, report.enum_switch_proofs
                )
            });
        assert!(
            m_proof.helper.is_some()
                && !m_proof.projected
                && m_proof.refusal.as_deref()
                    == Some("superseded by pool-spelled structural fallback"),
            "{}: Outer.m proof must keep proved helper while clearing projected with refusal after PoolSpelledFallback, got {m_proof:?}",
            tc.label
        );
        assert!(
            report
                .projection_inputs
                .folded_enum_switch_helpers
                .is_empty(),
            "{}: Outer must NOT claim Outer$1 as folded when Outer.m reverted to raw $SwitchMap",
            tc.label
        );
        let cs_code: String = report
            .text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            cs_code.contains("$SwitchMap$p3a3pool$ExtOp"),
            "{}: Outer class_source must retain raw $SwitchMap lookup after PoolSpelledFallback:\n{}",
            tc.label,
            report.text
        );

        // 2. Verify `Engine::export_source_tree`: `Outer.java` retains raw `$SwitchMap` text AND
        //    `Outer$1.java` stays `SourceUnitOutcome::Written` (NOT `FoldedIntoOwner`).
        //    (`PoolSpelledFallback` intentionally records `Partial { Unsupported }` for the
        //    unproved structural reflection read, so invoke `export_source_tree` directly.)
        let out_dir = scratch.path().join("recovered");
        let tree_req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_8,
            environment: req.environment.clone(),
            copy_resources: false,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers: 1,
            class_limits: Some(task_limits(&[]).unwrap()),
            style: EmissionStyle::Ergonomic,
        };
        let mut tree_budget = bulk_budget(&[]).unwrap();
        let manifest = Engine::new()
            .export_source_tree(
                slice::from_ref(&snapshot),
                &tree_req,
                &out_dir,
                &mut tree_budget,
            )
            .expect("export_source_tree succeeds");
        let mut files = Vec::new();
        collect_java_files(&out_dir.join("sources"), &mut files);
        let outer_java = &files
            .iter()
            .find(|(name, _, _)| name == "Outer.java")
            .expect("Outer.java")
            .2;
        let outer_code: String = outer_java
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            outer_code.contains("$SwitchMap$p3a3pool$ExtOp"),
            "{}: exported Outer.java must retain raw $SwitchMap after PoolSpelledFallback:\n{outer_java}",
            tc.label
        );
        assert!(
            files.iter().any(|(name, _, _)| name == "Outer$1.java"),
            "{}: Outer$1.java must stay emitted when Outer.m reverted to raw $SwitchMap",
            tc.label
        );
        let helper_unit = manifest
            .units
            .iter()
            .find(|u| u.declared_class.raw().0 == b"p3a3pool/Outer$1")
            .expect("p3a3pool/Outer$1 unit");
        assert_eq!(
            helper_unit.outcome,
            SourceUnitOutcome::Written,
            "{}: Outer$1 must stay SourceUnitOutcome::Written, not FoldedIntoOwner",
            tc.label
        );
    }
}
