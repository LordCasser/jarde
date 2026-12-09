//! Task 1.1 (T1): JLS §14.20 multi-catch disjointness & implicit-`final` proof + generalized
//! `SharedFinally` (multi-catch, invariant pre-try local cleanup, general join continuation).
//!
//! All tests go through the public `Engine::class_source_with_evidence` path, recompile recovered
//! Java sources under `javac --release 8` (and Corretto 8 when available), and verify exact
//! execution equivalence under `java -Xverify:all`.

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

/// Minimal classfile constant-pool & Code attribute editor for building deterministic verifier-valid
/// adversarial bytecode counterexamples from compiled Java classes without hand-assembling classes.
fn read_u16(bytes: &[u8], pos: usize) -> u16 {
    u16::from_be_bytes([bytes[pos], bytes[pos + 1]])
}

fn read_u32(bytes: &[u8], pos: usize) -> u32 {
    u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
}

fn write_u16(bytes: &mut [u8], pos: usize, val: u16) {
    bytes[pos..pos + 2].copy_from_slice(&val.to_be_bytes());
}

struct ParsedClassLayout {
    class_by_name: std::collections::BTreeMap<Vec<u8>, u16>,
    string_by_value: std::collections::BTreeMap<Vec<u8>, u16>,
    /// `(method_name, code_bytes_start, code_len, exc_table_start, exc_table_len)`
    methods: Vec<(String, usize, usize, usize, usize)>,
}

fn parse_class_layout(bytes: &[u8]) -> ParsedClassLayout {
    let mut pos = 8; // magic + minor + major
    let cp_count = read_u16(bytes, pos) as usize;
    pos += 2;
    let mut utf8_by_index = std::collections::BTreeMap::new();
    let mut class_name_index = std::collections::BTreeMap::new();
    let mut string_utf8_index = std::collections::BTreeMap::new();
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
            7 => {
                class_name_index.insert(idx, read_u16(bytes, pos));
                pos += 2;
            }
            8 => {
                string_utf8_index.insert(idx, read_u16(bytes, pos));
                pos += 2;
            }
            15 => pos += 3,
            16 | 19 | 20 => pos += 2,
            other => panic!("unexpected constant pool tag {other} at offset {pos}"),
        }
        idx += 1;
    }
    let mut class_by_name = std::collections::BTreeMap::new();
    for (cp_idx, name_idx) in class_name_index {
        if let Some(name) = utf8_by_index.get(&name_idx) {
            class_by_name.insert(name.clone(), cp_idx);
        }
    }
    let mut string_by_value = std::collections::BTreeMap::new();
    for (cp_idx, utf8_idx) in string_utf8_index {
        if let Some(text) = utf8_by_index.get(&utf8_idx) {
            string_by_value.insert(text.clone(), cp_idx);
        }
    }
    pos += 6; // access_flags + this_class + super_class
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
        let method_name =
            String::from_utf8(utf8_by_index.get(&name_idx).cloned().unwrap_or_default())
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
                methods.push((
                    method_name.clone(),
                    code_start,
                    code_len,
                    exc_start,
                    exc_count,
                ));
            }
            pos = attr_start + attr_len;
        }
    }
    ParsedClassLayout {
        class_by_name,
        string_by_value,
        methods,
    }
}

const A2_MULTICATCH_SOURCE: &str = r#"
import java.io.IOException;

public class MultiCatchFinallySample {
    public static String multiCatch(int mode) {
        StringBuilder sb = new StringBuilder();
        try {
            if (mode == 1) {
                throw new IOException("io");
            }
            if (mode == 2) {
                throw new IllegalArgumentException("arg");
            }
            sb.append("ok");
        } catch (IOException | IllegalArgumentException e) {
            sb.append("caught:")
                .append(e.getClass().getSimpleName())
                .append(":")
                .append(e.getMessage());
        } finally {
            sb.append("|fin");
        }
        return sb.toString();
    }

    public static void main(String[] args) {
        System.out.println(multiCatch(0) + " / " + multiCatch(1) + " / " + multiCatch(2));
    }
}
"#;

#[test]
fn a2_multicatch_finally_recovers_recompiles_and_executes_identically_across_compilers() {
    let run_leg = |tag: &str, use_corretto8: bool| {
        let orig_dir = ScratchDir::new(&format!("t1-{tag}-orig"));
        if use_corretto8 {
            let Some(javac8) = find_corretto8_javac() else {
                return;
            };
            compile_with_corretto8(
                &javac8,
                orig_dir.path(),
                &[("MultiCatchFinallySample.java", A2_MULTICATCH_SOURCE)],
            );
        } else {
            compile_java8(
                orig_dir.path(),
                &[("MultiCatchFinallySample.java", A2_MULTICATCH_SOURCE)],
                false,
            );
        }
        let expected_out = run_java(orig_dir.path(), "MultiCatchFinallySample");
        assert_eq!(
            expected_out.trim(),
            "ok|fin / caught:IOException:io|fin / caught:IllegalArgumentException:arg|fin"
        );

        let jar = build_jar_from_dir(orig_dir.path(), &["MultiCatchFinallySample.class"]);
        let snapshot = open_snapshot(jar);
        let mut budget = task_budget(&[]).expect("budget");
        let report = recover_class_source(
            &snapshot,
            "MultiCatchFinallySample",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        );
        let method = recover_method(&report, "multiCatch");
        assert_structured_no_fallback(method, &format!("{tag}::multiCatch"));
        assert!(
            method
                .text
                .contains("java.io.IOException | java.lang.IllegalArgumentException"),
            "{tag}: expected multi-catch header:\n{}",
            method.text
        );
        assert!(
            method.text.contains("finally {"),
            "{tag}: expected finally block:\n{}",
            method.text
        );

        let rec_dir = ScratchDir::new(&format!("t1-{tag}-rec"));
        compile_java8(
            rec_dir.path(),
            &[("MultiCatchFinallySample.java", &report.text)],
            false,
        );
        let actual_out = run_java(rec_dir.path(), "MultiCatchFinallySample");
        assert_eq!(actual_out, expected_out, "{tag} runtime mismatch");
    };

    run_leg("jdk23-rel8", false);
    run_leg("corretto8", true);
}

#[test]
fn three_way_multicatch_non_stringbuilder_cleanup_and_metamorphic_variants_execute_identically() {
    let source = r#"
import java.io.IOException;
import java.text.ParseException;
import java.util.ArrayList;
import java.util.List;

public class MultiCatchVariants {
    static class ExA extends Exception {
        ExA(String m) { super(m); }
    }
    static class ExB extends IOException {
        ExB(String m) { super(m); }
    }

    public static String threeWay(int k) {
        List<String> log = new ArrayList<String>();
        try {
            if (k == 1) throw new IOException("io");
            if (k == 2) throw new IllegalArgumentException("arg");
            if (k == 3) throw new ParseException("parse", 0);
            log.add("norm");
        } catch (IOException | IllegalArgumentException | ParseException ex) {
            log.add("hit:" + ex.getClass().getSimpleName() + ":" + ex.getMessage());
        } finally {
            log.add("done");
        }
        return log.toString();
    }

    public static String shiftedAndRenamed(int selector) {
        int[] marks = new int[] { 10 };
        String prefix = "p=" + (selector + 1) + ";";
        List<String> events = new ArrayList<String>();
        events.add(prefix);
        try {
            if (selector == 7) throw new ExA("a");
            if (selector == 9) throw new ExB("b");
            events.add("body");
        } catch (ExA | ExB caught) {
            events.add("ex:" + caught.getMessage());
        } finally {
            marks[0] = marks[0] + 5;
            events.add("m=" + marks[0]);
        }
        return events.toString();
    }

    public static void main(String[] args) {
        for (int i = 0; i < 4; i++) {
            System.out.println(threeWay(i));
        }
        for (int s : new int[] { 0, 7, 9 }) {
            System.out.println(shiftedAndRenamed(s));
        }
    }
}
"#;
    let orig_dir = ScratchDir::new("t1-variants-orig");
    compile_java8(
        orig_dir.path(),
        &[("MultiCatchVariants.java", source)],
        false,
    );
    let expected_out = run_java(orig_dir.path(), "MultiCatchVariants");

    let jar = build_jar_from_dir(
        orig_dir.path(),
        &[
            "MultiCatchVariants.class",
            "MultiCatchVariants$ExA.class",
            "MultiCatchVariants$ExB.class",
        ],
    );
    let snapshot = open_snapshot(jar);
    let mut budget = task_budget(&[]).expect("budget");
    let report = recover_class_source(
        &snapshot,
        "MultiCatchVariants",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    );
    let m1 = recover_method(&report, "threeWay");
    assert_structured_no_fallback(m1, "threeWay");
    assert!(
        m1.text.contains(
            "java.io.IOException | java.lang.IllegalArgumentException | java.text.ParseException"
        ),
        "expected 3-way multi-catch:\n{}",
        m1.text
    );
    assert!(m1.text.contains("finally {"), "{}", m1.text);

    let m2 = recover_method(&report, "shiftedAndRenamed");
    assert_structured_no_fallback(m2, "shiftedAndRenamed");
    assert!(
        m2.text.contains("ExA | ExB")
            || m2
                .text
                .contains("MultiCatchVariants$ExA | MultiCatchVariants$ExB"),
        "expected disjoint user-exception multi-catch:\n{}",
        m2.text
    );
    assert!(m2.text.contains("finally {"), "{}", m2.text);

    let rec_dir = ScratchDir::new("t1-variants-rec");
    compile_java8(
        rec_dir.path(),
        &[("MultiCatchVariants.java", &report.text)],
        false,
    );
    let actual_out = run_java(rec_dir.path(), "MultiCatchVariants");
    assert_eq!(actual_out, expected_out);
}

#[test]
fn jls_1420_refuses_subtype_pairs_both_orders_user_subtypes_and_unresolved_classes() {
    // Compile a valid 2-way multi-catch that references FileNotFoundException, IOException,
    // SubEx, BaseEx, and ExternalEx in its constant pool, then rewrite the two exception-table
    // catch_type entries to build each illegal subtype / unresolved multi-catch pair.
    let source = r#"
import java.io.FileNotFoundException;
import java.io.IOException;

public class DisjointNegativeHost {
    static class BaseEx extends Exception { BaseEx(String m) { super(m); } }
    static class SubEx extends BaseEx { SubEx(String m) { super(m); } }
    static class ExternalEx extends Exception { ExternalEx(String m) { super(m); } }

    static void cpAnchor(int k) throws Exception {
        if (k == 1) throw new FileNotFoundException("fnf");
        if (k == 2) throw new IOException("io");
        if (k == 3) throw new SubEx("sub");
        if (k == 4) throw new BaseEx("base");
        if (k == 5) throw new ExternalEx("ext");
    }

    public static String probe(int mode) {
        StringBuilder sb = new StringBuilder();
        try {
            if (mode == 1) throw new IOException("io");
            if (mode == 2) throw new IllegalArgumentException("arg");
            sb.append("ok");
        } catch (IOException | IllegalArgumentException e) {
            sb.append("c:").append(e.getMessage());
        } finally {
            sb.append("|f");
        }
        return sb.toString();
    }
}
"#;
    let dir = ScratchDir::new("t1-disjoint-neg");
    compile_java8(dir.path(), &[("DisjointNegativeHost.java", source)], false);
    let base_bytes = fs::read(dir.path().join("DisjointNegativeHost.class")).expect("read class");
    let sub_bytes =
        fs::read(dir.path().join("DisjointNegativeHost$SubEx.class")).expect("read SubEx");
    let base_ex_bytes =
        fs::read(dir.path().join("DisjointNegativeHost$BaseEx.class")).expect("read BaseEx");
    let layout = parse_class_layout(&base_bytes);
    let (_, _, _, exc_start, exc_count) = layout
        .methods
        .iter()
        .find(|m| m.0 == "probe")
        .cloned()
        .expect("probe method");
    assert_eq!(exc_count, 4, "expected 2 named + 2 any rows");

    let cp_io = *layout
        .class_by_name
        .get(b"java/io/IOException".as_slice())
        .unwrap();
    let cp_fnf = *layout
        .class_by_name
        .get(b"java/io/FileNotFoundException".as_slice())
        .unwrap();
    let cp_sub = *layout
        .class_by_name
        .get(b"DisjointNegativeHost$SubEx".as_slice())
        .unwrap();
    let cp_base = *layout
        .class_by_name
        .get(b"DisjointNegativeHost$BaseEx".as_slice())
        .unwrap();
    let cp_ext = *layout
        .class_by_name
        .get(b"DisjointNegativeHost$ExternalEx".as_slice())
        .unwrap();

    // Cases: (label, row0_cp, row1_cp, include_user_sub_base_in_jar)
    let cases = [
        ("io_then_fnf", cp_io, cp_fnf, true),
        ("fnf_then_io", cp_fnf, cp_io, true),
        ("sub_then_base", cp_sub, cp_base, true),
        ("base_then_sub", cp_base, cp_sub, true),
        // ExternalEx intentionally omitted from JAR so its superclass chain is unresolved.
        ("external_then_io", cp_ext, cp_io, false),
    ];

    for (label, first_ty, second_ty, include_user_classes) in cases {
        let mut patched = base_bytes.clone();
        // Each exception_table entry is 8 bytes: start_pc(2), end_pc(2), handler_pc(2), catch_type(2).
        write_u16(&mut patched, exc_start + 6, first_ty);
        write_u16(&mut patched, exc_start + 8 + 6, second_ty);

        let jar = if include_user_classes {
            store_jar(&[
                (b"DisjointNegativeHost.class", &patched),
                (b"DisjointNegativeHost$SubEx.class", &sub_bytes),
                (b"DisjointNegativeHost$BaseEx.class", &base_ex_bytes),
            ])
        } else {
            store_jar(&[(b"DisjointNegativeHost.class", &patched)])
        };
        let snapshot = open_snapshot(jar);
        let mut budget = task_budget(&[]).expect("budget");
        let report = recover_class_source(
            &snapshot,
            "DisjointNegativeHost",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        );
        let method = recover_method(&report, "probe");
        assert!(
            !method.text.contains(" | "),
            "{label}: MUST NOT emit union multi-catch:\n{}",
            method.text
        );
        assert!(
            method.text.matches("catch (").count() <= 1,
            "{label}: MUST NOT split illegal subtype pair into sequential catches:\n{}",
            method.text
        );
        assert!(
            method.text.contains("@bytecode"),
            "{label}: illegal multi-catch must fall back cleanly:\n{}",
            method.text
        );
    }
}

#[test]
fn jls_1420_refuses_reassigned_param_interleaved_row_and_divergent_finally_copy() {
    // 1. Reassigned catch parameter inside a multi-catch body (violates JLS §14.20 implicit final).
    // Compile `catch (IOException | IllegalArgumentException e)` with a dead local slot store
    // `Exception tmp = e;`, then retarget that second store opcode to overwrite `e`'s own slot!
    let reassign_src = r#"
import java.io.IOException;

public class ReassignNegative {
    public static String run(int mode) {
        try {
            if (mode == 1) throw new IOException("io");
            if (mode == 2) throw new IllegalArgumentException("arg");
            return "ok";
        } catch (IOException | IllegalArgumentException e) {
            Exception copy = e;
            return copy.getMessage();
        }
    }
}
"#;
    let dir1 = ScratchDir::new("t1-reassign-neg");
    compile_java8(
        dir1.path(),
        &[("ReassignNegative.java", reassign_src)],
        false,
    );
    let mut reassign_bytes = fs::read(dir1.path().join("ReassignNegative.class")).expect("read");
    let layout1 = parse_class_layout(&reassign_bytes);
    let (_, code_start, code_len, exc_start, exc_count) = layout1
        .methods
        .iter()
        .find(|m| m.0 == "run")
        .cloned()
        .expect("run");
    assert_eq!(exc_count, 2);
    let handler_pc = read_u16(&reassign_bytes, exc_start + 4) as usize;
    // Handler begins with `astore_1` (0x4c), then `aload_1` (0x2b), `astore_2` (0x4d), `aload_2` (0x2c).
    assert_eq!(reassign_bytes[code_start + handler_pc], 0x4c, "astore_1");
    assert_eq!(reassign_bytes[code_start + handler_pc + 1], 0x2b, "aload_1");
    assert_eq!(
        reassign_bytes[code_start + handler_pc + 2],
        0x4d,
        "astore_2"
    );
    assert_eq!(reassign_bytes[code_start + handler_pc + 3], 0x2c, "aload_2");
    // Patch `astore_2; aload_2` -> `astore_1; aload_1` (verifier-valid reassignment `e = e;`!).
    reassign_bytes[code_start + handler_pc + 2] = 0x4c;
    reassign_bytes[code_start + handler_pc + 3] = 0x2b;
    let _ = code_len;

    let snap1 = open_snapshot(store_jar(&[(b"ReassignNegative.class", &reassign_bytes)]));
    let mut b1 = task_budget(&[]).expect("budget");
    let rep1 = recover_class_source(
        &snap1,
        "ReassignNegative",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut b1,
    );
    let m_reassign = recover_method(&rep1, "run");
    assert!(
        !m_reassign.text.contains(" | "),
        "reassigned catch param must refuse union multi-catch:\n{}",
        m_reassign.text
    );
    assert!(
        m_reassign.text.contains("@bytecode"),
        "reassigned catch param must fall back:\n{}",
        m_reassign.text
    );

    // 2. Interleaved handler row between E1 and E2 in a try/catch/finally.
    let interleave_src = r#"
import java.io.IOException;
import java.text.ParseException;

public class InterleaveNegative {
    public static String run(int mode) {
        StringBuilder sb = new StringBuilder();
        try {
            if (mode == 1) throw new IOException("io");
            if (mode == 2) throw new IllegalArgumentException("arg");
            if (mode == 3) throw new ParseException("p", 0);
            sb.append("ok");
        } catch (IOException | IllegalArgumentException e) {
            sb.append("c1:").append(e.getMessage());
        } catch (ParseException e) {
            sb.append("c2:").append(e.getMessage());
        } finally {
            sb.append("|fin");
        }
        return sb.toString();
    }
}
"#;
    let dir2 = ScratchDir::new("t1-interleave-neg");
    compile_java8(
        dir2.path(),
        &[("InterleaveNegative.java", interleave_src)],
        false,
    );
    let mut interleave_bytes =
        fs::read(dir2.path().join("InterleaveNegative.class")).expect("read");
    let layout2 = parse_class_layout(&interleave_bytes);
    let (_, _, _, exc2_start, exc2_count) = layout2
        .methods
        .iter()
        .find(|m| m.0 == "run")
        .cloned()
        .expect("run");
    assert!(exc2_count >= 5, "expected IO, IAE, Parse, and any rows");
    // Swap row 1 (IAE -> H1) with row 2 (Parse -> H2) so rows are [IO -> H1, Parse -> H2, IAE -> H1, ...].
    let row1 = interleave_bytes[exc2_start + 8..exc2_start + 16].to_vec();
    let row2 = interleave_bytes[exc2_start + 16..exc2_start + 24].to_vec();
    interleave_bytes[exc2_start + 8..exc2_start + 16].copy_from_slice(&row2);
    interleave_bytes[exc2_start + 16..exc2_start + 24].copy_from_slice(&row1);

    let snap2 = open_snapshot(store_jar(&[(
        b"InterleaveNegative.class",
        &interleave_bytes,
    )]));
    let mut b2 = task_budget(&[]).expect("budget");
    let rep2 = recover_class_source(
        &snap2,
        "InterleaveNegative",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut b2,
    );
    let m_interleave = recover_method(&rep2, "run");
    assert!(
        !m_interleave
            .text
            .contains("IOException | IllegalArgumentException"),
        "interleaved rows must not merge into one multi-catch:\n{}",
        m_interleave.text
    );
    assert!(
        m_interleave.text.contains("@bytecode"),
        "interleaved try/catch/finally must fall back:\n{}",
        m_interleave.text
    );

    // 3. Divergent `finally` copy in catch vs try (change the string literal in one of the 3 copies).
    let dir3 = ScratchDir::new("t1-divergent-neg");
    compile_java8(
        dir3.path(),
        &[("MultiCatchFinallySample.java", A2_MULTICATCH_SOURCE)],
        false,
    );
    let mut div_bytes = fs::read(dir3.path().join("MultiCatchFinallySample.class")).expect("read");
    let layout3 = parse_class_layout(&div_bytes);
    let (_, code3_start, code3_len, _, _) = layout3
        .methods
        .iter()
        .find(|m| m.0 == "multiCatch")
        .cloned()
        .expect("multiCatch");
    let fin_cp = *layout3
        .string_by_value
        .get(b"|fin".as_slice())
        .expect("|fin string cp") as u8;
    let ok_cp = *layout3
        .string_by_value
        .get(b"ok".as_slice())
        .expect("ok string cp") as u8;
    // Find all 3 `ldc |fin` (`0x12, fin_cp`) inside multiCatch and mutate the second copy (`catch`).
    let mut ldc_hits = Vec::new();
    for offset in 0..code3_len.saturating_sub(1) {
        if div_bytes[code3_start + offset] == 0x12 && div_bytes[code3_start + offset + 1] == fin_cp
        {
            ldc_hits.push(code3_start + offset + 1);
        }
    }
    assert_eq!(ldc_hits.len(), 3, "expected 3 finally ldc |fin copies");
    div_bytes[ldc_hits[1]] = ok_cp;

    let snap3 = open_snapshot(store_jar(&[(b"MultiCatchFinallySample.class", &div_bytes)]));
    let mut b3 = task_budget(&[]).expect("budget");
    let rep3 = recover_class_source(
        &snap3,
        "MultiCatchFinallySample",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut b3,
    );
    let m_div = recover_method(&rep3, "multiCatch");
    assert!(
        !m_div.text.contains("finally {"),
        "divergent finally copy must be refused:\n{}",
        m_div.text
    );
    assert!(
        m_div.text.contains("@bytecode"),
        "divergent finally copy must fall back:\n{}",
        m_div.text
    );
}

#[test]
fn p1_3_shared_join_finally_refuses_external_jump_into_catch_and_admits_guarded_binding_row_entry()
{
    // 1. Positive control: `if (enter) { try ... catch (IOException | IllegalArgumentException) ... finally ... }`
    // has a normal branch entering `current` AND under Corretto 8 emits a self-covering
    // `binding_row` on `finally_handler` — MUST recover Structured on both JDK 23 and Corretto 8!
    let pos_source = r#"
import java.io.IOException;

public class GuardedSharedJoinPositive {
    public static String run(boolean enter, int mode) {
        StringBuilder sb = new StringBuilder();
        if (enter) {
            try {
                if (mode == 1) {
                    throw new IOException("io");
                }
                if (mode == 2) {
                    throw new IllegalArgumentException("arg");
                }
                sb.append("ok");
            } catch (IOException | IllegalArgumentException e) {
                sb.append("caught:").append(e.getMessage());
            } finally {
                sb.append("|fin");
            }
        }
        return sb.toString();
    }

    public static void main(String[] args) {
        System.out.println(
            run(false, 0) + "/" + run(true, 0) + "/" + run(true, 1) + "/" + run(true, 2)
        );
    }
}
"#;
    let run_pos_leg = |tag: &str, use_corretto8: bool| {
        let orig_dir = ScratchDir::new(&format!("t1_p1_3_pos_{tag}_orig"));
        if use_corretto8 {
            let Some(javac8) = find_corretto8_javac() else {
                return;
            };
            compile_with_corretto8(
                &javac8,
                orig_dir.path(),
                &[("GuardedSharedJoinPositive.java", pos_source)],
            );
        } else {
            compile_java8(
                orig_dir.path(),
                &[("GuardedSharedJoinPositive.java", pos_source)],
                false,
            );
        }
        let expected_out = run_java(orig_dir.path(), "GuardedSharedJoinPositive");
        let jar = build_jar_from_dir(orig_dir.path(), &["GuardedSharedJoinPositive.class"]);
        let snap = open_snapshot(jar);
        let mut budget = task_budget(&[]).expect("budget");
        let report = recover_class_source(
            &snap,
            "GuardedSharedJoinPositive",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        );
        let method = recover_method(&report, "run");
        assert_structured_no_fallback(method, &format!("p1_3_pos_{tag}::run"));
        assert!(
            method.text.contains("finally {"),
            "{tag}: expected finally block:\n{}",
            method.text
        );
        let rec_dir = ScratchDir::new(&format!("t1_p1_3_pos_{tag}_rec"));
        compile_java8(
            rec_dir.path(),
            &[("GuardedSharedJoinPositive.java", &report.text)],
            false,
        );
        let actual_out = run_java(rec_dir.path(), "GuardedSharedJoinPositive");
        assert_eq!(actual_out, expected_out, "{tag}: runtime mismatch");
    };
    run_pos_leg("jdk23_rel8", false);
    run_pos_leg("corretto8", true);

    // 2. Negative control: external normal jump directly into the `catch` body of a shared-join
    // `try/catch/finally` (with `binding_row == None` under JDK 23 `--release 8`!) MUST be refused!
    let neg_source = r#"
import java.io.IOException;

public class ExternalJumpIntoCatchNeg {
    public static String run(boolean skip, int mode) {
        StringBuilder sb = new StringBuilder();
        {
            Exception seed = new IOException("seed");
            if (skip) {
                sb.append(seed.getMessage());
            }
        }
        try {
            if (mode == 1) {
                throw new IOException("io");
            }
            if (mode == 2) {
                throw new IllegalArgumentException("arg");
            }
            sb.append("ok");
        } catch (IOException | IllegalArgumentException e) {
            if (mode == 9) {
                sb.append("branch");
            }
            sb.append("caught");
        } finally {
            sb.append("|fin");
        }
        return sb.toString();
    }

    public static void main(String[] args) {
        System.out.println(run(false, 0) + "/" + run(true, 0) + "/" + run(false, 1));
    }
}
"#;
    let neg_dir = ScratchDir::new("t1_p1_3_neg_orig");
    compile_java8(
        neg_dir.path(),
        &[("ExternalJumpIntoCatchNeg.java", neg_source)],
        false,
    );
    let mut neg_bytes =
        fs::read(neg_dir.path().join("ExternalJumpIntoCatchNeg.class")).expect("read");
    let layout = parse_class_layout(&neg_bytes);
    let (_, code_start, code_len, exc_start, exc_count) = layout
        .methods
        .iter()
        .find(|m| m.0 == "run")
        .cloned()
        .expect("run");
    assert!(exc_count >= 4, "expected try/catch/finally exception rows");
    let try_start = read_u16(&neg_bytes, exc_start) as usize;
    let catch_start = read_u16(&neg_bytes, exc_start + 4) as usize;
    // Find `if_icmpne` (`0xa0`) inside `catch` (for `if (mode == 9)`) and get its branch target
    // (`sb.append("caught")`, an interior block of `catch` that does not read `e` so jumping to it
    // from before `try` is verifier-valid!).
    let catch_if = (catch_start..code_len - 3)
        .find(|&bci| neg_bytes[code_start + bci] == 0xa0)
        .expect("catch if_icmpne");
    let catch_if_off = i16::from_be_bytes([
        neg_bytes[code_start + catch_if + 1],
        neg_bytes[code_start + catch_if + 2],
    ]);
    let catch_interior_bci = (catch_if as isize + catch_if_off as isize) as usize;
    // Redirect the pre-try `ifeq` (`0x99` for `if (skip)`) to jump straight into `catch_interior_bci`!
    let pre_try_ifeq = (0..try_start)
        .find(|&bci| neg_bytes[code_start + bci] == 0x99)
        .expect("pre-try ifeq");
    let new_off = (catch_interior_bci as isize - pre_try_ifeq as isize) as i16;
    neg_bytes[code_start + pre_try_ifeq + 1..code_start + pre_try_ifeq + 3]
        .copy_from_slice(&new_off.to_be_bytes());
    fs::write(
        neg_dir.path().join("ExternalJumpIntoCatchNeg.class"),
        &neg_bytes,
    )
    .expect("write mutated");
    // Confirm mutated bytecode is genuinely verifier-valid under `java -Xverify:all`!
    let _ = run_java(neg_dir.path(), "ExternalJumpIntoCatchNeg");

    let snap_neg = open_snapshot(store_jar(&[(
        b"ExternalJumpIntoCatchNeg.class",
        &neg_bytes,
    )]));
    let mut b_neg = task_budget(&[]).expect("budget");
    let rep_neg = recover_class_source(
        &snap_neg,
        "ExternalJumpIntoCatchNeg",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::all(),
        &mut b_neg,
    );
    let m_neg = recover_method(&rep_neg, "run");
    let ClassSourceOutcome::Recovered {
        report: mrep_neg, ..
    } = &m_neg.outcome
    else {
        panic!("expected recovered outcome");
    };
    assert_ne!(
        mrep_neg.quality,
        Quality::Structured,
        "external normal jump directly into catch block MUST be refused:\n{}",
        m_neg.text
    );
}

#[test]
fn p0_5_nested_shared_finally_in_if_inside_catch_never_steals_else_arm() {
    let cases: [(&str, &str); 2] = [
        (
            "NestedInCatchBug",
            r#"
import java.io.IOException;

public class NestedInCatchBug {
    public static String run(boolean outerBoom, boolean enter, int mode) {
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
                    if (mode == 1) {
                        throw new IOException("io");
                    }
                    if (mode == 2) {
                        throw new IllegalArgumentException("arg");
                    }
                    sb.append("ok");
                } catch (IOException | IllegalArgumentException e) {
                    sb.append("caught:").append(e.getMessage());
                } finally {
                    sb.append("|fin");
                }
            }
            sb.append("|out-end");
        }
        return sb.toString();
    }

    public static void main(String[] args) {
        System.out.println(
            run(false, true, 0)
                + "/"
                + run(true, false, 0)
                + "/"
                + run(true, true, 0)
                + "/"
                + run(true, true, 1)
                + "/"
                + run(true, true, 2)
        );
    }
}
"#,
        ),
        (
            "CatchReturnNoBoundary",
            r#"
import java.io.IOException;

public class CatchReturnNoBoundary {
    public static String run(boolean outerBoom, boolean enter, int mode) {
        StringBuilder sb = new StringBuilder();
        try {
            if (outerBoom) {
                throw new RuntimeException("outer");
            }
            return "ok";
        } catch (RuntimeException outer) {
            sb.append("outer-catch:");
            if (enter) {
                try {
                    if (mode == 1) {
                        throw new IOException("io");
                    }
                    if (mode == 2) {
                        throw new IllegalArgumentException("arg");
                    }
                    sb.append("in");
                } catch (IOException | IllegalArgumentException e) {
                    sb.append("caught:").append(e.getMessage());
                } finally {
                    sb.append("|fin");
                }
            }
            sb.append("|out-end");
            return sb.toString();
        }
    }

    public static void main(String[] args) {
        System.out.println(
            run(false, true, 0)
                + "/"
                + run(true, false, 0)
                + "/"
                + run(true, true, 0)
                + "/"
                + run(true, true, 1)
                + "/"
                + run(true, true, 2)
        );
    }
}
"#,
        ),
    ];

    let mut legs: Vec<(&str, Option<PathBuf>)> = vec![("jdk23_rel8", None)];
    if let Some(javac8) = find_corretto8_javac() {
        legs.push(("corretto8", Some(javac8)));
    }
    for (cls_name, source) in cases {
        let java_name = format!("{cls_name}.java");
        let class_name = format!("{cls_name}.class");
        for (tag, javac8_opt) in &legs {
            let orig_dir = ScratchDir::new(&format!("p0_5_{cls_name}_{tag}_orig"));
            if let Some(javac8) = javac8_opt.as_deref() {
                compile_with_corretto8(javac8, orig_dir.path(), &[(&java_name, source)]);
            } else {
                compile_java8(orig_dir.path(), &[(&java_name, source)], false);
            }
            let expected_out = run_java(orig_dir.path(), cls_name);
            let jar = build_jar_from_dir(orig_dir.path(), &[&class_name]);
            let snap = open_snapshot(jar);
            let mut budget = task_budget(&[]).expect("budget");
            let report = recover_class_source(
                &snap,
                cls_name,
                EnvironmentPolicy::PlainJar,
                &RecoveryEvidenceRequest::all(),
                &mut budget,
            );
            let method = recover_method(&report, "run");
            let ClassSourceOutcome::Recovered { report: mrep, .. } = &method.outcome else {
                panic!("{tag}::{cls_name}::run was not recovered");
            };
            // MUST NEVER emit `Quality::Structured` with stolen `else` arm: either cleanly falls
            // back (`!= Structured`) OR recompiles and executes identically under `-Xverify:all`.
            if mrep.quality == Quality::Structured {
                let rec_dir = ScratchDir::new(&format!("p0_5_{cls_name}_{tag}_rec"));
                compile_java8(rec_dir.path(), &[(&java_name, &report.text)], false);
                let actual_out = run_java(rec_dir.path(), cls_name);
                assert_eq!(
                    actual_out, expected_out,
                    "{tag}::{cls_name}: silent miscompilation (stolen else arm)!\n{}",
                    report.text
                );
            }
        }
    }
}
