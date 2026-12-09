//! Task 2.1 (T2): Structured TWR bodies, `Definition::Entry` return tails, structured enclosing
//! `catch` clauses across BOTH JDK 9+ (`twr`) and JDK 8 (`twr_lead`), and JLS §14.20.3 local-slot
//! scoping.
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
    if let Ok(home) = std::env::var("JAVA8_HOME") {
        let candidate = PathBuf::from(home).join("bin/javac");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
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

fn recover_jar_class(snapshot: &ArtifactSnapshot, class_name: &str) -> ClassSourceReport {
    let mut budget = task_budget(&[]).expect("default budget");
    recover_class_source(
        snapshot,
        class_name,
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::default(),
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

fn assert_refused_no_twr(method: &ClassSourceMethod, label: &str) {
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!("{label} was not recovered: {:?}", method.outcome);
    };
    assert_eq!(
        report.quality,
        Quality::Fallback,
        "{label} must refuse with Quality::Fallback:\n{}",
        method.text
    );
    assert!(
        !report.fallbacks.is_empty(),
        "{label} must record a fallback diagnostic:\n{}",
        method.text
    );
    assert!(
        !method.text.contains("try ("),
        "{label} must NOT emit a TWR header:\n{}",
        method.text
    );
}

fn read_u16(bytes: &[u8], pos: usize) -> u16 {
    u16::from_be_bytes([bytes[pos], bytes[pos + 1]])
}

fn read_u32(bytes: &[u8], pos: usize) -> u32 {
    u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
}

struct MethodCodeLayout {
    name: String,
    code_start: usize,
    code_len: usize,
    exc_table_start: usize,
    exc_table_len: usize,
}

struct ClassLayout {
    add_suppressed_methodref: Option<u16>,
    methods: Vec<MethodCodeLayout>,
}

fn parse_class_layout(bytes: &[u8]) -> ClassLayout {
    let cp_count = usize::from(read_u16(bytes, 8));
    let mut utf8: Vec<Option<Vec<u8>>> = vec![None; cp_count];
    let mut class_name_idx: Vec<Option<u16>> = vec![None; cp_count];
    let mut nat_name_desc: Vec<Option<(u16, u16)>> = vec![None; cp_count];
    let mut methodrefs: Vec<(u16, u16, u16)> = Vec::new();
    let mut pos = 10usize;
    let mut idx = 1usize;
    while idx < cp_count {
        let tag = bytes[pos];
        pos += 1;
        match tag {
            1 => {
                let len = usize::from(read_u16(bytes, pos));
                pos += 2;
                utf8[idx] = Some(bytes[pos..pos + len].to_vec());
                pos += len;
            }
            3 | 4 => pos += 4,
            5 | 6 => {
                pos += 8;
                idx += 1;
            }
            7 => {
                class_name_idx[idx] = Some(read_u16(bytes, pos));
                pos += 2;
            }
            8 | 16 | 19 | 20 => pos += 2,
            10 => {
                let cls = read_u16(bytes, pos);
                let nat = read_u16(bytes, pos + 2);
                methodrefs.push((idx as u16, cls, nat));
                pos += 4;
            }
            12 => {
                let name = read_u16(bytes, pos);
                let desc = read_u16(bytes, pos + 2);
                nat_name_desc[idx] = Some((name, desc));
                pos += 4;
            }
            9 | 11 | 17 | 18 => pos += 4,
            15 => pos += 3,
            other => panic!("unexpected constant-pool tag {other}"),
        }
        idx += 1;
    }

    let add_suppressed_methodref = methodrefs.into_iter().find_map(|(mr_idx, cls, nat)| {
        let cls_name = class_name_idx
            .get(usize::from(cls))
            .and_then(|opt| opt.as_ref())
            .and_then(|&n| utf8.get(usize::from(n)))
            .and_then(|opt| opt.as_deref());
        let (name_idx, desc_idx) = nat_name_desc.get(usize::from(nat)).and_then(|opt| *opt)?;
        let m_name = utf8.get(usize::from(name_idx)).and_then(|o| o.as_deref());
        let m_desc = utf8.get(usize::from(desc_idx)).and_then(|o| o.as_deref());
        if cls_name == Some(b"java/lang/Throwable".as_slice())
            && m_name == Some(b"addSuppressed".as_slice())
            && m_desc == Some(b"(Ljava/lang/Throwable;)V".as_slice())
        {
            Some(mr_idx)
        } else {
            None
        }
    });

    pos += 6; // access_flags, this_class, super_class
    let interfaces_count = usize::from(read_u16(bytes, pos));
    pos += 2 + interfaces_count * 2;
    let fields_count = usize::from(read_u16(bytes, pos));
    pos += 2;
    for _ in 0..fields_count {
        pos += 6;
        let attrs = usize::from(read_u16(bytes, pos));
        pos += 2;
        for _ in 0..attrs {
            let attr_len = read_u32(bytes, pos + 2) as usize;
            pos += 6 + attr_len;
        }
    }
    let methods_count = usize::from(read_u16(bytes, pos));
    pos += 2;
    let mut methods = Vec::new();
    for _ in 0..methods_count {
        let name_idx = usize::from(read_u16(bytes, pos + 2));
        let name = String::from_utf8(utf8[name_idx].clone().expect("method name utf8 must exist"))
            .expect("utf8 method name");
        pos += 6;
        let attrs = usize::from(read_u16(bytes, pos));
        pos += 2;
        for _ in 0..attrs {
            let attr_name_idx = usize::from(read_u16(bytes, pos));
            let attr_len = read_u32(bytes, pos + 2) as usize;
            let attr_body = pos + 6;
            if utf8[attr_name_idx].as_deref() == Some(b"Code") {
                let code_len = read_u32(bytes, attr_body + 4) as usize;
                let code_start = attr_body + 8;
                let exc_len_pos = code_start + code_len;
                let exc_table_len = usize::from(read_u16(bytes, exc_len_pos));
                let exc_table_start = exc_len_pos + 2;
                methods.push(MethodCodeLayout {
                    name: name.clone(),
                    code_start,
                    code_len,
                    exc_table_start,
                    exc_table_len,
                });
            }
            pos += 6 + attr_len;
        }
    }
    ClassLayout {
        add_suppressed_methodref,
        methods,
    }
}

fn find_method<'a>(layout: &'a ClassLayout, name: &str) -> &'a MethodCodeLayout {
    layout
        .methods
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("method `{name}` not found in class layout"))
}

const A2_TWR_SUPPRESSED_SRC: &str = r#"
package t2;

import java.io.Closeable;
import java.io.IOException;

public class TwrSuppressedCase {
    static class Res implements Closeable {
        final String name;
        final boolean failClose;
        final StringBuilder log;

        Res(String name, boolean failClose, StringBuilder log) {
            this.name = name;
            this.failClose = failClose;
            this.log = log;
            log.append("open:").append(name).append(";");
        }

        @Override
        public void close() throws IOException {
            log.append("close:").append(name).append(";");
            if (failClose) {
                throw new IOException("close-err:" + name);
            }
        }
    }

    public static String twrSuppressed(boolean failBody, boolean failClose) {
        StringBuilder log = new StringBuilder();
        try (Res r = new Res("r1", failClose, log)) {
            log.append("body;");
            if (failBody) {
                throw new IllegalStateException("body-err");
            }
        } catch (Exception e) {
            log.append("ex=").append(e.getMessage())
                .append(",sup=").append(e.getSuppressed().length);
            if (e.getSuppressed().length > 0) {
                log.append(":").append(e.getSuppressed()[0].getMessage());
            }
        }
        return log.toString();
    }

    public static String twrBranchWithTail(boolean flag, boolean failClose) {
        StringBuilder log = new StringBuilder();
        try (Res r = new Res("tail", failClose, log)) {
            if (flag) {
                log.append("taken;");
            }
            log.append("after;");
        } catch (Exception e) {
            log.append("caught=").append(e.getMessage());
            if (e.getSuppressed().length > 0) {
                log.append(":sup");
            }
        }
        return log.toString();
    }

    public static int returnIntParam(int param, StringBuilder log) throws IOException {
        try (Res r = new Res("retI", false, log)) {
            return param;
        }
    }

    public static String returnRefParam(String param, StringBuilder log) throws IOException {
        try (Res r = new Res("retS", false, log)) {
            return param;
        }
    }

    public static void main(String[] args) throws Exception {
        System.out.println(twrSuppressed(false, false));
        System.out.println(twrSuppressed(true, false));
        System.out.println(twrSuppressed(false, true));
        System.out.println(twrSuppressed(true, true));
        System.out.println(twrBranchWithTail(true, false));
        System.out.println(twrBranchWithTail(false, true));
        StringBuilder log1 = new StringBuilder();
        int iv = returnIntParam(42, log1);
        System.out.println(iv + "|" + log1.toString());
        StringBuilder log2 = new StringBuilder();
        String sv = returnRefParam("hello", log2);
        System.out.println(sv + "|" + log2.toString());
    }
}
"#;

#[test]
fn twr_suppressed_all_four_matrix_and_entry_return_tail_round_trip_both_jdks() {
    let compilers: Vec<(&str, Option<PathBuf>)> = {
        let mut list = vec![("jdk23_rel8", None)];
        if let Some(javac8) = find_corretto8_javac() {
            list.push(("corretto8", Some(javac8)));
        }
        list
    };

    for (tag, javac8) in compilers {
        let orig_dir = ScratchDir::new(&format!("t2-suppressed-orig-{tag}"));
        if let Some(javac8_path) = &javac8 {
            compile_with_corretto8(
                javac8_path,
                orig_dir.path(),
                &[("t2/TwrSuppressedCase.java", A2_TWR_SUPPRESSED_SRC)],
            );
        } else {
            compile_java8(
                orig_dir.path(),
                &[("t2/TwrSuppressedCase.java", A2_TWR_SUPPRESSED_SRC)],
                false,
            );
        }
        let expected_stdout = run_java(orig_dir.path(), "t2.TwrSuppressedCase");
        assert_eq!(
            expected_stdout,
            concat!(
                "open:r1;body;close:r1;\n",
                "open:r1;body;close:r1;ex=body-err,sup=0\n",
                "open:r1;body;close:r1;ex=close-err:r1,sup=0\n",
                "open:r1;body;close:r1;ex=body-err,sup=1:close-err:r1\n",
                "open:tail;taken;after;close:tail;\n",
                "open:tail;after;close:tail;caught=close-err:tail\n",
                "42|open:retI;close:retI;\n",
                "hello|open:retS;close:retS;\n",
            ),
            "[{tag}] original oracle output matches all 4 (failBody, failClose) cases and return tails"
        );

        let jar = build_jar_from_dir(
            orig_dir.path(),
            &[
                "t2/TwrSuppressedCase.class",
                "t2/TwrSuppressedCase$Res.class",
            ],
        );
        let snapshot = open_snapshot(jar);
        let report = recover_jar_class(&snapshot, "t2/TwrSuppressedCase");

        for method_name in [
            "twrSuppressed",
            "twrBranchWithTail",
            "returnIntParam",
            "returnRefParam",
        ] {
            let method = recover_method(&report, method_name);
            assert_structured_no_fallback(method, &format!("[{tag}] {method_name}"));
            assert!(
                method.text.contains("try ("),
                "[{tag}] {method_name} must recover a try-with-resources:\n{}",
                method.text
            );
        }
        let sup = recover_method(&report, "twrSuppressed");
        assert!(
            sup.text.contains("catch (java.lang.Exception")
                && sup.text.contains("getSuppressed().length"),
            "[{tag}] twrSuppressed must recover structured enclosing catch:\n{}",
            sup.text
        );
        assert!(
            !sup.text.contains("addSuppressed"),
            "[{tag}] twrSuppressed must not leak synthetic addSuppressed:\n{}",
            sup.text
        );

        // Recompile the recovered class (keeping inner Res class on classpath)
        let rec_dir = ScratchDir::new(&format!("t2-suppressed-rec-{tag}"));
        let orig_res_bytes =
            fs::read(orig_dir.path().join("t2/TwrSuppressedCase$Res.class")).expect("read Res");
        fs::create_dir_all(rec_dir.path().join("t2")).expect("mkdir t2");
        fs::write(
            rec_dir.path().join("t2/TwrSuppressedCase$Res.class"),
            orig_res_bytes,
        )
        .expect("write Res");
        let src_path = rec_dir.path().join("t2/TwrSuppressedCase.java");
        fs::write(&src_path, &report.text).expect("write recovered source");
        let compile = Command::new(java_tool("javac"))
            .args(["--release", "8", "-cp"])
            .arg(rec_dir.path())
            .arg("-d")
            .arg(rec_dir.path())
            .arg(&src_path)
            .output()
            .expect("javac runs");
        assert!(
            compile.status.success(),
            "[{tag}] recovered TwrSuppressedCase failed to compile:\n{}\n--- source ---\n{}",
            String::from_utf8_lossy(&compile.stderr),
            report.text
        );
        let recovered_stdout = run_java(rec_dir.path(), "t2.TwrSuppressedCase");
        assert_eq!(
            recovered_stdout, expected_stdout,
            "[{tag}] recompiled execution output must match original byte-for-byte"
        );
    }
}

const MULTI_RESOURCE_BRANCHING_SRC: &str = r#"
package t2;

import java.io.Closeable;
import java.io.IOException;

public class MultiResourceBranchingCase {
    static class Handle implements Closeable {
        final String tag;
        final boolean fail;
        final StringBuilder trace;

        Handle(String tag, boolean fail, StringBuilder trace) {
            this.tag = tag;
            this.fail = fail;
            this.trace = trace;
            trace.append("+").append(tag).append(";");
        }

        @Override
        public void close() throws IOException {
            trace.append("-").append(tag).append(";");
            if (fail) {
                throw new IOException("fail:" + tag);
            }
        }
    }

    public static String twoResourcesBranching(boolean chooseLeft, boolean failFirst, boolean failSecond) {
        StringBuilder trace = new StringBuilder();
        try (Handle h1 = new Handle("A", failFirst, trace);
             Handle h2 = new Handle("B", failSecond, trace)) {
            if (chooseLeft) {
                trace.append("L;");
            } else {
                trace.append("R;");
            }
        } catch (IOException e) {
            trace.append("io=").append(e.getMessage())
                .append(",sup=").append(e.getSuppressed().length);
            if (e.getSuppressed().length > 0) {
                trace.append(":").append(e.getSuppressed()[0].getMessage());
            }
        }
        return trace.toString();
    }

    public static void main(String[] args) {
        System.out.println(twoResourcesBranching(true, false, false));
        System.out.println(twoResourcesBranching(false, false, false));
        System.out.println(twoResourcesBranching(true, true, true));
        System.out.println(twoResourcesBranching(false, true, false));
    }
}
"#;

#[test]
fn multi_resource_branching_twr_preserves_reverse_close_order_and_suppression() {
    let orig_dir = ScratchDir::new("t2-multi-res-orig");
    compile_java8(
        orig_dir.path(),
        &[(
            "t2/MultiResourceBranchingCase.java",
            MULTI_RESOURCE_BRANCHING_SRC,
        )],
        false,
    );
    let expected = run_java(orig_dir.path(), "t2.MultiResourceBranchingCase");
    assert_eq!(
        expected,
        concat!(
            "+A;+B;L;-B;-A;\n",
            "+A;+B;R;-B;-A;\n",
            "+A;+B;L;-B;-A;io=fail:B,sup=1:fail:A\n",
            "+A;+B;R;-B;-A;io=fail:A,sup=0\n",
        ),
        "reverse close order -B before -A and suppression match JLS §14.20.3"
    );

    let jar = build_jar_from_dir(
        orig_dir.path(),
        &[
            "t2/MultiResourceBranchingCase.class",
            "t2/MultiResourceBranchingCase$Handle.class",
        ],
    );
    let snapshot = open_snapshot(jar);
    let report = recover_jar_class(&snapshot, "t2/MultiResourceBranchingCase");
    let method = recover_method(&report, "twoResourcesBranching");
    assert_structured_no_fallback(method, "twoResourcesBranching");
    assert!(
        method.text.contains("try (")
            && method.text.contains("if (")
            && method.text.contains("catch (java.io.IOException"),
        "multi-resource branching TWR must recover cleanly:\n{}",
        method.text
    );

    let rec_dir = ScratchDir::new("t2-multi-res-rec");
    fs::create_dir_all(rec_dir.path().join("t2")).expect("mkdir");
    fs::write(
        rec_dir
            .path()
            .join("t2/MultiResourceBranchingCase$Handle.class"),
        fs::read(
            orig_dir
                .path()
                .join("t2/MultiResourceBranchingCase$Handle.class"),
        )
        .expect("read Handle"),
    )
    .expect("write Handle");
    let src = rec_dir.path().join("t2/MultiResourceBranchingCase.java");
    fs::write(&src, &report.text).expect("write recovered");
    let compile = Command::new(java_tool("javac"))
        .args(["--release", "8", "-cp"])
        .arg(rec_dir.path())
        .arg("-d")
        .arg(rec_dir.path())
        .arg(&src)
        .output()
        .expect("javac");
    assert!(
        compile.status.success(),
        "recompiling recovered MultiResourceBranchingCase failed:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&compile.stderr),
        report.text
    );
    assert_eq!(
        run_java(rec_dir.path(), "t2.MultiResourceBranchingCase"),
        expected
    );
}

const METAMORPHIC_TWR_SRC: &str = r##"
package t2meta;

import java.io.Closeable;
import java.io.IOException;

public class RenamedShiftedTwr {
    static class Channel implements Closeable {
        final String label;
        final boolean explode;
        final StringBuilder out;

        Channel(String label, boolean explode, StringBuilder out) {
            this.label = label;
            this.explode = explode;
            this.out = out;
            out.append("[").append(label).append(":open]");
        }

        @Override
        public void close() throws IOException {
            out.append("[").append(label).append(":close]");
            if (explode) {
                throw new IOException("boom:" + label);
            }
        }
    }

    public static String runShiftedAndReused(int bias, boolean tripBody, boolean tripClose) {
        int shiftedA = bias + 11;
        String shiftedTag = "ch-" + shiftedA;
        StringBuilder sink = new StringBuilder();
        sink.append("pre=").append(shiftedA).append(";");
        try (Channel ch = new Channel(shiftedTag, tripClose, sink)) {
            sink.append("work;");
            if (tripBody) {
                throw new IllegalArgumentException("trip-" + shiftedA);
            }
        } catch (Exception caught) {
            sink.append("err=").append(caught.getMessage())
                .append("#").append(caught.getSuppressed().length);
            if (caught.getSuppressed().length > 0) {
                sink.append("/").append(caught.getSuppressed()[0].getMessage());
            }
        }
        sink.append(";post=").append(shiftedA * 2);
        return sink.toString();
    }

    public static String postTwrSlotReuse(boolean flag) throws IOException {
        StringBuilder sink = new StringBuilder();
        try (Channel first = new Channel("first", false, sink)) {
            if (flag) {
                sink.append("in;");
            }
        }
        // `javac` reuses `first`'s dead local slot for `second`; JLS §14.20.3 requires `first`
        // not to leak out of the TWR header into `self.declared`, so `second` must re-declare it.
        Channel second = new Channel("second", false, sink);
        second.close();
        return sink.toString();
    }

    public static void main(String[] args) throws Exception {
        System.out.println(runShiftedAndReused(3, false, false));
        System.out.println(runShiftedAndReused(5, true, true));
        System.out.println(runShiftedAndReused(7, false, true));
        System.out.println(runShiftedAndReused(9, true, false));
        System.out.println(postTwrSlotReuse(true));
        System.out.println(postTwrSlotReuse(false));
    }
}
"##;

#[test]
fn metamorphic_renamed_shifted_and_slot_reused_twr_round_trips_both_jdks() {
    let compilers: Vec<(&str, Option<PathBuf>)> = {
        let mut list = vec![("jdk23_rel8", None)];
        if let Some(javac8) = find_corretto8_javac() {
            list.push(("corretto8", Some(javac8)));
        }
        list
    };

    for (tag, javac8) in compilers {
        let orig_dir = ScratchDir::new(&format!("t2-meta-orig-{tag}"));
        if let Some(javac8_path) = &javac8 {
            compile_with_corretto8(
                javac8_path,
                orig_dir.path(),
                &[("t2meta/RenamedShiftedTwr.java", METAMORPHIC_TWR_SRC)],
            );
        } else {
            compile_java8(
                orig_dir.path(),
                &[("t2meta/RenamedShiftedTwr.java", METAMORPHIC_TWR_SRC)],
                false,
            );
        }
        let expected = run_java(orig_dir.path(), "t2meta.RenamedShiftedTwr");

        let jar = build_jar_from_dir(
            orig_dir.path(),
            &[
                "t2meta/RenamedShiftedTwr.class",
                "t2meta/RenamedShiftedTwr$Channel.class",
            ],
        );
        let snapshot = open_snapshot(jar);
        let report = recover_jar_class(&snapshot, "t2meta/RenamedShiftedTwr");
        let method = recover_method(&report, "runShiftedAndReused");
        assert_structured_no_fallback(method, &format!("[{tag}] runShiftedAndReused"));
        assert!(
            method.text.contains("try (")
                && method.text.contains("catch (java.lang.Exception")
                && method.text.contains(";post="),
            "[{tag}] deformed TWR must recover cleanly:\n{}",
            method.text
        );
        let reuse_method = recover_method(&report, "postTwrSlotReuse");
        assert_structured_no_fallback(reuse_method, &format!("[{tag}] postTwrSlotReuse"));
        assert!(
            reuse_method.text.contains("try ("),
            "[{tag}] postTwrSlotReuse must recover TWR and re-declare post-TWR local:\n{}",
            reuse_method.text
        );

        let rec_dir = ScratchDir::new(&format!("t2-meta-rec-{tag}"));
        fs::create_dir_all(rec_dir.path().join("t2meta")).expect("mkdir");
        fs::write(
            rec_dir
                .path()
                .join("t2meta/RenamedShiftedTwr$Channel.class"),
            fs::read(
                orig_dir
                    .path()
                    .join("t2meta/RenamedShiftedTwr$Channel.class"),
            )
            .expect("read Channel"),
        )
        .expect("write Channel");
        let src = rec_dir.path().join("t2meta/RenamedShiftedTwr.java");
        fs::write(&src, &report.text).expect("write recovered");
        let compile = Command::new(java_tool("javac"))
            .args(["--release", "8", "-cp"])
            .arg(rec_dir.path())
            .arg("-d")
            .arg(rec_dir.path())
            .arg(&src)
            .output()
            .expect("javac");
        assert!(
            compile.status.success(),
            "[{tag}] recompiled RenamedShiftedTwr failed:\n{}\n--- source ---\n{}",
            String::from_utf8_lossy(&compile.stderr),
            report.text
        );
        assert_eq!(
            run_java(rec_dir.path(), "t2meta.RenamedShiftedTwr"),
            expected
        );
    }
}

/// Negative counterexamples for Task 2.1:
/// 1. Enclosing catch row placed BEFORE the TWR synthetic rows in the exception table;
/// 2. Reversed `addSuppressed(close_ex, primary)` operand order;
/// 3. TWR body jumping directly to `join`, bypassing `close()`;
/// 4. JDK 8 `twr_lead` lead slot written a 3rd time inside the TWR body.
#[test]
fn adversarial_twr_mutations_are_strictly_refused() {
    let compilers: Vec<(&str, Option<PathBuf>)> = {
        let mut list = vec![("jdk23_rel8", None)];
        if let Some(javac8) = find_corretto8_javac() {
            list.push(("corretto8", Some(javac8)));
        }
        list
    };

    for (tag, javac8) in &compilers {
        let dir = ScratchDir::new(&format!("t2-neg-{tag}"));
        if let Some(javac8_path) = javac8 {
            compile_with_corretto8(
                javac8_path,
                dir.path(),
                &[("t2/TwrSuppressedCase.java", A2_TWR_SUPPRESSED_SRC)],
            );
        } else {
            compile_java8(
                dir.path(),
                &[("t2/TwrSuppressedCase.java", A2_TWR_SUPPRESSED_SRC)],
                false,
            );
        }
        let orig_bytes = fs::read(dir.path().join("t2/TwrSuppressedCase.class")).expect("read");
        let res_bytes = fs::read(dir.path().join("t2/TwrSuppressedCase$Res.class")).expect("read");
        let layout = parse_class_layout(&orig_bytes);
        let method = find_method(&layout, "twrSuppressed");
        assert!(
            method.exc_table_len >= 3,
            "[{tag}] twrSuppressed must have TWR + enclosing exception rows"
        );

        // Counterexample 1: Move enclosing catch row (last row) ahead of TWR synthetic rows (row 0).
        {
            let mut mutated = orig_bytes.clone();
            let last_off = method.exc_table_start + (method.exc_table_len - 1) * 8;
            let last_row = mutated[last_off..last_off + 8].to_vec();
            for row_idx in (1..method.exc_table_len).rev() {
                let dst = method.exc_table_start + row_idx * 8;
                let src = method.exc_table_start + (row_idx - 1) * 8;
                let tmp = mutated[src..src + 8].to_vec();
                mutated[dst..dst + 8].copy_from_slice(&tmp);
            }
            mutated[method.exc_table_start..method.exc_table_start + 8].copy_from_slice(&last_row);

            let jar = store_jar(&[
                (b"t2/TwrSuppressedCase.class", mutated.as_slice()),
                (b"t2/TwrSuppressedCase$Res.class", res_bytes.as_slice()),
            ]);
            let snapshot = open_snapshot(jar);
            let report = recover_jar_class(&snapshot, "t2/TwrSuppressedCase");
            assert_refused_no_twr(
                recover_method(&report, "twrSuppressed"),
                &format!("[{tag}] enclosing catch row before TWR synthetic row"),
            );
        }

        // Counterexample 2: Reverse `addSuppressed(close_ex, primary)` by swapping the two
        // `aload <slot>` operands immediately preceding `invokevirtual Throwable.addSuppressed`.
        {
            let mr_idx = layout
                .add_suppressed_methodref
                .expect("Throwable.addSuppressed methodref must exist");
            let [mr_hi, mr_lo] = mr_idx.to_be_bytes();
            let mut mutated = orig_bytes.clone();
            let code = &mut mutated[method.code_start..method.code_start + method.code_len];
            let mut swapped = 0usize;
            for i in 4..code.len().saturating_sub(2) {
                if code[i] == 0xb6
                    && code[i + 1] == mr_hi
                    && code[i + 2] == mr_lo
                    && code[i - 4] == 0x19
                    && code[i - 2] == 0x19
                {
                    code.swap(i - 3, i - 1);
                    swapped += 1;
                }
            }
            assert!(
                swapped >= 1,
                "[{tag}] expected at least one `aload A; aload B; invokevirtual addSuppressed` site"
            );

            let jar = store_jar(&[
                (b"t2/TwrSuppressedCase.class", mutated.as_slice()),
                (b"t2/TwrSuppressedCase$Res.class", res_bytes.as_slice()),
            ]);
            let snapshot = open_snapshot(jar);
            let report = recover_jar_class(&snapshot, "t2/TwrSuppressedCase");
            assert_refused_no_twr(
                recover_method(&report, "twrSuppressed"),
                &format!("[{tag}] reversed addSuppressed(close_ex, primary)"),
            );
        }

        // Counterexample 3: Patch `ifeq <body_end>` inside body to jump directly to `join`
        // (the enclosing row's `end_bci`, past `normal_close`), bypassing `close()`.
        {
            let mut mutated = orig_bytes.clone();
            let last_off = method.exc_table_start + (method.exc_table_len - 1) * 8;
            let enclosing_end_bci = read_u16(&mutated, last_off + 2);
            // Locate the TWR body row (the row with smallest `start_bci` > enclosing `start_bci`
            // whose `start_bci < end_bci < enclosing_end_bci`).
            let enclosing_start_bci = read_u16(&mutated, last_off);
            let mut body_range = None;
            for r in 0..method.exc_table_len - 1 {
                let off = method.exc_table_start + r * 8;
                let s = read_u16(&mutated, off);
                let e = read_u16(&mutated, off + 2);
                if s > enclosing_start_bci && e < enclosing_end_bci {
                    let candidate = (s, e);
                    if body_range.is_none_or(|(bs, _)| candidate.0 < bs) {
                        body_range = Some(candidate);
                    }
                }
            }
            let (body_start, body_end) =
                body_range.expect("TWR body exception row range must exist");
            let code = &mut mutated[method.code_start..method.code_start + method.code_len];
            let mut patched = false;
            for bci in usize::from(body_start)..usize::from(body_end).saturating_sub(2) {
                if code[bci] == 0x99 {
                    let rel = i16::from_be_bytes([code[bci + 1], code[bci + 2]]);
                    let target = (bci as isize + rel as isize) as u16;
                    if target == body_end {
                        let new_rel = (enclosing_end_bci as isize - bci as isize) as i16;
                        code[bci + 1..bci + 3].copy_from_slice(&new_rel.to_be_bytes());
                        patched = true;
                        break;
                    }
                }
            }
            assert!(
                patched,
                "[{tag}] expected `ifeq {body_end}` inside body [{body_start}, {body_end})"
            );

            let jar = store_jar(&[
                (b"t2/TwrSuppressedCase.class", mutated.as_slice()),
                (b"t2/TwrSuppressedCase$Res.class", res_bytes.as_slice()),
            ]);
            let snapshot = open_snapshot(jar);
            let report = recover_jar_class(&snapshot, "t2/TwrSuppressedCase");
            assert_refused_no_twr(
                recover_method(&report, "twrSuppressed"),
                &format!("[{tag}] body jumping past normal close to join"),
            );
        }
    }

    // Counterexample 4: JDK 8 `twr_lead` lead slot written a 3rd time inside the TWR body.
    if let Some(javac8_path) = find_corretto8_javac() {
        const LEAD_OVERWRITE_CONTROL_SRC: &str = r#"
package t2neg;

import java.io.Closeable;
import java.io.IOException;

public class LeadSlotControl {
    static class Res implements Closeable {
        final StringBuilder log;
        Res(StringBuilder log) { this.log = log; }
        @Override
        public void close() throws IOException { log.append("c"); }
    }

    public static String probe(int pad0, int pad1, int pad2, boolean flag, StringBuilder log) {
        Object scratch = "init";
        try (Res r = new Res(log)) {
            scratch = null;
            if (flag) {
                log.append("b");
            }
        } catch (Exception e) {
            log.append("e");
        }
        return scratch == null ? log.toString() : "x";
    }
}
"#;
        let ctrl_dir = ScratchDir::new("t2-neg-lead-ctrl");
        compile_with_corretto8(
            &javac8_path,
            ctrl_dir.path(),
            &[("t2neg/LeadSlotControl.java", LEAD_OVERWRITE_CONTROL_SRC)],
        );
        let ctrl_bytes =
            fs::read(ctrl_dir.path().join("t2neg/LeadSlotControl.class")).expect("read");
        let ctrl_res =
            fs::read(ctrl_dir.path().join("t2neg/LeadSlotControl$Res.class")).expect("read");

        // First verify the unmutated control recovers cleanly under Corretto 8 `twr_lead`.
        {
            let jar = store_jar(&[
                (b"t2neg/LeadSlotControl.class", ctrl_bytes.as_slice()),
                (b"t2neg/LeadSlotControl$Res.class", ctrl_res.as_slice()),
            ]);
            let snapshot = open_snapshot(jar);
            let report = recover_jar_class(&snapshot, "t2neg/LeadSlotControl");
            let method = recover_method(&report, "probe");
            assert_structured_no_fallback(method, "[corretto8] unmutated LeadSlotControl.probe");
            assert!(
                method.text.contains("try ("),
                "[corretto8] control must recover TWR:\n{}",
                method.text
            );
        }

        // Now find the JDK 8 `PrimaryLead` pair (`0x01, 0x3a, lead_slot`) immediately preceding the
        // TWR body row's `start_bci`, and redirect the body's `0x01, 0x3a, scratch_slot` (`scratch = null;`)
        // to overwrite `lead_slot` — giving the lead slot a 3rd write!
        let layout = parse_class_layout(&ctrl_bytes);
        let method = find_method(&layout, "probe");
        let mut mutated = ctrl_bytes.clone();
        let code_slice = &mutated[method.code_start..method.code_start + method.code_len];

        // Find the catch-all TWR level row (`catch_type == 0`) immediately preceded by `aconst_null; astore <lead_slot>`.
        let mut found_level: Option<(u16, u16, u8)> = None;
        for r in 0..method.exc_table_len {
            let off = method.exc_table_start + r * 8;
            let s = read_u16(&mutated, off);
            let e = read_u16(&mutated, off + 2);
            let catch_type = read_u16(&mutated, off + 6);
            if catch_type == 0
                && s >= 3
                && code_slice[usize::from(s) - 3] == 0x01
                && code_slice[usize::from(s) - 2] == 0x3a
            {
                found_level = Some((s, e, code_slice[usize::from(s) - 1]));
                break;
            }
        }
        let (body_start, body_end, lead_slot) =
            found_level.expect("JDK 8 twr_lead level row with preceding aconst_null; astore");
        let code = &mut mutated[method.code_start..method.code_start + method.code_len];
        let mut patched = false;
        for bci in usize::from(body_start)..usize::from(body_end).saturating_sub(2) {
            if code[bci] == 0x01 && code[bci + 1] == 0x3a && code[bci + 2] != lead_slot {
                code[bci + 2] = lead_slot;
                patched = true;
                break;
            }
        }
        assert!(
            patched,
            "expected `aconst_null; astore <scratch>` inside body [{body_start}, {body_end})"
        );

        let jar = store_jar(&[
            (b"t2neg/LeadSlotControl.class", mutated.as_slice()),
            (b"t2neg/LeadSlotControl$Res.class", ctrl_res.as_slice()),
        ]);
        let snapshot = open_snapshot(jar);
        let report = recover_jar_class(&snapshot, "t2neg/LeadSlotControl");
        assert_refused_no_twr(
            recover_method(&report, "probe"),
            "[corretto8] lead slot written a 3rd time inside TWR body",
        );
    }
}
