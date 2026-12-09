//! Task 3.1 (T3): Conditional & unconditional abrupt `finally`, outer `try/catch` composition,
//! `pop`-dropping catch-all handlers, and JLS §14.21 reachability gate (`C3`).
//!
//! Every test goes through the public `Engine::class_source_with_evidence` path, recompiles
//! recovered Java sources under `javac --release 8` (and Corretto 8 when available), and compares
//! exact execution output under `java -Xverify:all`.

mod common;

use common::{
    ScratchDir, compile_java8 as common_compile_java8, java_tool, open_snapshot,
    recover_class_source as common_recover_class_source, store_jar,
};
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run_java(dir: &Path, main_class: &str) -> String {
    let output = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg(main_class)
        .output()
        .expect("java runs");
    assert!(
        output.status.success(),
        "java -Xverify:all {main_class} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8(output.stdout).expect("UTF-8 stdout")
}

fn find_corretto8_javac() -> Option<PathBuf> {
    let candidate = PathBuf::from(
        "/Users/lordcasser/Library/Java/JavaVirtualMachines/corretto-1.8.0_432/Contents/Home/bin/javac",
    );
    candidate.is_file().then_some(candidate)
}

fn compile_with_corretto8(javac8: &Path, dir: &Path, sources: &[(&str, &str)]) {
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&path, content).expect("write source");
        paths.push(path);
    }
    let output = Command::new(javac8)
        .args(["-g:none", "-d"])
        .arg(dir)
        .args(&paths)
        .output()
        .expect("corretto8 javac runs");
    assert!(
        output.status.success(),
        "corretto8 javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

fn build_jar_from_dir(dir: &Path, entries: &[&str]) -> Vec<u8> {
    let loaded: Vec<(Vec<u8>, Vec<u8>)> = entries
        .iter()
        .map(|entry| {
            let bytes = fs::read(dir.join(entry))
                .unwrap_or_else(|err| panic!("missing compiled class `{entry}`: {err}"));
            (entry.as_bytes().to_vec(), bytes)
        })
        .collect();
    let pairs: Vec<(&[u8], &[u8])> = loaded
        .iter()
        .map(|(name, data)| (name.as_slice(), data.as_slice()))
        .collect();
    store_jar(&pairs)
}

fn compile_java8(dir: &Path, sources: &[(&str, &str)]) {
    common_compile_java8(dir, sources, false);
}

fn recover_class_source(snapshot: &ArtifactSnapshot, class_name: &str) -> ClassSourceReport {
    let mut budget = task_budget(&[]).expect("task budget");
    common_recover_class_source(
        snapshot,
        class_name,
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    )
}

fn recover_method<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("method `{name}` not found in report"))
}

fn assert_structured_no_fallback(method: &ClassSourceMethod, label: &str) {
    assert!(
        !method.text.contains("@bytecode"),
        "{label} must not contain @bytecode:\n{}",
        method.text
    );
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!("{label} was not recovered: {:?}", method.outcome);
    };
    assert_eq!(
        report.quality,
        Quality::Structured,
        "{label} quality must be Structured:\n{}",
        method.text
    );
    assert!(
        report.fallbacks.is_empty(),
        "{label} must have no fallbacks: {:?}\n{}",
        report.fallbacks,
        method.text
    );
}

fn read_u16(bytes: &[u8], pos: usize) -> u16 {
    u16::from_be_bytes([bytes[pos], bytes[pos + 1]])
}

fn read_u32(bytes: &[u8], pos: usize) -> u32 {
    u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
}

/// Returns `(code_start, code_len)` for a named method in a classfile.
fn find_method_code_span(bytes: &[u8], target_method: &str) -> (usize, usize) {
    let mut pos = 8;
    let cp_count = read_u16(bytes, pos) as usize;
    pos += 2;
    let mut utf8 = std::collections::BTreeMap::new();
    let mut idx = 1u16;
    while (idx as usize) < cp_count {
        let tag = bytes[pos];
        pos += 1;
        match tag {
            1 => {
                let len = read_u16(bytes, pos) as usize;
                pos += 2;
                utf8.insert(idx, bytes[pos..pos + len].to_vec());
                pos += len;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => pos += 4,
            5 | 6 => {
                pos += 8;
                idx += 1;
            }
            7 | 8 | 16 | 19 | 20 => pos += 2,
            15 => pos += 3,
            other => panic!("unexpected CP tag {other}"),
        }
        idx += 1;
    }
    pos += 6;
    let ifaces = read_u16(bytes, pos) as usize;
    pos += 2 + ifaces * 2;
    let fields = read_u16(bytes, pos) as usize;
    pos += 2;
    for _ in 0..fields {
        pos += 6;
        let attrs = read_u16(bytes, pos) as usize;
        pos += 2;
        for _ in 0..attrs {
            pos += 2;
            let len = read_u32(bytes, pos) as usize;
            pos += 4 + len;
        }
    }
    let methods = read_u16(bytes, pos) as usize;
    pos += 2;
    for _ in 0..methods {
        let name_idx = read_u16(bytes, pos + 2);
        let name =
            String::from_utf8(utf8.get(&name_idx).cloned().unwrap_or_default()).unwrap_or_default();
        pos += 6;
        let attrs = read_u16(bytes, pos) as usize;
        pos += 2;
        for _ in 0..attrs {
            let attr_name_idx = read_u16(bytes, pos);
            let attr_len = read_u32(bytes, pos + 2) as usize;
            let attr_start = pos + 6;
            if name == target_method && utf8.get(&attr_name_idx).map(Vec::as_slice) == Some(b"Code")
            {
                let code_len = read_u32(bytes, attr_start + 4) as usize;
                let code_start = attr_start + 8;
                return (code_start, code_len);
            }
            pos = attr_start + attr_len;
        }
    }
    panic!("method `{target_method}` Code attribute not found");
}

const C3_SOURCE: &str = r#"
public class AbruptFinallySample {
    static StringBuilder log = new StringBuilder();

    static int step(int x) {
        log.append(x).append(";");
        return x;
    }

    @SuppressWarnings("finally")
    public static int retOverride(boolean override) {
        try {
            return step(1);
        } finally {
            step(2);
            if (override) {
                return step(3);
            }
        }
    }

    @SuppressWarnings("finally")
    public static String throwOverride(boolean override) {
        try {
            try {
                step(10);
                throw new IllegalArgumentException("orig");
            } finally {
                step(20);
                if (override) {
                    throw new IllegalStateException("fin-override");
                }
            }
        } catch (RuntimeException e) {
            return e.getClass().getSimpleName() + ":" + e.getMessage();
        }
    }

    @SuppressWarnings("finally")
    public static int finallyReturns() {
        try {
            return step(30);
        } finally {
            return step(40);
        }
    }

    @SuppressWarnings("finally")
    public static int finallyThrows() {
        try {
            return step(50);
        } finally {
            step(60);
            throw new IllegalStateException("boom");
        }
    }

    @SuppressWarnings("finally")
    public static int tryThrowsFinallyReturns() {
        try {
            step(70);
            throw new IllegalArgumentException("suppressed");
        } finally {
            step(80);
            return 99;
        }
    }

    public static String catchFinallyThrows() {
        try {
            finallyThrows();
            return "none";
        } catch (IllegalStateException ex) {
            return ex.getMessage();
        }
    }

    public static void main(String[] args) {
        int r1 = retOverride(false);
        int r2 = retOverride(true);
        String e1 = throwOverride(false);
        String e2 = throwOverride(true);
        int r3 = finallyReturns();
        String e3 = catchFinallyThrows();
        int r4 = tryThrowsFinallyReturns();
        System.out.println("r=" + r1 + "," + r2 + "," + r3 + "," + r4
            + ",e=" + e1 + "|" + e2 + "|" + e3 + ",log=" + log);
    }
}
"#;

#[test]
fn c3_abrupt_finally_and_outer_catch_compile_and_execute_identically_on_both_compilers() {
    let mut compilers: Vec<(&str, Option<PathBuf>)> = vec![("javac23-rel8", None)];
    if let Some(javac8) = find_corretto8_javac() {
        compilers.push(("corretto8", Some(javac8)));
    }
    for (tag, javac8_opt) in compilers {
        let orig_dir = ScratchDir::new(&format!("t3_c3_orig_{tag}"));
        let sources = [("AbruptFinallySample.java", C3_SOURCE)];
        if let Some(javac8) = javac8_opt.as_deref() {
            compile_with_corretto8(javac8, orig_dir.path(), &sources);
        } else {
            compile_java8(orig_dir.path(), &sources);
        }
        let orig_out = run_java(orig_dir.path(), "AbruptFinallySample");
        let jar = build_jar_from_dir(orig_dir.path(), &["AbruptFinallySample.class"]);
        let snapshot = open_snapshot(jar);
        let report = recover_class_source(&snapshot, "AbruptFinallySample");
        for method_name in [
            "retOverride",
            "throwOverride",
            "finallyReturns",
            "finallyThrows",
            "tryThrowsFinallyReturns",
        ] {
            let method = recover_method(&report, method_name);
            assert_structured_no_fallback(method, &format!("{tag}:{method_name}"));
            assert!(
                method.text.contains("try {") && method.text.contains("finally {"),
                "{tag}:{method_name} must render try/finally:\n{}",
                method.text
            );
        }
        let re_dir = ScratchDir::new(&format!("t3_c3_re_{tag}"));
        compile_java8(re_dir.path(), &[("AbruptFinallySample.java", &report.text)]);
        let re_out = run_java(re_dir.path(), "AbruptFinallySample");
        assert_eq!(
            re_out, orig_out,
            "{tag}: recompiled execution diverged:\n{}",
            report.text
        );
    }
}

const METAMORPHIC_SOURCE: &str = r#"
public class AbruptFinallyMetamorphic {
    static StringBuilder trace = new StringBuilder();

    static int mark(int tag) {
        trace.append('[').append(tag).append(']');
        return tag * 3 + 1;
    }

    @SuppressWarnings("finally")
    public static int nestedInIfWithTrailing(boolean enter, boolean override) {
        if (enter) {
            try {
                mark(11);
            } finally {
                mark(12);
                return 77;
            }
        }
        return mark(13);
    }

    @SuppressWarnings("finally")
    public static int voidTryConditionalAbruptWithJoin(boolean override) {
        int acc = 5;
        try {
            acc += mark(21);
        } finally {
            acc += mark(22);
            if (override) {
                return acc + 100;
            }
        }
        return acc + mark(23);
    }

    @SuppressWarnings("finally")
    public static int branchingTryAndAbruptFinally(boolean takeA, boolean override) {
        try {
            if (takeA) {
                mark(31);
            } else {
                mark(32);
            }
            return mark(33);
        } finally {
            mark(34);
            if (override) {
                return mark(35);
            }
        }
    }

    @SuppressWarnings("finally")
    public static String outerCatchAroundUnconditionalThrowFinally(boolean boom) {
        try {
            try {
                mark(41);
                if (boom) {
                    throw new IllegalArgumentException("inner");
                }
            } finally {
                mark(42);
                throw new IllegalStateException("always-fin");
            }
        } catch (RuntimeException e) {
            return e.getClass().getSimpleName() + ":" + e.getMessage();
        }
    }

    public static void main(String[] args) {
        System.out.println(
            nestedInIfWithTrailing(true, false) + ","
            + nestedInIfWithTrailing(false, true) + ","
            + voidTryConditionalAbruptWithJoin(false) + ","
            + voidTryConditionalAbruptWithJoin(true) + ","
            + branchingTryAndAbruptFinally(true, false) + ","
            + branchingTryAndAbruptFinally(false, true) + ","
            + outerCatchAroundUnconditionalThrowFinally(false) + ","
            + outerCatchAroundUnconditionalThrowFinally(true) + ","
            + trace
        );
    }
}
"#;

#[test]
fn metamorphic_abrupt_finally_variants_compile_and_execute_identically() {
    let orig_dir = ScratchDir::new("t3_meta_orig");
    compile_java8(
        orig_dir.path(),
        &[("AbruptFinallyMetamorphic.java", METAMORPHIC_SOURCE)],
    );
    let orig_out = run_java(orig_dir.path(), "AbruptFinallyMetamorphic");
    let jar = build_jar_from_dir(orig_dir.path(), &["AbruptFinallyMetamorphic.class"]);
    let snapshot = open_snapshot(jar);
    let report = recover_class_source(&snapshot, "AbruptFinallyMetamorphic");
    for name in [
        "nestedInIfWithTrailing",
        "voidTryConditionalAbruptWithJoin",
        "branchingTryAndAbruptFinally",
        "outerCatchAroundUnconditionalThrowFinally",
    ] {
        assert_structured_no_fallback(recover_method(&report, name), name);
    }
    let re_dir = ScratchDir::new("t3_meta_re");
    compile_java8(
        re_dir.path(),
        &[("AbruptFinallyMetamorphic.java", &report.text)],
    );
    let re_out = run_java(re_dir.path(), "AbruptFinallyMetamorphic");
    assert_eq!(
        re_out, orig_out,
        "metamorphic execution diverged:\n{}",
        report.text
    );
}

#[test]
fn pop_dropping_catch_all_recovers_as_abrupt_terminal_and_executes_identically() {
    let source = r#"
public class PopDroppingFinally {
    static StringBuilder log = new StringBuilder();
    static int step(int x) { log.append(x).append(';'); return x; }

    @SuppressWarnings("finally")
    public static int run(boolean boom) {
        try {
            step(1);
            if (boom) {
                throw new RuntimeException("x");
            }
            return step(2);
        } finally {
            return step(3);
        }
    }

    public static void main(String[] args) {
        System.out.println(run(false) + "," + run(true) + "," + log);
    }
}
"#;
    let orig_dir = ScratchDir::new("t3_pop_orig");
    compile_java8(orig_dir.path(), &[("PopDroppingFinally.java", source)]);
    let mut class_bytes = fs::read(orig_dir.path().join("PopDroppingFinally.class")).unwrap();
    let (code_start, code_len) = find_method_code_span(&class_bytes, "run");
    let code = &mut class_bytes[code_start..code_start + code_len];
    // Replace the catch-all handler's `astore_2` (0x4d) with `pop` (0x57).
    let astore_pos = code
        .iter()
        .rposition(|&b| b == 0x4d || b == 0x4c || b == 0x4e)
        .expect("handler astore found");
    code[astore_pos] = 0x57; // pop
    fs::write(
        orig_dir.path().join("PopDroppingFinally.class"),
        &class_bytes,
    )
    .unwrap();

    // Verify mutated bytecode passes JVM full verification and executes cleanly.
    let orig_out = run_java(orig_dir.path(), "PopDroppingFinally");

    let jar = store_jar(&[(b"PopDroppingFinally.class", &class_bytes)]);
    let snapshot = open_snapshot(jar);
    let report = recover_class_source(&snapshot, "PopDroppingFinally");
    let method = recover_method(&report, "run");
    assert_structured_no_fallback(method, "pop-dropping finally");
    assert!(
        method.text.contains("try {") && method.text.contains("finally {"),
        "pop-dropping finally must render try/finally:\n{}",
        method.text
    );
    let re_dir = ScratchDir::new("t3_pop_re");
    compile_java8(re_dir.path(), &[("PopDroppingFinally.java", &report.text)]);
    let re_out = run_java(re_dir.path(), "PopDroppingFinally");
    assert_eq!(
        re_out, orig_out,
        "pop-dropping execution diverged:\n{}",
        report.text
    );
}

#[test]
fn negative_counterexample_1_divergent_exceptional_copy_is_refused() {
    let dir = ScratchDir::new("t3_neg1");
    compile_java8(dir.path(), &[("AbruptFinallySample.java", C3_SOURCE)]);
    let mut bytes = fs::read(dir.path().join("AbruptFinallySample.class")).unwrap();
    let (code_start, code_len) = find_method_code_span(&bytes, "retOverride");
    let code = &mut bytes[code_start..code_start + code_len];
    // Mutate the exceptional copy's `iconst_3` (0x06) to `iconst_4` (0x07), making normal vs
    // exceptional `finally` return different values (3 vs 4).
    let last_iconst_3 = code
        .iter()
        .rposition(|&b| b == 0x06)
        .expect("exceptional iconst_3 found");
    code[last_iconst_3] = 0x07;
    fs::write(dir.path().join("AbruptFinallySample.class"), &bytes).unwrap();
    // Mutated classfile remains JVM-verifier valid.
    let _ = run_java(dir.path(), "AbruptFinallySample");

    let jar = store_jar(&[(b"AbruptFinallySample.class", &bytes)]);
    let snapshot = open_snapshot(jar);
    let report = recover_class_source(&snapshot, "AbruptFinallySample");
    let method = recover_method(&report, "retOverride");
    let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
        panic!("expected recovered outcome");
    };
    assert_ne!(
        mrep.quality,
        Quality::Structured,
        "divergent normal vs exceptional copy MUST be refused:\n{}",
        method.text
    );
}

#[test]
fn negative_counterexample_2_exceptional_copy_reading_primary_is_refused() {
    let source = r#"
public class ReadPrimaryNeg {
    static int touch(Object x) { return x == null ? 0 : 1; }
    static int step(int x) { return x; }

    @SuppressWarnings("finally")
    public static int run(Object arg) {
        try {
            return step(1);
        } finally {
            touch(arg);
            return step(3);
        }
    }

    public static void main(String[] args) {
        System.out.println(run("ok"));
    }
}
"#;
    let dir = ScratchDir::new("t3_neg2");
    compile_java8(dir.path(), &[("ReadPrimaryNeg.java", source)]);
    let mut bytes = fs::read(dir.path().join("ReadPrimaryNeg.class")).unwrap();
    let (code_start, code_len) = find_method_code_span(&bytes, "run");
    let code = &mut bytes[code_start..code_start + code_len];
    // Handler stores primary into slot 2 (`astore_2` = 0x4d) and calls `aload_0` (0x2a) before
    // `touch(Object)`. Patch the handler's `aload_0` (0x2a) to `aload_2` (0x2c) so it reads `primary`!
    let astore_2 = code
        .iter()
        .position(|&b| b == 0x4d)
        .expect("handler astore_2 found");
    let aload_0_in_handler = code[astore_2..]
        .iter()
        .position(|&b| b == 0x2a)
        .expect("handler aload_0 found")
        + astore_2;
    code[aload_0_in_handler] = 0x2c; // aload_2 (reads primary!)
    fs::write(dir.path().join("ReadPrimaryNeg.class"), &bytes).unwrap();
    let _ = run_java(dir.path(), "ReadPrimaryNeg");

    let jar = store_jar(&[(b"ReadPrimaryNeg.class", &bytes)]);
    let snapshot = open_snapshot(jar);
    let report = recover_class_source(&snapshot, "ReadPrimaryNeg");
    let method = recover_method(&report, "run");
    let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
        panic!("expected recovered outcome");
    };
    assert_ne!(
        mrep.quality,
        Quality::Structured,
        "exceptional copy reading primary MUST be refused:\n{}",
        method.text
    );
}

#[test]
fn negative_counterexample_3_catch_all_falling_through_to_join_without_athrow_is_refused() {
    let source = r#"
public class SwallowJoinNeg {
    static int step(int x) { return x; }

    @SuppressWarnings("finally")
    public static int run(boolean override) {
        try {
            step(1);
        } finally {
            step(2);
            if (override) {
                return step(3);
            }
        }
        return step(4);
    }

    public static void main(String[] args) {
        System.out.println(run(false) + "," + run(true));
    }
}
"#;
    let dir = ScratchDir::new("t3_neg3");
    compile_java8(dir.path(), &[("SwallowJoinNeg.java", source)]);
    let mut bytes = fs::read(dir.path().join("SwallowJoinNeg.class")).unwrap();
    let (code_start, code_len) = find_method_code_span(&bytes, "run");
    let code = &mut bytes[code_start..code_start + code_len];
    // Find the two `ifeq` (0x99) instructions: first is in normal copy (jumping to `join`),
    // second is in exceptional copy (jumping to `aload_1; athrow`).
    let ifeqs: Vec<usize> = code
        .iter()
        .enumerate()
        .filter_map(|(i, &b)| (b == 0x99).then_some(i))
        .collect();
    assert_eq!(ifeqs.len(), 2, "expected 2 ifeq instructions");
    let norm_ifeq = ifeqs[0];
    let exc_ifeq = ifeqs[1];
    let norm_offset = i16::from_be_bytes([code[norm_ifeq + 1], code[norm_ifeq + 2]]);
    let join_bci = (norm_ifeq as i32 + norm_offset as i32) as usize;
    let new_exc_offset = (join_bci as i32 - exc_ifeq as i32) as i16;
    code[exc_ifeq + 1..exc_ifeq + 3].copy_from_slice(&new_exc_offset.to_be_bytes());
    fs::write(dir.path().join("SwallowJoinNeg.class"), &bytes).unwrap();
    let _ = run_java(dir.path(), "SwallowJoinNeg");

    let jar = store_jar(&[(b"SwallowJoinNeg.class", &bytes)]);
    let snapshot = open_snapshot(jar);
    let report = recover_class_source(&snapshot, "SwallowJoinNeg");
    let method = recover_method(&report, "run");
    let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
        panic!("expected recovered outcome");
    };
    assert_ne!(
        mrep.quality,
        Quality::Structured,
        "catch-all jumping to join without athrow MUST be refused:\n{}",
        method.text
    );
}

#[test]
fn negative_counterexample_4_jls1421_abrupt_finally_in_for_update_never_emits_uncompilable_structured_for()
 {
    let source = r#"
public class ForUpdateNeg {
    static int step(int x) { return x; }

    @SuppressWarnings("finally")
    public static int run(int n, boolean override) {
        for (int i = 0; i < n; i++) {
            try {
                step(i);
            } finally {
                step(99);
                if (override) {
                    return 7;
                }
            }
        }
        return 0;
    }

    public static void main(String[] args) {
        System.out.println(run(2, true) + "," + run(0, true));
    }
}
"#;
    let dir = ScratchDir::new("t3_neg4");
    compile_java8(dir.path(), &[("ForUpdateNeg.java", source)]);
    let mut bytes = fs::read(dir.path().join("ForUpdateNeg.class")).unwrap();
    let (code_start, code_len) = find_method_code_span(&bytes, "run");
    let code = &mut bytes[code_start..code_start + code_len];
    // Mutate BOTH `iload_1; ifeq <target>` (0x1b 0x99 xx yy) in `finally` into 4 `nop`s so both
    // copies unconditionally return 7 while the `for` header (`i++`) remains in the classfile.
    let mut patched = 0;
    let mut i = 0;
    while i + 4 <= code.len() {
        if code[i] == 0x1b && code[i + 1] == 0x99 {
            code[i..i + 4].fill(0x00);
            patched += 1;
            i += 4;
        } else {
            i += 1;
        }
    }
    assert_eq!(
        patched, 2,
        "expected to patch both normal and exceptional ifeq"
    );
    fs::write(dir.path().join("ForUpdateNeg.class"), &bytes).unwrap();
    let _ = run_java(dir.path(), "ForUpdateNeg");

    let jar = store_jar(&[(b"ForUpdateNeg.class", &bytes)]);
    let snapshot = open_snapshot(jar);
    let report = recover_class_source(&snapshot, "ForUpdateNeg");
    let method = recover_method(&report, "run");
    let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
        panic!("expected recovered outcome");
    };
    // Either `run` is refused as Fallback OR if structured (e.g. as a `while` loop without an
    // unreachable `for` update!), the emitted class MUST compile cleanly under `javac --release 8`!
    if mrep.quality == Quality::Structured {
        let re_dir = ScratchDir::new("t3_neg4_re");
        compile_java8(re_dir.path(), &[("ForUpdateNeg.java", &report.text)]);
    } else {
        assert_ne!(mrep.quality, Quality::Structured);
    }
}

/// Returns `(code_start, code_len, exc_start, exc_count)` for a named method in a classfile.
fn find_method_code_and_exc(bytes: &[u8], target_method: &str) -> (usize, usize, usize, usize) {
    let (code_start, code_len) = find_method_code_span(bytes, target_method);
    let exc_count = read_u16(bytes, code_start + code_len) as usize;
    let exc_start = code_start + code_len + 2;
    (code_start, code_len, exc_start, exc_count)
}

#[test]
fn p1_1_foreign_exception_row_targeting_abrupt_finally_handler_is_refused() {
    let source = r#"
public class ForeignRowAbruptFinally {
    static int step(int x) { return x; }

    @SuppressWarnings("finally")
    public static int run(boolean first) {
        if (first) {
            try {
                step(1);
                throw new IllegalArgumentException("a");
            } finally {
                step(2);
                return 7;
            }
        }
        try {
            step(3);
            throw new IllegalArgumentException("b");
        } catch (Throwable t) {
            return 9;
        }
    }

    public static void main(String[] args) {
        System.out.println(run(true) + "," + run(false));
    }
}
"#;
    let dir = ScratchDir::new("t3_p1_1_foreign_row");
    compile_java8(dir.path(), &[("ForeignRowAbruptFinally.java", source)]);
    let mut bytes = fs::read(dir.path().join("ForeignRowAbruptFinally.class")).unwrap();
    let (_, _, exc_start, exc_count) = find_method_code_and_exc(&bytes, "run");
    assert!(exc_count >= 2, "expected at least 2 exception rows");
    // Row 0 is the first try's catch-all `finally` handler; the last row is the second try's
    // `catch (Throwable)`. Redirect the second try's row to target the first try's `finally`
    // handler (`handler_pc` of row 0)!
    let first_handler_pc = read_u16(&bytes, exc_start + 4);
    let last_row = exc_start + (exc_count - 1) * 8;
    assert_ne!(
        read_u16(&bytes, last_row + 4),
        first_handler_pc,
        "second try should initially target its own catch handler"
    );
    bytes[last_row + 4..last_row + 6].copy_from_slice(&first_handler_pc.to_be_bytes());
    fs::write(dir.path().join("ForeignRowAbruptFinally.class"), &bytes).unwrap();
    // Mutated classfile remains verifier-valid under `java -Xverify:all`!
    let _ = run_java(dir.path(), "ForeignRowAbruptFinally");

    let jar = store_jar(&[(b"ForeignRowAbruptFinally.class", &bytes)]);
    let snapshot = open_snapshot(jar);
    let report = recover_class_source(&snapshot, "ForeignRowAbruptFinally");
    let method = recover_method(&report, "run");
    let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
        panic!("expected recovered outcome");
    };
    assert_ne!(
        mrep.quality,
        Quality::Structured,
        "foreign exception row targeting AbruptTerminal finally handler MUST be refused:\n{}",
        method.text
    );
}

#[test]
fn p1_2_jls1421_mixed_if_else_return_and_intercepted_try_continue_refused_cleanly() {
    // Subcase (a): `if (c) { try ... finally { return 1; } } else { return 2; }` followed by
    // trailing statement (`return step(3);`) -> mutated from conditional to unconditional abrupt
    // finally so both arms complete abruptly; JLS §14.21 gate must refuse AbruptTerminal.
    let source_a = r#"
public class MixedIfTrailingNeg {
    static int step(int x) { return x; }

    @SuppressWarnings("finally")
    public static int run(boolean c, boolean override) {
        if (c) {
            try {
                step(1);
            } finally {
                step(2);
                if (override) {
                    return 1;
                }
            }
        } else {
            return 2;
        }
        return step(3);
    }

    public static void main(String[] args) {
        System.out.println(run(true, true) + "," + run(false, true));
    }
}
"#;
    let dir_a = ScratchDir::new("t3_p1_2a");
    compile_java8(dir_a.path(), &[("MixedIfTrailingNeg.java", source_a)]);
    let mut bytes_a = fs::read(dir_a.path().join("MixedIfTrailingNeg.class")).unwrap();
    let (code_start_a, code_len_a) = find_method_code_span(&bytes_a, "run");
    let code_a = &mut bytes_a[code_start_a..code_start_a + code_len_a];
    // NOP both `iload_1; ifeq` (0x1b 0x99 xx yy) in `finally` so `finally` unconditionally returns 1.
    let mut patched_a = 0;
    let mut i = 0;
    while i + 4 <= code_a.len() {
        if code_a[i] == 0x1b && code_a[i + 1] == 0x99 {
            code_a[i..i + 4].fill(0x00);
            patched_a += 1;
            i += 4;
        } else {
            i += 1;
        }
    }
    assert_eq!(
        patched_a, 2,
        "expected 2 ifeq instructions in MixedIfTrailingNeg"
    );
    fs::write(dir_a.path().join("MixedIfTrailingNeg.class"), &bytes_a).unwrap();
    let _ = run_java(dir_a.path(), "MixedIfTrailingNeg");

    let snap_a = open_snapshot(store_jar(&[(b"MixedIfTrailingNeg.class", &bytes_a)]));
    let rep_a = recover_class_source(&snap_a, "MixedIfTrailingNeg");
    let method_a = recover_method(&rep_a, "run");
    let ClassSourceOutcome::Recovered { report: mrep_a, .. } = &method_a.outcome else {
        panic!("expected recovered outcome");
    };
    if mrep_a.quality == Quality::Structured {
        let re_dir = ScratchDir::new("t3_p1_2a_re");
        compile_java8(re_dir.path(), &[("MixedIfTrailingNeg.java", &rep_a.text)]);
    } else {
        assert_ne!(mrep_a.quality, Quality::Structured);
    }

    // Subcase (b): `for (int i = 0; i < n; i++) { try { if (c) continue; step(i); } finally { return 1; } }`
    // mutated from conditional to unconditional abrupt finally -> `continue` inside `try` is
    // intercepted by `finally` and cannot make `i++` reachable per JLS §14.21!
    let source_b = r#"
public class InterceptedContinueForNeg {
    static int step(int x) { return x; }

    @SuppressWarnings("finally")
    public static int run(int n, boolean c, boolean override) {
        for (int i = 0; i < n; i++) {
            try {
                if (c) {
                    continue;
                }
                step(i);
            } finally {
                step(99);
                if (override) {
                    return 1;
                }
            }
        }
        return 0;
    }

    public static void main(String[] args) {
        System.out.println(run(2, true, true) + "," + run(0, false, true));
    }
}
"#;
    let dir_b = ScratchDir::new("t3_p1_2b");
    compile_java8(
        dir_b.path(),
        &[("InterceptedContinueForNeg.java", source_b)],
    );
    let mut bytes_b = fs::read(dir_b.path().join("InterceptedContinueForNeg.class")).unwrap();
    let (code_start_b, code_len_b) = find_method_code_span(&bytes_b, "run");
    let code_b = &mut bytes_b[code_start_b..code_start_b + code_len_b];
    // `override` is local slot 2 (`iload_2` = 0x1c); NOP every `iload_2; ifeq` (0x1c 0x99 xx yy).
    let mut patched_b = 0;
    let mut j = 0;
    while j + 4 <= code_b.len() {
        if code_b[j] == 0x1c && code_b[j + 1] == 0x99 {
            code_b[j..j + 4].fill(0x00);
            patched_b += 1;
            j += 4;
        } else {
            j += 1;
        }
    }
    assert!(
        patched_b >= 2,
        "expected >=2 ifeq copies in InterceptedContinueForNeg, found {patched_b}"
    );
    fs::write(
        dir_b.path().join("InterceptedContinueForNeg.class"),
        &bytes_b,
    )
    .unwrap();
    let _ = run_java(dir_b.path(), "InterceptedContinueForNeg");

    let snap_b = open_snapshot(store_jar(&[(b"InterceptedContinueForNeg.class", &bytes_b)]));
    let rep_b = recover_class_source(&snap_b, "InterceptedContinueForNeg");
    let method_b = recover_method(&rep_b, "run");
    let ClassSourceOutcome::Recovered { report: mrep_b, .. } = &method_b.outcome else {
        panic!("expected recovered outcome");
    };
    if mrep_b.quality == Quality::Structured {
        let re_dir = ScratchDir::new("t3_p1_2b_re");
        compile_java8(
            re_dir.path(),
            &[("InterceptedContinueForNeg.java", &rep_b.text)],
        );
    } else {
        assert_ne!(mrep_b.quality, Quality::Structured);
    }
}

#[test]
fn p0_5_conditional_abrupt_finally_in_if_inside_catch_never_steals_else_arm() {
    let source = r#"
public class CondAbruptInIfInCatch {
    @SuppressWarnings("finally")
    public static String run(boolean outerBoom, boolean enter, boolean override) {
        StringBuilder sb = new StringBuilder();
        try {
            if (outerBoom) {
                throw new RuntimeException("outer");
            }
            sb.append("outer-ok");
        } catch (RuntimeException outer) {
            sb.append("outer-catch:");
            if (enter) {
                try {
                    sb.append("try");
                } finally {
                    sb.append("|fin");
                    if (override) {
                        return sb.append("|early").toString();
                    }
                }
            }
            sb.append("|out-end");
        }
        return sb.toString();
    }

    public static void main(String[] args) {
        System.out.println(
            run(false, true, false)
                + "/"
                + run(true, false, false)
                + "/"
                + run(true, true, false)
                + "/"
                + run(true, true, true)
        );
    }
}
"#;
    let mut legs: Vec<(&str, Option<PathBuf>)> = vec![("jdk23_rel8", None)];
    if let Some(javac8) = find_corretto8_javac() {
        legs.push(("corretto8", Some(javac8)));
    }
    for (tag, javac8_opt) in legs {
        let orig_dir = ScratchDir::new(&format!("t3_p0_5_{tag}_orig"));
        if let Some(javac8) = javac8_opt.as_deref() {
            compile_with_corretto8(
                javac8,
                orig_dir.path(),
                &[("CondAbruptInIfInCatch.java", source)],
            );
        } else {
            compile_java8(orig_dir.path(), &[("CondAbruptInIfInCatch.java", source)]);
        }
        let expected_out = run_java(orig_dir.path(), "CondAbruptInIfInCatch");
        let jar = build_jar_from_dir(orig_dir.path(), &["CondAbruptInIfInCatch.class"]);
        let snap = open_snapshot(jar);
        let report = recover_class_source(&snap, "CondAbruptInIfInCatch");
        let method = recover_method(&report, "run");
        let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
            panic!("{tag}::CondAbruptInIfInCatch::run was not recovered");
        };
        if mrep.quality == Quality::Structured {
            let rec_dir = ScratchDir::new(&format!("t3_p0_5_{tag}_rec"));
            compile_java8(
                rec_dir.path(),
                &[("CondAbruptInIfInCatch.java", &report.text)],
            );
            let actual_out = run_java(rec_dir.path(), "CondAbruptInIfInCatch");
            assert_eq!(
                actual_out, expected_out,
                "{tag}::CondAbruptInIfInCatch: silent miscompilation (stolen else arm)!\n{}",
                report.text
            );
        }
    }
}
