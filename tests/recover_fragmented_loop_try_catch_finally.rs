//! Task 5.1 (T5 — `D2` Gates 2–3): Fragmented `try/catch/finally` inside nested loops with
//! cleanup-verified `break`/`continue` transfers and catch-slot reuse across protected `try`
//! bodies wrapped by `Region::Guard`.
//!
//! All positive and deformed tests go through the public `Engine::class_source_with_evidence`
//! path, recompile recovered Java sources under `javac --release 8` (and Corretto 8 when
//! available), and verify exact execution equivalence under `java -Xverify:all`.

mod common;

use common::{
    ScratchDir, compile_java8, java_tool, open_snapshot, recover_class_source, store_jar,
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

fn find_corretto8_java() -> Option<PathBuf> {
    let candidate = PathBuf::from(
        "/Users/lordcasser/Library/Java/JavaVirtualMachines/corretto-1.8.0_432/Contents/Home/bin/java",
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

fn run_java_with(java_bin: &Path, dir: &Path, main_class: &str) -> String {
    let output = Command::new(java_bin)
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

fn recover_method<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("method `{name}` not found in report"))
}

fn assert_structured_no_fallback(method: &ClassSourceMethod, label: &str) {
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!("{label} was not recovered: {:?}", method.outcome);
    };
    assert!(
        report.fallbacks.is_empty(),
        "{label} must have no fallbacks: {:?}\n{}",
        report.fallbacks,
        method.text
    );
    assert!(
        !method.text.contains("@bytecode"),
        "{label} must not contain @bytecode:\n{}",
        method.text
    );
    assert_eq!(
        report.quality,
        Quality::Structured,
        "{label} quality must be Structured:\n{}",
        method.text
    );
}

fn assert_refused_not_structured(method: &ClassSourceMethod, label: &str) {
    let structured_clean = match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => {
            report.quality == Quality::Structured
                && report.fallbacks.is_empty()
                && !method.text.contains("@bytecode")
        }
        _ => false,
    };
    assert!(
        !structured_clean,
        "{label} MUST be refused (not cleanly recovered as Structured):\n{}",
        method.text
    );
}

fn recover_from_jar(jar: Vec<u8>, internal_name: &str) -> ClassSourceReport {
    let snapshot = open_snapshot(jar);
    let mut budget = task_budget(&[]).expect("budget");
    recover_class_source(
        &snapshot,
        internal_name,
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    )
}

fn verify_roundtrip_both_compilers(
    tag: &str,
    java_rel_path: &str,
    class_internal: &str,
    main_class: &str,
    checked_methods: &[&str],
    source: &str,
) -> String {
    let class_entry = format!("{class_internal}.class");

    // Leg 1: JDK 23 `--release 8`
    let orig_dir = ScratchDir::new(&format!("{tag}_orig23"));
    compile_java8(orig_dir.path(), &[(java_rel_path, source)], false);
    let orig_out = run_java(orig_dir.path(), main_class);

    let jar = build_jar_from_dir(orig_dir.path(), &[&class_entry]);
    let report = recover_from_jar(jar, class_internal);
    for &method_name in checked_methods {
        let m = recover_method(&report, method_name);
        assert_structured_no_fallback(m, &format!("{tag}[jdk23]::{method_name}"));
    }
    assert!(
        !report.text.contains("@bytecode"),
        "{tag}[jdk23] emitted @bytecode:\n{}",
        report.text
    );

    let recompile_dir = ScratchDir::new(&format!("{tag}_re23"));
    compile_java8(
        recompile_dir.path(),
        &[(java_rel_path, &report.text)],
        false,
    );
    let re_out = run_java(recompile_dir.path(), main_class);
    assert_eq!(
        re_out, orig_out,
        "{tag}[jdk23] runtime output diverged:\nrecovered:\n{}",
        report.text
    );

    // Leg 2: Corretto 8 (when available on host)
    if let (Some(javac8), Some(java8)) = (find_corretto8_javac(), find_corretto8_java()) {
        let orig8 = ScratchDir::new(&format!("{tag}_orig8"));
        compile_with_corretto8(&javac8, orig8.path(), &[(java_rel_path, source)]);
        let orig8_out = run_java_with(&java8, orig8.path(), main_class);
        assert_eq!(orig8_out, orig_out, "{tag}[c8] original output mismatch");

        let jar8 = build_jar_from_dir(orig8.path(), &[&class_entry]);
        let report8 = recover_from_jar(jar8, class_internal);
        for &method_name in checked_methods {
            let m = recover_method(&report8, method_name);
            assert_structured_no_fallback(m, &format!("{tag}[corretto8]::{method_name}"));
        }
        assert!(
            !report8.text.contains("@bytecode"),
            "{tag}[corretto8] emitted @bytecode:\n{}",
            report8.text
        );

        let re8 = ScratchDir::new(&format!("{tag}_re8"));
        compile_with_corretto8(&javac8, re8.path(), &[(java_rel_path, &report8.text)]);
        let re8_out = run_java_with(&java8, re8.path(), main_class);
        assert_eq!(
            re8_out, orig8_out,
            "{tag}[corretto8] runtime output diverged:\nrecovered:\n{}",
            report8.text
        );
    }

    report.text
}

// ---------------------------------------------------------------------------
// Minimal classfile Code/ExceptionTable layout reader for adversarial mutations
// ---------------------------------------------------------------------------

fn read_u16(bytes: &[u8], pos: usize) -> u16 {
    u16::from_be_bytes([bytes[pos], bytes[pos + 1]])
}

fn read_u32(bytes: &[u8], pos: usize) -> u32 {
    u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
}

fn write_u16(bytes: &mut [u8], pos: usize, val: u16) {
    bytes[pos..pos + 2].copy_from_slice(&val.to_be_bytes());
}

struct MethodCodeLayout {
    name: String,
    code_start: usize,
    code_len: usize,
    exc_start: usize,
    exc_count: usize,
}

fn parse_method_codes(bytes: &[u8]) -> Vec<MethodCodeLayout> {
    let mut pos = 8;
    let cp_count = read_u16(bytes, pos) as usize;
    pos += 2;
    let mut utf8_by_index = std::collections::BTreeMap::new();
    let mut idx = 1u16;
    while (idx as usize) < cp_count {
        let tag = bytes[pos];
        pos += 1;
        match tag {
            1 => {
                let len = read_u16(bytes, pos) as usize;
                pos += 2;
                utf8_by_index.insert(idx, bytes[pos..pos + len].to_vec());
                pos += len;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => pos += 4,
            5 | 6 => {
                pos += 8;
                idx += 1;
            }
            7 | 8 | 16 | 19 | 20 => pos += 2,
            15 => pos += 3,
            other => panic!("unexpected constant pool tag {other} at {pos}"),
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
    let method_count = read_u16(bytes, pos) as usize;
    pos += 2;
    let mut methods = Vec::new();
    for _ in 0..method_count {
        let name_idx = read_u16(bytes, pos + 2);
        let name = String::from_utf8(utf8_by_index.get(&name_idx).cloned().unwrap_or_default())
            .unwrap_or_default();
        pos += 6;
        let attrs = read_u16(bytes, pos) as usize;
        pos += 2;
        for _ in 0..attrs {
            let attr_name_idx = read_u16(bytes, pos);
            let attr_len = read_u32(bytes, pos + 2) as usize;
            let attr_start = pos + 6;
            if utf8_by_index.get(&attr_name_idx).map(Vec::as_slice) == Some(b"Code") {
                let code_len = read_u32(bytes, attr_start + 4) as usize;
                let code_start = attr_start + 8;
                let exc_count = read_u16(bytes, code_start + code_len) as usize;
                let exc_start = code_start + code_len + 2;
                methods.push(MethodCodeLayout {
                    name: name.clone(),
                    code_start,
                    code_len,
                    exc_start,
                    exc_count,
                });
            }
            pos = attr_start + attr_len;
        }
    }
    methods
}

fn find_method<'a>(methods: &'a [MethodCodeLayout], name: &str) -> &'a MethodCodeLayout {
    methods
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("method `{name}` not found"))
}

// ---------------------------------------------------------------------------
// Positive & Deformed Tests (Public Engine + Recompile + Execute Equivalence)
// ---------------------------------------------------------------------------

const D2_TANGLE_SOURCE: &str = r#"
package bench;

public class WeirdControlFlow {
    public static int tangle(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("zero");
                    }
                    if (v == 5) {
                        continue outer;
                    }
                    if (v == 9) {
                        break outer;
                    }
                    acc += 100 / v;
                }
            } catch (ArithmeticException e) {
                acc -= 7;
                if (acc < 0) {
                    break outer;
                }
            } finally {
                acc += 1;
            }
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            tangle(new int[]{1, 4, 8})
            + "," + tangle(new int[]{-1, 2, 10})
            + "," + tangle(new int[]{0, 2})
        );
    }
}
"#;

#[test]
fn d2_tangle_recovers_and_executes_equivalently_on_both_compilers() {
    let recovered = verify_roundtrip_both_compilers(
        "d2_tangle",
        "bench/WeirdControlFlow.java",
        "bench/WeirdControlFlow",
        "bench.WeirdControlFlow",
        &["tangle", "main"],
        D2_TANGLE_SOURCE,
    );
    assert!(
        recovered.contains("continue ") && recovered.contains("break "),
        "recovered tangle must retain labeled continue and break:\n{recovered}"
    );
    assert!(
        recovered.contains("finally"),
        "recovered tangle must retain finally block:\n{recovered}"
    );
}

const DEFORMED_SHIFTED_AND_TRAILING_TRY_STMTS: &str = r#"
package alt.pkg;

public class RenamedLoopGuard {
    public static int weaveShifted(int seed, int[] values) {
        int pad = seed * 3 + 1;
        int total = pad - pad;
        int offset = 0;
        if (seed == 999) {
            total += 42;
        }
        outerLoop:
        for (int idx = offset; idx < values.length; idx++) {
            try {
                for (int step = 0; step < 3; step++) {
                    int probe = values[idx] + step;
                    if (probe == 0) {
                        throw new ArithmeticException("boom-" + step);
                    }
                    if (probe == 5) {
                        continue outerLoop;
                    }
                    if (probe == 9) {
                        break outerLoop;
                    }
                    total += 100 / probe;
                }
                // Extra statement AFTER inner loop inside try:
                // proves `continue outerLoop` MUST NOT lower to inner `break`!
                total += 1000;
            } catch (ArithmeticException ex) {
                total -= 7;
                if (total < 0) {
                    break outerLoop;
                }
                // Reads ex.getMessage() while sharing slot with inner `int step`!
                total += ex.getMessage().length();
            } finally {
                total += 1;
            }
        }
        return total;
    }

    public static void main(String[] args) {
        System.out.println(
            weaveShifted(7, new int[]{1, 4, 8})
            + "," + weaveShifted(7, new int[]{-1, 2, 10})
            + "," + weaveShifted(7, new int[]{0, 2})
            + "," + weaveShifted(7, new int[]{4, 1, 2})
        );
    }
}
"#;

#[test]
fn deformed_renamed_shifted_trailing_try_statements_and_catch_slot_message_read() {
    let recovered = verify_roundtrip_both_compilers(
        "d2_deformed_trailing",
        "alt/pkg/RenamedLoopGuard.java",
        "alt/pkg/RenamedLoopGuard",
        "alt.pkg.RenamedLoopGuard",
        &["weaveShifted", "main"],
        DEFORMED_SHIFTED_AND_TRAILING_TRY_STMTS,
    );
    assert!(
        recovered.contains("continue "),
        "must preserve labeled continue outer (distinct from inner break):\n{recovered}"
    );
    assert!(
        recovered.contains("getMessage()"),
        "catch body must preserve ex.getMessage() while sharing slot with inner loop var:\n{recovered}"
    );
}

const INNER_CONTINUE_VS_OUTER_CONTINUE_SOURCE: &str = r#"
public class InnerVsOuterContinue {
    public static int run(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 4; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("z");
                    }
                    if (v == 3) {
                        continue;
                    }
                    if (v == 6) {
                        continue outer;
                    }
                    if (v == 11) {
                        break outer;
                    }
                    acc += 60 / v;
                }
                acc += 50;
            } catch (ArithmeticException e) {
                acc -= 5;
                if (acc < 0) {
                    break outer;
                }
            } finally {
                acc += 2;
            }
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            run(new int[]{1, 2, 5, 10})
            + "," + run(new int[]{-1, 3, 7})
            + "," + run(new int[]{0, 4})
        );
    }
}
"#;

#[test]
fn inner_continue_vs_outer_continue_with_finally_and_trailing_statement() {
    verify_roundtrip_both_compilers(
        "d2_inner_vs_outer_continue",
        "InnerVsOuterContinue.java",
        "InnerVsOuterContinue",
        "InnerVsOuterContinue",
        &["run", "main"],
        INNER_CONTINUE_VS_OUTER_CONTINUE_SOURCE,
    );
}

const TRY_CATCH_NO_FINALLY_SOURCE: &str = r#"
public class FragmentedTryCatchNoFinally {
    public static int withoutFinally(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("zero");
                    }
                    if (v == 5) {
                        continue outer;
                    }
                    if (v == 9) {
                        break outer;
                    }
                    acc += 100 / v;
                }
                acc += 10;
            } catch (ArithmeticException e) {
                acc -= 7;
                if (acc < 0) {
                    break outer;
                }
                acc += e.getMessage().length();
            }
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            withoutFinally(new int[]{1, 4, 8})
            + "," + withoutFinally(new int[]{-1, 2, 10})
            + "," + withoutFinally(new int[]{0, 2})
        );
    }
}
"#;

#[test]
fn fragmented_try_catch_without_finally_in_nested_loop_recovers_equivalently() {
    verify_roundtrip_both_compilers(
        "d2_no_finally",
        "FragmentedTryCatchNoFinally.java",
        "FragmentedTryCatchNoFinally",
        "FragmentedTryCatchNoFinally",
        &["withoutFinally", "main"],
        TRY_CATCH_NO_FINALLY_SOURCE,
    );
}

const THREE_DEEP_NESTED_LOOPS_SOURCE: &str = r#"
public class ThreeDeepNestedLoops {
    public static int triple(int[] xs) {
        int acc = 0;
        top:
        for (int a = 0; a < xs.length; a++) {
            mid:
            for (int b = 0; b < 2; b++) {
                try {
                    for (int c = 0; c < 3; c++) {
                        int v = xs[a] + b * 2 + c;
                        if (v == 0) {
                            throw new ArithmeticException("zero");
                        }
                        if (v == 4) {
                            continue mid;
                        }
                        if (v == 7) {
                            continue top;
                        }
                        if (v == 11) {
                            break mid;
                        }
                        if (v == 15) {
                            break top;
                        }
                        acc += 120 / v;
                    }
                    acc += 30;
                } catch (ArithmeticException e) {
                    acc -= 9;
                    if (acc < -20) {
                        break top;
                    }
                    if (acc < 0) {
                        continue top;
                    }
                } finally {
                    acc += 1;
                }
                acc += 5;
            }
            acc += 100;
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            triple(new int[]{1, 3, 6, 10, 14})
            + "," + triple(new int[]{-2, 0, 5, 9})
            + "," + triple(new int[]{0, 0, 2})
        );
    }
}
"#;

#[test]
fn three_deep_nested_loops_with_fragmented_try_catch_finally_and_post_try_statements() {
    verify_roundtrip_both_compilers(
        "d2_three_deep",
        "ThreeDeepNestedLoops.java",
        "ThreeDeepNestedLoops",
        "ThreeDeepNestedLoops",
        &["triple", "main"],
        THREE_DEEP_NESTED_LOOPS_SOURCE,
    );
}

const MULTICATCH_AND_SAVED_RETURN_FRAGMENTED_SOURCE: &str = r#"
public class FragmentedMultiCatchAndReturn {
    public static int mix(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("ae");
                    }
                    if (v == 1) {
                        throw new IllegalArgumentException("iae");
                    }
                    if (v == 5) {
                        continue outer;
                    }
                    if (v == 9) {
                        break outer;
                    }
                    if (v == 12) {
                        return acc + 77;
                    }
                    acc += 100 / v;
                }
                acc += 10;
            } catch (ArithmeticException | IllegalArgumentException e) {
                acc -= 7;
                if (acc < 0) {
                    break outer;
                }
                acc += e.getMessage().length();
            } finally {
                acc += 1;
            }
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            mix(new int[]{2, 4, 8})
            + "," + mix(new int[]{0, 3, 11})
            + "," + mix(new int[]{1, 2, 12})
        );
    }
}
"#;

#[test]
fn fragmented_multicatch_with_saved_return_and_catch_message_recovers_equivalently() {
    verify_roundtrip_both_compilers(
        "d2_multicatch_return",
        "FragmentedMultiCatchAndReturn.java",
        "FragmentedMultiCatchAndReturn",
        "FragmentedMultiCatchAndReturn",
        &["mix", "main"],
        MULTICATCH_AND_SAVED_RETURN_FRAGMENTED_SOURCE,
    );
}

// ---------------------------------------------------------------------------
// Adversarial Negative Counterexamples (ALL 4 MUST BE REFUSED)
// ---------------------------------------------------------------------------

#[test]
fn adversarial_1_bypassing_finally_on_continue_edge_is_refused() {
    let dir = ScratchDir::new("d2_adv1_bypass");
    compile_java8(
        dir.path(),
        &[("bench/WeirdControlFlow.java", D2_TANGLE_SOURCE)],
        false,
    );
    let orig_bytes = fs::read(dir.path().join("bench/WeirdControlFlow.class")).expect("read class");

    // Variant 1A: replace the `iinc 1, 1` (`0x84 0x01 0x01`) in the first gap `[45, 51)` with
    // `nop; nop; nop`, so `if (v == 5)` jumps straight to `112` WITHOUT executing `finally`.
    let mut mutated_nop = orig_bytes.clone();
    let methods = parse_method_codes(&mutated_nop);
    let m = find_method(&methods, "tangle");
    // Locate the first gap start (`end_bci` of row 0).
    let gap1_bci = read_u16(&mutated_nop, m.exc_start + 2) as usize;
    assert_eq!(
        &mutated_nop[m.code_start + gap1_bci..m.code_start + gap1_bci + 3],
        &[0x84, 0x01, 0x01],
        "expected iinc 1, 1 at first gap"
    );
    mutated_nop[m.code_start + gap1_bci..m.code_start + gap1_bci + 3]
        .copy_from_slice(&[0x00, 0x00, 0x00]);

    let jar_nop = store_jar(&[(b"bench/WeirdControlFlow.class", &mutated_nop)]);
    let report = recover_from_jar(jar_nop, "bench/WeirdControlFlow");
    let method = recover_method(&report, "tangle");
    assert_refused_not_structured(method, "adversarial_1a_nop_bypass_finally");

    // Variant 1B: extend segment S_1's exception rows (named row 0 & try_any row 3) over the
    // `goto 112` instruction and replace `iinc 1, 1; goto 112` with `goto 112; nop; nop; nop`
    // so a protected block jumps straight out of `try` to `112` bypassing `finally` completely!
    let mut mutated_direct = orig_bytes;
    let goto_rel_offset = read_u16(&mutated_direct, m.code_start + gap1_bci + 4) as i16;
    let target_bci = ((gap1_bci + 3) as isize + goto_rel_offset as isize) as usize;
    let new_rel = (target_bci as isize - gap1_bci as isize) as i16;
    mutated_direct[m.code_start + gap1_bci] = 0xa7; // goto
    mutated_direct[m.code_start + gap1_bci + 1..m.code_start + gap1_bci + 3]
        .copy_from_slice(&new_rel.to_be_bytes());
    mutated_direct[m.code_start + gap1_bci + 3..m.code_start + gap1_bci + 6]
        .copy_from_slice(&[0x00, 0x00, 0x00]);
    // Extend both row 0 and row 3 (`end_bci == gap1_bci`) to cover the `goto` at `gap1_bci..gap1_bci+3`.
    for row_idx in 0..m.exc_count {
        let row_pos = m.exc_start + row_idx * 8;
        if read_u16(&mutated_direct, row_pos + 2) as usize == gap1_bci {
            write_u16(&mut mutated_direct, row_pos + 2, (gap1_bci + 3) as u16);
        }
    }

    let jar_direct = store_jar(&[(b"bench/WeirdControlFlow.class", &mutated_direct)]);
    let report2 = recover_from_jar(jar_direct, "bench/WeirdControlFlow");
    let method2 = recover_method(&report2, "tangle");
    assert_refused_not_structured(method2, "adversarial_1b_direct_jump_bypass_finally");
}

#[test]
fn adversarial_2_gap_with_extra_side_effect_or_throwing_instruction_is_refused() {
    // Subcase 2A: shrink segment S_1 (`[10, 45)`) to `[10, 29)` so the throwing `new AE; athrow`
    // block (`[29, 39)`) and branch sit inside an unprotected gap between S_1 and S_2!
    let dir = ScratchDir::new("d2_adv2_gap");
    compile_java8(
        dir.path(),
        &[("bench/WeirdControlFlow.java", D2_TANGLE_SOURCE)],
        false,
    );
    let orig_bytes = fs::read(dir.path().join("bench/WeirdControlFlow.class")).expect("read class");

    let mut mutated_throw_gap = orig_bytes;
    let methods = parse_method_codes(&mutated_throw_gap);
    let m = find_method(&methods, "tangle");
    let first_start = read_u16(&mutated_throw_gap, m.exc_start) as usize;
    let first_end = read_u16(&mutated_throw_gap, m.exc_start + 2) as usize;
    // Find the `athrow` (0xbf) inside S_1.
    let athrow_bci = (first_start..first_end)
        .find(|&bci| mutated_throw_gap[m.code_start + bci] == 0xbf)
        .expect("athrow inside S_1");
    for row_idx in 0..m.exc_count {
        let row_pos = m.exc_start + row_idx * 8;
        if read_u16(&mutated_throw_gap, row_pos) as usize == first_start
            && read_u16(&mutated_throw_gap, row_pos + 2) as usize == first_end
        {
            write_u16(&mut mutated_throw_gap, row_pos + 2, athrow_bci as u16);
        }
    }
    let jar_throw = store_jar(&[(b"bench/WeirdControlFlow.class", &mutated_throw_gap)]);
    let report = recover_from_jar(jar_throw, "bench/WeirdControlFlow");
    assert_refused_not_structured(
        recover_method(&report, "tangle"),
        "adversarial_2a_throwing_instruction_in_gap",
    );

    // Subcase 2B: gap contains an extra unprotected side effect (`iinc 1, 2`) not present in
    // `finally_handler` (`finally { acc += 1; acc += 2; }` mutated so handler drops `acc += 2`
    // -> `nop; nop; nop`, leaving gap1 with an extra `iinc 1, 2` side effect).
    let two_inc_source = D2_TANGLE_SOURCE.replace("acc += 1;", "acc += 1; acc += 2;");
    let dir2 = ScratchDir::new("d2_adv2b_extra_side_effect");
    compile_java8(
        dir2.path(),
        &[("bench/WeirdControlFlow.java", &two_inc_source)],
        false,
    );
    let mut mutated_extra =
        fs::read(dir2.path().join("bench/WeirdControlFlow.class")).expect("read class");
    let methods2 = parse_method_codes(&mutated_extra);
    let m2 = find_method(&methods2, "tangle");
    // Find `finally_handler` (`catch_type == 0`, highest handler_bci) and NOP its second `iinc 1, 2`.
    let finally_handler_bci = (0..m2.exc_count)
        .filter_map(|i| {
            let p = m2.exc_start + i * 8;
            (read_u16(&mutated_extra, p + 6) == 0).then(|| read_u16(&mutated_extra, p + 4) as usize)
        })
        .max()
        .expect("finally handler");
    let second_iinc = (finally_handler_bci..m2.code_len - 3)
        .find(|&bci| {
            mutated_extra[m2.code_start + bci..m2.code_start + bci + 3] == [0x84, 0x01, 0x02]
        })
        .expect("iinc 1, 2 inside finally handler");
    mutated_extra[m2.code_start + second_iinc..m2.code_start + second_iinc + 3]
        .copy_from_slice(&[0x00, 0x00, 0x00]);

    let jar_extra = store_jar(&[(b"bench/WeirdControlFlow.class", &mutated_extra)]);
    let report2 = recover_from_jar(jar_extra, "bench/WeirdControlFlow");
    assert_refused_not_structured(
        recover_method(&report2, "tangle"),
        "adversarial_2b_extra_unprotected_side_effect_in_gap",
    );
}

#[test]
fn adversarial_3_jump_into_interior_of_try_body_is_refused() {
    // Compile a `tangle` variant with a pre-try conditional `if (xs.length == 99) { acc += 1; }`
    // and mutate the branch target to jump directly into the interior of `try` (start of S_2!).
    let source = r#"
package bench;

public class InteriorJumpTangle {
    public static int tangle(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            if (xs[i] == 777) {
                acc += 1;
            }
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("zero");
                    }
                    if (v == 5) {
                        continue outer;
                    }
                    if (v == 9) {
                        break outer;
                    }
                    acc += 100 / v;
                }
            } catch (ArithmeticException e) {
                acc -= 7;
                if (acc < 0) {
                    break outer;
                }
            } finally {
                acc += 1;
            }
        }
        return acc;
    }
}
"#;
    let dir = ScratchDir::new("d2_adv3_interior");
    compile_java8(
        dir.path(),
        &[("bench/InteriorJumpTangle.java", source)],
        false,
    );
    let mut mutated =
        fs::read(dir.path().join("bench/InteriorJumpTangle.class")).expect("read class");
    let methods = parse_method_codes(&mutated);
    let m = find_method(&methods, "tangle");
    let s1_start = read_u16(&mutated, m.exc_start) as usize;
    let s2_start = read_u16(&mutated, m.exc_start + 8) as usize;
    assert!(s1_start < s2_start, "expected disjoint S_1 < S_2");
    // Locate the `if_icmpne` (`0xa0`) right before `try` (checking `xs[i] == 777`) and retarget it
    // directly into the interior of `try` at `s2_start`!
    let pre_try_branch = (0..s1_start)
        .rev()
        .find(|&bci| mutated[m.code_start + bci] == 0xa0)
        .expect("pre-try if_icmpne");
    let new_offset = (s2_start as isize - pre_try_branch as isize) as i16;
    mutated[m.code_start + pre_try_branch + 1..m.code_start + pre_try_branch + 3]
        .copy_from_slice(&new_offset.to_be_bytes());

    let jar = store_jar(&[(b"bench/InteriorJumpTangle.class", &mutated)]);
    let report = recover_from_jar(jar, "bench/InteriorJumpTangle");
    assert_refused_not_structured(
        recover_method(&report, "tangle"),
        "adversarial_3_jump_into_try_interior",
    );
}

#[test]
fn adversarial_4_divergent_catch_finally_copy_is_refused() {
    let dir = ScratchDir::new("d2_adv4_divergent");
    compile_java8(
        dir.path(),
        &[("bench/WeirdControlFlow.java", D2_TANGLE_SOURCE)],
        false,
    );
    let orig_bytes = fs::read(dir.path().join("bench/WeirdControlFlow.class")).expect("read class");
    let methods = parse_method_codes(&orig_bytes);
    let m = find_method(&methods, "tangle");

    let catch_handler_bci = read_u16(&orig_bytes, m.exc_start + 4) as usize;
    let finally_handler_bci = (0..m.exc_count)
        .filter_map(|i| {
            let p = m.exc_start + i * 8;
            (read_u16(&orig_bytes, p + 6) == 0).then(|| read_u16(&orig_bytes, p + 4) as usize)
        })
        .max()
        .expect("finally handler");

    // Find all `iinc 1, 1` (`0x84 0x01 0x01`) copies inside the `catch` exits
    // (`[catch_handler_bci, finally_handler_bci)`): there are two (break-outer exit and normal tail).
    let catch_copies: Vec<usize> = (catch_handler_bci..finally_handler_bci - 2)
        .filter(|&bci| orig_bytes[m.code_start + bci..m.code_start + bci + 3] == [0x84, 0x01, 0x01])
        .collect();
    assert!(
        catch_copies.len() >= 2,
        "expected at least 2 catch finally copies, found {catch_copies:?}"
    );

    // Mutate EACH catch `finally` copy independently (`iinc 1, 1` -> `iinc 1, 2`), verify the
    // mutated bytecode still passes `java -Xverify:all`, and confirm jarde refuses to fold it!
    for (idx, copy_bci) in catch_copies.into_iter().enumerate() {
        let mut mutated = orig_bytes.clone();
        mutated[m.code_start + copy_bci + 2] = 0x02; // iinc 1, 2 != iinc 1, 1

        // Confirm mutated classfile is genuinely verifier-valid under `java -Xverify:all`!
        let verify_dir = ScratchDir::new(&format!("d2_adv4_verify_{idx}"));
        let cls_path = verify_dir.path().join("bench/WeirdControlFlow.class");
        fs::create_dir_all(cls_path.parent().unwrap()).expect("mkdir");
        fs::write(&cls_path, &mutated).expect("write mutated class");
        let _ = run_java(verify_dir.path(), "bench.WeirdControlFlow");

        let jar = store_jar(&[(b"bench/WeirdControlFlow.class", &mutated)]);
        let report = recover_from_jar(jar, "bench/WeirdControlFlow");
        assert_refused_not_structured(
            recover_method(&report, "tangle"),
            &format!("adversarial_4_divergent_catch_copy_{idx}"),
        );
    }
}

#[test]
fn p0_1_standalone_break_and_continue_outer_after_inner_loop_preserved_on_both_compilers() {
    let source = r#"
package bench;

public class PostInnerLoopTransfer {
    public static int breakOuterAfterInnerLoop(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("zero");
                    }
                    if (v == 5) {
                        continue outer;
                    }
                    acc += 100 / v;
                }
                break outer;
            } catch (ArithmeticException e) {
                acc -= 7;
            } finally {
                acc += 1;
            }
            acc += 100;
        }
        return acc;
    }

    public static int continueOuterAfterInnerLoop(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("zero");
                    }
                    if (v == 9) {
                        break outer;
                    }
                    acc += 100 / v;
                }
                continue outer;
            } catch (ArithmeticException e) {
                acc -= 7;
            } finally {
                acc += 1;
            }
            acc += 100;
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            breakOuterAfterInnerLoop(new int[] { 1, 4, 8 })
                + ","
                + breakOuterAfterInnerLoop(new int[] { 0, 1, 8 })
                + ","
                + breakOuterAfterInnerLoop(new int[] { 4, 0, 1 })
                + "|"
                + continueOuterAfterInnerLoop(new int[] { 1, 4, 8 })
                + ","
                + continueOuterAfterInnerLoop(new int[] { 0, 1, 8 })
                + ","
                + continueOuterAfterInnerLoop(new int[] { -1, 2, 10 })
        );
    }
}
"#;
    verify_roundtrip_both_compilers(
        "p0_1_post_inner_transfer",
        "bench/PostInnerLoopTransfer.java",
        "bench/PostInnerLoopTransfer",
        "bench.PostInnerLoopTransfer",
        &["breakOuterAfterInnerLoop", "continueOuterAfterInnerLoop"],
        source,
    );
}

#[test]
fn p0_2_and_p0_3_labeled_nonloop_break_done_never_silently_erased() {
    let cases: [(&str, &str, &str); 3] = [
        (
            "BreakDoneInnerLoop",
            "breakDoneInsideInnerLoop",
            r#"
package bench;

public class BreakDoneInnerLoop {
    public static int breakDoneInsideInnerLoop(int[] xs) {
        int acc = 0;
        done: {
            outer:
            for (int i = 0; i < xs.length; i++) {
                try {
                    for (int j = 0; j < 3; j++) {
                        int v = xs[i] + j;
                        if (v == 0) {
                            throw new ArithmeticException("zero");
                        }
                        if (v == 5) {
                            continue outer;
                        }
                        if (v == 9) {
                            break done;
                        }
                        acc += 100 / v;
                    }
                } catch (ArithmeticException e) {
                    acc -= 7;
                } finally {
                    acc += 1;
                }
                acc += 100;
            }
            acc += 1000;
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            breakDoneInsideInnerLoop(new int[] { 1, 4, 8 })
                + ","
                + breakDoneInsideInnerLoop(new int[] { 1, 2 })
        );
    }
}
"#,
        ),
        (
            "BreakDoneCatchEnd",
            "breakDoneAtEndOfCatch",
            r#"
package bench;

public class BreakDoneCatchEnd {
    public static int breakDoneAtEndOfCatch(int[] xs) {
        int acc = 0;
        done: {
            outer:
            for (int i = 0; i < xs.length; i++) {
                try {
                    for (int j = 0; j < 3; j++) {
                        int v = xs[i] + j;
                        if (v == 0) {
                            throw new ArithmeticException("zero");
                        }
                        if (v == 5) {
                            continue outer;
                        }
                        acc += 100 / v;
                    }
                } catch (ArithmeticException e) {
                    acc -= 7;
                    break done;
                } finally {
                    acc += 1;
                }
                acc += 100;
            }
            acc += 1000;
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            breakDoneAtEndOfCatch(new int[] { 0, 2 })
                + ","
                + breakDoneAtEndOfCatch(new int[] { 1, 2 })
        );
    }
}
"#,
        ),
        (
            "BreakDoneTryEnd",
            "breakDoneAtEndOfTry",
            r#"
package bench;

public class BreakDoneTryEnd {
    public static int breakDoneAtEndOfTry(int[] xs) {
        int acc = 0;
        done: {
            outer:
            for (int i = 0; i < xs.length; i++) {
                try {
                    for (int j = 0; j < 3; j++) {
                        int v = xs[i] + j;
                        if (v == 0) {
                            throw new ArithmeticException("zero");
                        }
                        if (v == 5) {
                            continue outer;
                        }
                        acc += 100 / v;
                    }
                    acc += 3;
                    break done;
                } catch (ArithmeticException e) {
                    acc -= 7;
                } finally {
                    acc += 1;
                }
                acc += 100;
            }
            acc += 1000;
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println(
            breakDoneAtEndOfTry(new int[] { 1, 4, 8 })
                + ","
                + breakDoneAtEndOfTry(new int[] { 0, 2 })
        );
    }
}
"#,
        ),
    ];

    let mut legs: Vec<(&str, Option<PathBuf>)> = vec![("jdk23_rel8", None)];
    if let Some(c8) = find_corretto8_javac() {
        legs.push(("corretto8", Some(c8)));
    }
    for (cls_name, method_name, source) in cases {
        let java_rel = format!("bench/{cls_name}.java");
        let cls_rel = format!("bench/{cls_name}.class");
        let internal = format!("bench/{cls_name}");
        let fqcn = format!("bench.{cls_name}");
        for (leg, c8) in &legs {
            let orig_dir = ScratchDir::new(&format!("p0_23_{cls_name}_orig_{leg}"));
            if let Some(javac8) = c8.as_deref() {
                compile_with_corretto8(javac8, orig_dir.path(), &[(&java_rel, source)]);
            } else {
                compile_java8(orig_dir.path(), &[(&java_rel, source)], false);
            }
            let orig_out = run_java(orig_dir.path(), &fqcn);
            let cls_bytes = fs::read(orig_dir.path().join(&cls_rel)).expect("read class");
            let jar = store_jar(&[(cls_rel.as_bytes(), &cls_bytes)]);
            let report = recover_from_jar(jar, &internal);
            let method = recover_method(&report, method_name);
            let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
                panic!("{leg}::{cls_name}::{method_name} was not recovered");
            };
            // Each method MUST independently either refuse (`!= Structured`) OR recompile and
            // execute identically under `java -Xverify:all` (zero silent erasure of `break done;`).
            if mrep.quality == Quality::Structured {
                let re_dir = ScratchDir::new(&format!("p0_23_{cls_name}_re_{leg}"));
                compile_java8(re_dir.path(), &[(&java_rel, &report.text)], false);
                let re_out = run_java(re_dir.path(), &fqcn);
                assert_eq!(
                    re_out, orig_out,
                    "{leg}::{cls_name}: silent miscompilation of labeled non-loop break!\n{}",
                    report.text
                );
            }
        }
    }
}

#[test]
fn p0_4_void_return_stubs_in_fragmented_catch_and_try_preserved_on_both_compilers() {
    let source = r#"
package bench;

public class VoidReturnFragmented {
    static int out;

    public static void voidReturnInCatch(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("zero");
                    }
                    if (v == 5) {
                        continue outer;
                    }
                    if (v == 9) {
                        break outer;
                    }
                    acc += 100 / v;
                }
            } catch (ArithmeticException e) {
                acc -= 7;
                if (acc < 0) {
                    return;
                }
            } finally {
                acc += 1;
                out = acc;
            }
            acc += 100;
        }
    }

    public static void voidReturnAtEndOfTry(int[] xs) {
        int acc = 0;
        outer:
        for (int i = 0; i < xs.length; i++) {
            try {
                for (int j = 0; j < 3; j++) {
                    int v = xs[i] + j;
                    if (v == 0) {
                        throw new ArithmeticException("zero");
                    }
                    if (v == 5) {
                        continue outer;
                    }
                    acc += 100 / v;
                }
                return;
            } catch (ArithmeticException e) {
                acc -= 7;
            } finally {
                acc += 1;
                out = acc;
            }
            acc += 100;
        }
    }

    public static void main(String[] args) {
        out = 0;
        voidReturnInCatch(new int[] { 1, 4, 8 });
        int a = out;
        out = 0;
        voidReturnInCatch(new int[] { 0, 2 });
        int b = out;
        out = 0;
        voidReturnAtEndOfTry(new int[] { 1, 4, 8 });
        int c = out;
        out = 0;
        voidReturnAtEndOfTry(new int[] { 0, 1, 8 });
        int d = out;
        System.out.println(a + "," + b + "|" + c + "," + d);
    }
}
"#;
    verify_roundtrip_both_compilers(
        "p0_4_void_return",
        "bench/VoidReturnFragmented.java",
        "bench/VoidReturnFragmented",
        "bench.VoidReturnFragmented",
        &["voidReturnInCatch", "voidReturnAtEndOfTry"],
        source,
    );
    // Explicitly assert both recovered methods emit `return;` (not dropped by `body_span`).
    let dir = ScratchDir::new("p0_4_void_return_text");
    compile_java8(
        dir.path(),
        &[("bench/VoidReturnFragmented.java", source)],
        false,
    );
    let bytes = fs::read(dir.path().join("bench/VoidReturnFragmented.class")).expect("read");
    let report = recover_from_jar(
        store_jar(&[(b"bench/VoidReturnFragmented.class", &bytes)]),
        "bench/VoidReturnFragmented",
    );
    for name in ["voidReturnInCatch", "voidReturnAtEndOfTry"] {
        let method = recover_method(&report, name);
        assert!(
            method.text.contains("return;"),
            "{name} must preserve `return;`:\n{}",
            method.text
        );
    }
}
