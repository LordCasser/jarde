//! End-to-end regression tests for JVMS §4.7.6 `InnerClasses` structural gating of
//! `anonymous_return_sites` collection (`fix-class-source-false-partial-and-linear-scan-reads`
//! Task 1.1 / 1.2).
//!
//! Every case runs through the public `Engine::class_source` entry point and validates positive
//! recoveries via controlled `javac --release 8` recompilation and `java -Xverify:all` execution
//! comparison against the original compiled bytecode.

mod common;

use common::{
    ScratchDir, class_source_request, compile_java8, java_tool, non_comment_text, open_snapshot,
    store_jar,
};
use jarde::class_source::ClassSourceAnonymousInterfaceProjection;
use jarde::*;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

fn recover_public_class_source(
    snapshot: &ArtifactSnapshot,
    internal_name: &str,
) -> ClassSourceReport {
    let request = class_source_request(snapshot, internal_name, EnvironmentPolicy::PlainJar);
    let mut budget = task_budget(&[]).expect("default budget");
    match Engine::new()
        .class_source(std::slice::from_ref(snapshot), &request, &mut budget)
        .expect("Engine::class_source succeeds")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("expected Performed for {internal_name}, got {other:?}"),
    }
}

fn jar_from_dir(dir: &Path, class_files: &[&str]) -> Vec<u8> {
    let owned: Vec<(Vec<u8>, Vec<u8>)> = class_files
        .iter()
        .map(|rel| {
            let bytes = fs::read(dir.join(rel))
                .unwrap_or_else(|err| panic!("missing compiled class `{rel}`: {err}"));
            (rel.as_bytes().to_vec(), bytes)
        })
        .collect();
    let refs: Vec<(&[u8], &[u8])> = owned
        .iter()
        .map(|(name, bytes)| (name.as_slice(), bytes.as_slice()))
        .collect();
    store_jar(&refs)
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create target dir");
    for entry in fs::read_dir(src).expect("read source dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target);
        } else {
            fs::copy(&path, &target).expect("copy file");
        }
    }
}

fn compile_java8_with_classpath(
    src_dir: &Path,
    out_dir: &Path,
    sources: &[(&str, &str)],
    classpath: Option<&Path>,
) {
    fs::create_dir_all(out_dir).expect("create out dir");
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = src_dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent");
        }
        fs::write(&path, content).expect("write java source");
        paths.push(path);
    }
    let mut cmd = Command::new(java_tool("javac"));
    cmd.args(["--release", "8", "-g:none"]);
    if let Some(cp) = classpath {
        cmd.arg("-cp").arg(cp);
    }
    cmd.arg("-d").arg(out_dir).args(&paths);
    let output = cmd.output().expect("javac starts");
    assert!(
        output.status.success(),
        "javac --release 8 failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_java_verified(classpath: &Path, main_class: &str) -> String {
    run_java_verified_with_flags(classpath, &[], main_class)
}

fn run_java_verified_with_flags(classpath: &Path, flags: &[&str], main_class: &str) -> String {
    let output = Command::new(java_tool("java"))
        .arg("-Xverify:all")
        .args(flags)
        .arg("-cp")
        .arg(classpath)
        .arg(main_class)
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "java -Xverify:all {flags:?} {main_class} failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

struct ClassFileInnerClassesLayout {
    this_class_cp_index: u16,
    super_class_cp_index: u16,
    class_names_by_cp_index: HashMap<u16, String>,
    /// Offset of `attribute_length` (u4) of the class-level `InnerClasses` attribute.
    attr_len_offset: usize,
    /// Offset of `number_of_classes` (u2) inside `InnerClasses`.
    count_offset: usize,
    number_of_classes: u16,
}

fn parse_inner_classes_layout(bytes: &[u8]) -> ClassFileInnerClassesLayout {
    let read_u16 = |pos: usize| u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
    let read_u32 = |pos: usize| {
        u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
    };

    let cp_count = read_u16(8);
    let mut cursor = 10usize;
    let mut utf8 = HashMap::<u16, String>::new();
    let mut class_name_index = HashMap::<u16, u16>::new();
    let mut idx = 1u16;
    while idx < cp_count {
        let tag = bytes[cursor];
        cursor += 1;
        match tag {
            1 => {
                let len = read_u16(cursor) as usize;
                cursor += 2;
                let text = String::from_utf8_lossy(&bytes[cursor..cursor + len]).into_owned();
                utf8.insert(idx, text);
                cursor += len;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => cursor += 4,
            5 | 6 => {
                cursor += 8;
                idx += 1;
            }
            7 => {
                let name_idx = read_u16(cursor);
                class_name_index.insert(idx, name_idx);
                cursor += 2;
            }
            8 | 16 | 19 | 20 => cursor += 2,
            15 => cursor += 3,
            other => panic!("unexpected constant pool tag {other}"),
        }
        idx += 1;
    }

    let class_names_by_cp_index: HashMap<u16, String> = class_name_index
        .into_iter()
        .filter_map(|(cp_idx, name_idx)| utf8.get(&name_idx).cloned().map(|name| (cp_idx, name)))
        .collect();

    let _access_flags = read_u16(cursor);
    let this_class_cp_index = read_u16(cursor + 2);
    let super_class_cp_index = read_u16(cursor + 4);
    cursor += 6;

    let interfaces_count = read_u16(cursor) as usize;
    cursor += 2 + interfaces_count * 2;

    for _section in 0..2 {
        // fields, then methods
        let count = read_u16(cursor) as usize;
        cursor += 2;
        for _ in 0..count {
            cursor += 6;
            let attr_count = read_u16(cursor) as usize;
            cursor += 2;
            for _ in 0..attr_count {
                let attr_len = read_u32(cursor + 2) as usize;
                cursor += 6 + attr_len;
            }
        }
    }

    let class_attr_count = read_u16(cursor) as usize;
    cursor += 2;
    for _ in 0..class_attr_count {
        let name_idx = read_u16(cursor);
        let attr_len_offset = cursor + 2;
        let attr_len = read_u32(attr_len_offset) as usize;
        let body_start = cursor + 6;
        if utf8.get(&name_idx).map(String::as_str) == Some("InnerClasses") {
            let number_of_classes = read_u16(body_start);
            return ClassFileInnerClassesLayout {
                this_class_cp_index,
                super_class_cp_index,
                class_names_by_cp_index,
                attr_len_offset,
                count_offset: body_start,
                number_of_classes,
            };
        }
        cursor = body_start + attr_len;
    }

    panic!("InnerClasses attribute not found");
}

fn duplicate_anonymous_inner_class_row(class_bytes: &[u8], target_internal_name: &str) -> Vec<u8> {
    let layout = parse_inner_classes_layout(class_bytes);
    let rows_start = layout.count_offset + 2;
    let mut matching_row = None;
    for i in 0..usize::from(layout.number_of_classes) {
        let row_offset = rows_start + i * 8;
        let inner_cp = u16::from_be_bytes([class_bytes[row_offset], class_bytes[row_offset + 1]]);
        let inner_name_cp =
            u16::from_be_bytes([class_bytes[row_offset + 4], class_bytes[row_offset + 5]]);
        if inner_name_cp == 0
            && layout
                .class_names_by_cp_index
                .get(&inner_cp)
                .map(String::as_str)
                == Some(target_internal_name)
        {
            matching_row = Some(class_bytes[row_offset..row_offset + 8].to_vec());
            break;
        }
    }
    let row_bytes = matching_row.expect("anonymous InnerClasses row must exist");

    let insert_at = rows_start + usize::from(layout.number_of_classes) * 8;
    let mut patched = Vec::with_capacity(class_bytes.len() + 8);
    patched.extend_from_slice(&class_bytes[..insert_at]);
    patched.extend_from_slice(&row_bytes);
    patched.extend_from_slice(&class_bytes[insert_at..]);

    let old_attr_len = u32::from_be_bytes([
        patched[layout.attr_len_offset],
        patched[layout.attr_len_offset + 1],
        patched[layout.attr_len_offset + 2],
        patched[layout.attr_len_offset + 3],
    ]);
    patched[layout.attr_len_offset..layout.attr_len_offset + 4]
        .copy_from_slice(&(old_attr_len + 8).to_be_bytes());
    patched[layout.count_offset..layout.count_offset + 2]
        .copy_from_slice(&(layout.number_of_classes + 1).to_be_bytes());
    patched
}

fn patch_anonymous_row_outer_class(
    class_bytes: &[u8],
    target_internal_name: &str,
    use_this_class_as_outer: bool,
) -> Vec<u8> {
    let layout = parse_inner_classes_layout(class_bytes);
    let outer_cp = if use_this_class_as_outer {
        layout.this_class_cp_index
    } else {
        layout.super_class_cp_index
    };
    assert_ne!(
        outer_cp, 0,
        "selected outer_class CP index must be non-zero"
    );

    let rows_start = layout.count_offset + 2;
    let mut patched = class_bytes.to_vec();
    let mut found = false;
    for i in 0..usize::from(layout.number_of_classes) {
        let row_offset = rows_start + i * 8;
        let inner_cp = u16::from_be_bytes([patched[row_offset], patched[row_offset + 1]]);
        let inner_name_cp = u16::from_be_bytes([patched[row_offset + 4], patched[row_offset + 5]]);
        if inner_name_cp == 0
            && layout
                .class_names_by_cp_index
                .get(&inner_cp)
                .map(String::as_str)
                == Some(target_internal_name)
        {
            patched[row_offset + 2..row_offset + 4].copy_from_slice(&outer_cp.to_be_bytes());
            found = true;
            break;
        }
    }
    assert!(found, "anonymous InnerClasses row must exist");
    patched
}

#[test]
fn ordinary_factory_class_keeps_complete_execution_preserves_override_and_recompiles() {
    let dir = ScratchDir::new("anon-gate-ordinary-factory");
    let orig_cls = dir.path().join("orig_cls");
    fs::create_dir_all(&orig_cls).expect("create orig_cls");

    compile_java8(
        &orig_cls,
        &[
            (
                "p/SpanBase.java",
                r#"package p;
public abstract class SpanBase {
    public abstract double width();
    public String summary() {
        return "base:" + width();
    }
}
"#,
            ),
            (
                "p/DoubleSpan.java",
                r#"package p;
public final class DoubleSpan extends SpanBase {
    private final double min;
    private final double max;

    public DoubleSpan(double min, double max) {
        this.min = min;
        this.max = max;
    }

    public static DoubleSpan of(double min, double max) {
        return new DoubleSpan(min, max);
    }

    @Override
    public double width() {
        return this.max - this.min;
    }

    @Override
    public String summary() {
        return "span[" + this.min + "," + this.max + "]=" + width();
    }
}
"#,
            ),
            (
                "p/Driver.java",
                r#"package p;
public class Driver {
    public static void main(String[] args) {
        SpanBase span = DoubleSpan.of(1.5, 4.25);
        System.out.println(span.width() + "|" + span.summary());
    }
}
"#,
            ),
        ],
        false,
    );

    let orig_stdout = run_java_verified(&orig_cls, "p.Driver");
    let jar = jar_from_dir(&orig_cls, &["p/SpanBase.class", "p/DoubleSpan.class"]);
    let snap = open_snapshot(jar);
    let report = recover_public_class_source(&snap, "p/DoubleSpan");

    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "ordinary factory class must complete without false Partial: {:?}\ndiagnostics={:?}",
        report.execution,
        report.diagnostics
    );
    assert_eq!(
        report.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Absent,
        "ordinary factory class must keep anonymous projection Absent"
    );
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.code == "anonymous_typed_nesting_unproved"),
        "must not emit anonymous_typed_nesting_unproved: {:?}",
        report.diagnostics
    );
    let body = non_comment_text(&report.text);
    assert!(
        body.contains("@Override"),
        "Complete execution must allow @Override projection to run:\n{}",
        report.text
    );

    let recomp_src = dir.path().join("recomp_src");
    let recomp_cls = dir.path().join("recomp_cls");
    copy_dir_recursive(&orig_cls, &recomp_cls);
    fs::remove_file(recomp_cls.join("p/DoubleSpan.class")).expect("remove original DoubleSpan");
    compile_java8_with_classpath(
        &recomp_src,
        &recomp_cls,
        &[("p/DoubleSpan.java", &report.text)],
        Some(&orig_cls),
    );
    let recomp_stdout = run_java_verified(&recomp_cls, "p.Driver");
    assert_eq!(recomp_stdout, orig_stdout);

    // Metamorphic variant: rename package/classes/methods, change values, and add padding fields
    // and methods to shift CP indices and BCI offsets.
    let meta_orig_cls = dir.path().join("meta_orig_cls");
    fs::create_dir_all(&meta_orig_cls).expect("create meta_orig_cls");
    compile_java8(
        &meta_orig_cls,
        &[
            (
                "q/MetricBase.java",
                r#"package q;
public abstract class MetricBase {
    public abstract double delta();
    public String formatTag() {
        return "metric:" + delta();
    }
}
"#,
            ),
            (
                "q/IntervalMetric.java",
                r#"package q;
public final class IntervalMetric extends MetricBase {
    private static final int PAD_A = 19;
    private static final String PAD_B = "offset-shift";
    private final double lo;
    private final double hi;

    public IntervalMetric(double lo, double hi) {
        this.lo = lo;
        this.hi = hi;
    }

    public static int paddingProbe(int x) {
        return x + PAD_A + PAD_B.length();
    }

    public static IntervalMetric create(double lo, double hi) {
        return new IntervalMetric(lo, hi);
    }

    @Override
    public double delta() {
        return this.hi - this.lo;
    }

    @Override
    public String formatTag() {
        return "interval(" + this.lo + ".." + this.hi + ")=" + delta() + ":" + paddingProbe(2);
    }
}
"#,
            ),
            (
                "q/MetaDriver.java",
                r#"package q;
public class MetaDriver {
    public static void main(String[] args) {
        MetricBase metric = IntervalMetric.create(10.0, 27.5);
        System.out.println(metric.delta() + "|" + metric.formatTag());
    }
}
"#,
            ),
        ],
        false,
    );

    let meta_orig_stdout = run_java_verified(&meta_orig_cls, "q.MetaDriver");
    let meta_jar = jar_from_dir(
        &meta_orig_cls,
        &["q/MetricBase.class", "q/IntervalMetric.class"],
    );
    let meta_snap = open_snapshot(meta_jar);
    let meta_report = recover_public_class_source(&meta_snap, "q/IntervalMetric");

    assert!(
        matches!(meta_report.execution, ExecutionReport::Complete { .. }),
        "metamorphic ordinary factory must complete: {:?}\ndiagnostics={:?}",
        meta_report.execution,
        meta_report.diagnostics
    );
    assert_eq!(
        meta_report.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Absent
    );
    assert!(
        non_comment_text(&meta_report.text).contains("@Override"),
        "metamorphic variant must preserve @Override:\n{}",
        meta_report.text
    );

    let meta_recomp_src = dir.path().join("meta_recomp_src");
    let meta_recomp_cls = dir.path().join("meta_recomp_cls");
    copy_dir_recursive(&meta_orig_cls, &meta_recomp_cls);
    fs::remove_file(meta_recomp_cls.join("q/IntervalMetric.class"))
        .expect("remove original IntervalMetric");
    compile_java8_with_classpath(
        &meta_recomp_src,
        &meta_recomp_cls,
        &[("q/IntervalMetric.java", &meta_report.text)],
        Some(&meta_orig_cls),
    );
    let meta_recomp_stdout = run_java_verified(&meta_recomp_cls, "q.MetaDriver");
    assert_eq!(meta_recomp_stdout, meta_orig_stdout);
}

#[test]
fn coexisting_ordinary_factory_and_anonymous_interface_projects_cleanly_and_recompiles() {
    let dir = ScratchDir::new("anon-gate-coexisting");
    let orig_cls = dir.path().join("orig_cls");
    fs::create_dir_all(&orig_cls).expect("create orig_cls");

    compile_java8(
        &orig_cls,
        &[
            (
                "I.java",
                r#"public interface I {
    int value();
}
"#,
            ),
            (
                "Helper.java",
                r#"public final class Helper {
    private final int tag;

    public Helper(int tag) {
        this.tag = tag;
    }

    public int tag() {
        return this.tag;
    }
}
"#,
            ),
            (
                "CoexistFactory.java",
                r#"public class CoexistFactory {
    public static Helper makeHelper(int tag) {
        return new Helper(tag);
    }

    public static I makeAnon() {
        return new I() {
            @Override
            public int value() {
                return 42;
            }
        };
    }
}
"#,
            ),
            (
                "Driver.java",
                r#"public class Driver {
    public static void main(String[] args) {
        System.out.println(CoexistFactory.makeHelper(9).tag() + "|" + CoexistFactory.makeAnon().value());
    }
}
"#,
            ),
        ],
        false,
    );

    let orig_stdout = run_java_verified(&orig_cls, "Driver");
    let jar = jar_from_dir(
        &orig_cls,
        &[
            "I.class",
            "Helper.class",
            "CoexistFactory.class",
            "CoexistFactory$1.class",
        ],
    );
    let snap = open_snapshot(jar);
    let report = recover_public_class_source(&snap, "CoexistFactory");

    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "coexisting factory + anonymous interface must complete: {:?}\ndiagnostics={:?}",
        report.execution,
        report.diagnostics
    );
    assert!(
        matches!(
            report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Projected { .. }
        ),
        "coexisting ordinary factory must not suppress anonymous interface projection: {:?}\n{}",
        report.anonymous_interface_projection,
        report.text
    );
    let body = non_comment_text(&report.text);
    assert!(
        !body.contains("CoexistFactory$1"),
        "anonymous class must be folded inline:\n{}",
        report.text
    );
    assert!(
        body.contains("return new Helper(") && body.contains("return new I() {"),
        "both ordinary factory return and projected anonymous interface must be present:\n{}",
        report.text
    );

    let recomp_src = dir.path().join("recomp_src");
    let recomp_cls = dir.path().join("recomp_cls");
    copy_dir_recursive(&orig_cls, &recomp_cls);
    fs::remove_file(recomp_cls.join("CoexistFactory.class")).expect("remove CoexistFactory.class");
    fs::remove_file(recomp_cls.join("CoexistFactory$1.class"))
        .expect("remove CoexistFactory$1.class");
    compile_java8_with_classpath(
        &recomp_src,
        &recomp_cls,
        &[("CoexistFactory.java", &report.text)],
        Some(&orig_cls),
    );
    let recomp_stdout = run_java_verified(&recomp_cls, "Driver");
    assert_eq!(recomp_stdout, orig_stdout);

    // Metamorphic variant: renamed symbols, shifted values and offsets, plus reversed method order.
    let meta_orig_cls = dir.path().join("meta_orig_cls");
    fs::create_dir_all(&meta_orig_cls).expect("create meta_orig_cls");
    compile_java8(
        &meta_orig_cls,
        &[
            (
                "Provider.java",
                r#"public interface Provider {
    int compute();
}
"#,
            ),
            (
                "Payload.java",
                r#"public final class Payload {
    private final String label;

    public Payload(String label) {
        this.label = label;
    }

    public String label() {
        return this.label;
    }
}
"#,
            ),
            (
                "MixedProducer.java",
                r#"public class MixedProducer {
    private static final int SHIFT = 11;

    public static int shifted(int x) {
        return x + SHIFT;
    }

    public static Provider makeProvider() {
        return new Provider() {
            @Override
            public int compute() {
                return 108;
            }
        };
    }

    public static Payload makePayload(String label) {
        return new Payload(label);
    }
}
"#,
            ),
            (
                "MetaDriver.java",
                r#"public class MetaDriver {
    public static void main(String[] args) {
        System.out.println(
            MixedProducer.shifted(5)
                + "|"
                + MixedProducer.makePayload("ok").label()
                + "|"
                + MixedProducer.makeProvider().compute()
        );
    }
}
"#,
            ),
        ],
        false,
    );

    let meta_orig_stdout = run_java_verified(&meta_orig_cls, "MetaDriver");
    let meta_jar = jar_from_dir(
        &meta_orig_cls,
        &[
            "Provider.class",
            "Payload.class",
            "MixedProducer.class",
            "MixedProducer$1.class",
        ],
    );
    let meta_snap = open_snapshot(meta_jar);
    let meta_report = recover_public_class_source(&meta_snap, "MixedProducer");

    assert!(
        matches!(meta_report.execution, ExecutionReport::Complete { .. }),
        "metamorphic coexisting class must complete: {:?}\ndiagnostics={:?}",
        meta_report.execution,
        meta_report.diagnostics
    );
    assert!(
        matches!(
            meta_report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Projected { .. }
        ),
        "metamorphic coexisting class must project anonymous interface: {:?}",
        meta_report.anonymous_interface_projection
    );
    let meta_body = non_comment_text(&meta_report.text);
    assert!(
        !meta_body.contains("MixedProducer$1") && meta_body.contains("return new Provider() {"),
        "metamorphic anonymous interface must fold cleanly:\n{}",
        meta_report.text
    );

    let meta_recomp_src = dir.path().join("meta_recomp_src");
    let meta_recomp_cls = dir.path().join("meta_recomp_cls");
    copy_dir_recursive(&meta_orig_cls, &meta_recomp_cls);
    fs::remove_file(meta_recomp_cls.join("MixedProducer.class"))
        .expect("remove MixedProducer.class");
    fs::remove_file(meta_recomp_cls.join("MixedProducer$1.class"))
        .expect("remove MixedProducer$1.class");
    compile_java8_with_classpath(
        &meta_recomp_src,
        &meta_recomp_cls,
        &[("MixedProducer.java", &meta_report.text)],
        Some(&meta_orig_cls),
    );
    let meta_recomp_stdout = run_java_verified(&meta_recomp_cls, "MetaDriver");
    assert_eq!(meta_recomp_stdout, meta_orig_stdout);
}

#[test]
fn named_inner_and_local_class_returns_stay_absent_and_complete() {
    let dir = ScratchDir::new("anon-gate-named-and-local");
    let orig_cls = dir.path().join("orig_cls");
    fs::create_dir_all(&orig_cls).expect("create orig_cls");

    compile_java8(
        &orig_cls,
        &[
            (
                "p/Greeter.java",
                r#"package p;
public interface Greeter {
    String greet();
}
"#,
            ),
            (
                "p/NamedOwner.java",
                r#"package p;
public class NamedOwner {
    public static class NamedInner {
        private final int code;

        public NamedInner(int code) {
            this.code = code;
        }

        public int code() {
            return this.code;
        }
    }
}
"#,
            ),
            (
                "p/NamedReturnFactory.java",
                r#"package p;
public class NamedReturnFactory {
    public static NamedOwner.NamedInner makeNamed(int code) {
        return new NamedOwner.NamedInner(code);
    }
}
"#,
            ),
            (
                "p/SelfNamedFactory.java",
                r#"package p;
public class SelfNamedFactory {
    public static class NamedInner {
        private final int value;

        public NamedInner(int value) {
            this.value = value;
        }

        public int value() {
            return this.value;
        }
    }

    public static NamedInner create(int value) {
        return new NamedInner(value);
    }
}
"#,
            ),
            (
                "p/LocalReturnFactory.java",
                r#"package p;
public class LocalReturnFactory {
    public static Greeter makeLocal() {
        class LocalGreeter implements Greeter {
            @Override
            public String greet() {
                return "local-ok";
            }
        }
        return new LocalGreeter();
    }
}
"#,
            ),
            (
                "p/Driver.java",
                r#"package p;
public class Driver {
    public static void main(String[] args) {
        System.out.println(
            NamedReturnFactory.makeNamed(13).code()
                + "|"
                + SelfNamedFactory.create(29).value()
                + "|"
                + LocalReturnFactory.makeLocal().greet()
        );
    }
}
"#,
            ),
        ],
        false,
    );

    let orig_stdout = run_java_verified(&orig_cls, "p.Driver");
    let jar = jar_from_dir(
        &orig_cls,
        &[
            "p/Greeter.class",
            "p/NamedOwner.class",
            "p/NamedOwner$NamedInner.class",
            "p/NamedReturnFactory.class",
            "p/SelfNamedFactory.class",
            "p/SelfNamedFactory$NamedInner.class",
            "p/LocalReturnFactory.class",
            "p/LocalReturnFactory$1LocalGreeter.class",
        ],
    );
    let snap = open_snapshot(jar);

    // External named inner class return: InnerClasses has outer_class=Some(NamedOwner), inner_name=Some("NamedInner").
    let named_report = recover_public_class_source(&snap, "p/NamedReturnFactory");
    assert!(
        matches!(named_report.execution, ExecutionReport::Complete { .. }),
        "external named inner class return must complete: {:?}\ndiagnostics={:?}",
        named_report.execution,
        named_report.diagnostics
    );
    assert_eq!(
        named_report.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Absent
    );
    assert!(
        !named_report
            .diagnostics
            .iter()
            .any(|d| d.code == "anonymous_typed_nesting_unproved"),
        "named inner return must not trigger anonymous refusal: {:?}",
        named_report.diagnostics
    );

    // Own named inner class return.
    let self_named_report = recover_public_class_source(&snap, "p/SelfNamedFactory");
    assert!(
        matches!(
            self_named_report.execution,
            ExecutionReport::Complete { .. }
        ),
        "self named inner class return must complete: {:?}\ndiagnostics={:?}",
        self_named_report.execution,
        self_named_report.diagnostics
    );
    assert_eq!(
        self_named_report.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Absent
    );
    assert!(
        !self_named_report
            .diagnostics
            .iter()
            .any(|d| d.code == "anonymous_typed_nesting_unproved"),
        "self named inner return must not trigger anonymous refusal: {:?}",
        self_named_report.diagnostics
    );

    // Local class return: InnerClasses has outer_class=None, inner_name=Some("LocalGreeter").
    let local_report = recover_public_class_source(&snap, "p/LocalReturnFactory");
    assert!(
        matches!(local_report.execution, ExecutionReport::Complete { .. }),
        "local class return must complete: {:?}\ndiagnostics={:?}",
        local_report.execution,
        local_report.diagnostics
    );
    assert_eq!(
        local_report.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Absent
    );
    assert!(
        !local_report
            .diagnostics
            .iter()
            .any(|d| d.code == "anonymous_typed_nesting_unproved"),
        "local class return must not trigger anonymous refusal: {:?}",
        local_report.diagnostics
    );

    // Recompile & execute the recovered named inner factories to confirm semantic equivalence.
    let recomp_src = dir.path().join("recomp_src");
    let recomp_cls = dir.path().join("recomp_cls");
    copy_dir_recursive(&orig_cls, &recomp_cls);
    fs::remove_file(recomp_cls.join("p/NamedReturnFactory.class"))
        .expect("remove NamedReturnFactory");
    fs::remove_file(recomp_cls.join("p/SelfNamedFactory.class")).expect("remove SelfNamedFactory");
    fs::remove_file(recomp_cls.join("p/SelfNamedFactory$NamedInner.class"))
        .expect("remove SelfNamedFactory$NamedInner");
    compile_java8_with_classpath(
        &recomp_src,
        &recomp_cls,
        &[
            ("p/NamedReturnFactory.java", &named_report.text),
            ("p/SelfNamedFactory.java", &self_named_report.text),
        ],
        Some(&orig_cls),
    );
    let recomp_stdout = run_java_verified(&recomp_cls, "p.Driver");
    assert_eq!(recomp_stdout, orig_stdout);
}

#[test]
fn malformed_anonymous_inner_classes_rows_still_enter_refusal_and_keep_physical_source() {
    let dir = ScratchDir::new("anon-gate-malformed-rows");
    let orig_cls = dir.path().join("orig_cls");
    fs::create_dir_all(&orig_cls).expect("create orig_cls");

    compile_java8(
        &orig_cls,
        &[
            (
                "I.java",
                r#"public interface I {
    int value();
}
"#,
            ),
            (
                "AnonRoot.java",
                r#"public class AnonRoot {
    public static I make() {
        return new I() {
            @Override
            public int value() {
                return 7;
            }
        };
    }
}
"#,
            ),
        ],
        false,
    );

    let iface_bytes = fs::read(orig_cls.join("I.class")).expect("read I.class");
    let root_bytes = fs::read(orig_cls.join("AnonRoot.class")).expect("read AnonRoot.class");
    let child_bytes = fs::read(orig_cls.join("AnonRoot$1.class")).expect("read AnonRoot$1.class");

    // Baseline: unpatched anonymous interface projects cleanly.
    let baseline_snap = open_snapshot(store_jar(&[
        (b"I.class", &iface_bytes),
        (b"AnonRoot.class", &root_bytes),
        (b"AnonRoot$1.class", &child_bytes),
    ]));
    let baseline = recover_public_class_source(&baseline_snap, "AnonRoot");
    assert!(matches!(
        baseline.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(matches!(
        baseline.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Projected { .. }
    ));

    // Malformed case 1: duplicate anonymous InnerClasses row (two matching rows with inner_name=None).
    let duplicated_root = duplicate_anonymous_inner_class_row(&root_bytes, "AnonRoot$1");
    let dup_snap = open_snapshot(store_jar(&[
        (b"I.class", &iface_bytes),
        (b"AnonRoot.class", &duplicated_root),
        (b"AnonRoot$1.class", &child_bytes),
    ]));
    let dup_report = recover_public_class_source(&dup_snap, "AnonRoot");
    assert!(
        matches!(
            dup_report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Refused { .. }
        ),
        "duplicate anonymous InnerClasses row must refuse projection: {:?}",
        dup_report.anonymous_interface_projection
    );
    assert!(
        matches!(
            &dup_report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::Unsupported { code },
                ..
            } if code == "anonymous_typed_nesting_unproved"
        ),
        "duplicate anonymous row must surface anonymous_typed_nesting_unproved: {:?}",
        dup_report.execution
    );
    assert!(
        dup_report
            .diagnostics
            .iter()
            .any(|d| d.code == "anonymous_typed_nesting_unproved"),
        "diagnostics must record anonymous_typed_nesting_unproved: {:?}",
        dup_report.diagnostics
    );
    let dup_body = non_comment_text(&dup_report.text);
    assert!(
        dup_body.contains("new AnonRoot$1(") && !dup_body.contains("new I() {"),
        "duplicate row refusal must keep physical source without half-projection:\n{}",
        dup_report.text
    );

    // Malformed case 2: illegal outer_class.is_some() && inner_name.is_none() (non-root outer
    // class hits prepare_anonymous_interface_site directly).
    let illegal_outer_root = patch_anonymous_row_outer_class(&root_bytes, "AnonRoot$1", false);
    let illegal_outer_snap = open_snapshot(store_jar(&[
        (b"I.class", &iface_bytes),
        (b"AnonRoot.class", &illegal_outer_root),
        (b"AnonRoot$1.class", &child_bytes),
    ]));
    let illegal_outer_report = recover_public_class_source(&illegal_outer_snap, "AnonRoot");
    assert!(
        matches!(
            illegal_outer_report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Refused { .. }
        ),
        "illegal outer_class && inner_name=None row must refuse anonymous projection: {:?}",
        illegal_outer_report.anonymous_interface_projection
    );
    assert!(
        matches!(
            &illegal_outer_report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::Unsupported { code },
                ..
            } if code == "anonymous_typed_nesting_unproved"
        ),
        "illegal outer_class row must surface anonymous_typed_nesting_unproved: {:?}",
        illegal_outer_report.execution
    );
    assert!(
        illegal_outer_report
            .diagnostics
            .iter()
            .any(|d| d.code == "anonymous_typed_nesting_unproved"),
        "diagnostics must record anonymous_typed_nesting_unproved: {:?}",
        illegal_outer_report.diagnostics
    );
    let illegal_outer_body = non_comment_text(&illegal_outer_report.text);
    assert!(
        illegal_outer_body.contains("new AnonRoot$1(") && !illegal_outer_body.contains("new I() {"),
        "illegal outer_class refusal must keep physical source without half-projection:\n{}",
        illegal_outer_report.text
    );

    // Malformed case 3: illegal outer_class == this_class && inner_name.is_none() is rejected
    // cleanly at member-family nesting validation and keeps physical source without half-projection.
    let self_outer_root = patch_anonymous_row_outer_class(&root_bytes, "AnonRoot$1", true);
    let self_outer_snap = open_snapshot(store_jar(&[
        (b"I.class", &iface_bytes),
        (b"AnonRoot.class", &self_outer_root),
        (b"AnonRoot$1.class", &child_bytes),
    ]));
    let self_outer_report = recover_public_class_source(&self_outer_snap, "AnonRoot");
    assert!(
        !matches!(
            self_outer_report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Projected { .. }
        ),
        "self-outer anonymous row must never project: {:?}",
        self_outer_report.anonymous_interface_projection
    );
    assert!(
        matches!(
            self_outer_report.member_family,
            jarde::class_source::ClassSourceMemberFamily::Refused { .. }
        ),
        "self-outer row with inner_name=None must be refused by member-family validation: {:?}",
        self_outer_report.member_family
    );
    let self_outer_body = non_comment_text(&self_outer_report.text);
    assert!(
        self_outer_body.contains("new AnonRoot$1(") && !self_outer_body.contains("new I() {"),
        "self-outer refusal must keep physical source without half-projection:\n{}",
        self_outer_report.text
    );
}

#[test]
fn ordinary_factory_with_assert_projects_assert_and_keeps_anonymous_guard() {
    let dir = ScratchDir::new("anon-gate-ordinary-factory-assert");
    let orig_cls = dir.path().join("orig_cls");
    fs::create_dir_all(&orig_cls).expect("create orig_cls");

    compile_java8(
        &orig_cls,
        &[
            (
                "p/CheckedBox.java",
                r#"package p;
public final class CheckedBox {
    private final int value;

    public CheckedBox(int value) {
        this.value = value;
    }

    public static CheckedBox of(int value) {
        return new CheckedBox(value);
    }

    public int checkedValue() {
        assert this.value >= 0 : "negative";
        return this.value;
    }
}
"#,
            ),
            (
                "p/Driver.java",
                r#"package p;
public class Driver {
    public static void main(String[] args) {
        CheckedBox ok = CheckedBox.of(12);
        StringBuilder out = new StringBuilder();
        out.append("ok=").append(ok.checkedValue()).append('|');
        CheckedBox neg = CheckedBox.of(-3);
        try {
            out.append("neg=").append(neg.checkedValue());
        } catch (AssertionError err) {
            out.append("err=").append(err.getMessage());
        }
        System.out.println(out.toString());
    }
}
"#,
            ),
        ],
        false,
    );

    let orig_ea = run_java_verified_with_flags(&orig_cls, &["-ea"], "p.Driver");
    let orig_da = run_java_verified_with_flags(&orig_cls, &["-da"], "p.Driver");
    assert_ne!(
        orig_ea, orig_da,
        "driver must observe distinct behavior under -ea vs -da"
    );

    let jar = jar_from_dir(&orig_cls, &["p/CheckedBox.class"]);
    let snap = open_snapshot(jar);
    let report = recover_public_class_source(&snap, "p/CheckedBox");

    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "ordinary factory with assert must complete: {:?}\ndiagnostics={:?}",
        report.execution,
        report.diagnostics
    );
    assert_eq!(
        report.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Absent
    );
    let body = non_comment_text(&report.text);
    assert!(
        body.contains("assert "),
        "ordinary factory with assert must project assert statement:\n{}",
        report.text
    );
    assert!(
        !body.contains("$assertionsDisabled"),
        "ordinary factory with assert must hide synthetic $assertionsDisabled:\n{}",
        report.text
    );

    let recomp_src = dir.path().join("recomp_src");
    let recomp_cls = dir.path().join("recomp_cls");
    copy_dir_recursive(&orig_cls, &recomp_cls);
    fs::remove_file(recomp_cls.join("p/CheckedBox.class")).expect("remove original CheckedBox");
    compile_java8_with_classpath(
        &recomp_src,
        &recomp_cls,
        &[("p/CheckedBox.java", &report.text)],
        Some(&orig_cls),
    );
    let recomp_ea = run_java_verified_with_flags(&recomp_cls, &["-ea"], "p.Driver");
    let recomp_da = run_java_verified_with_flags(&recomp_cls, &["-da"], "p.Driver");
    assert_eq!(recomp_ea, orig_ea, "-ea behavior must match original");
    assert_eq!(recomp_da, orig_da, "-da behavior must match original");

    // Metamorphic variant: rename package/classes/methods, change values, and add padding fields
    // and methods to shift CP indices and BCI offsets.
    let meta_orig_cls = dir.path().join("meta_orig_cls");
    fs::create_dir_all(&meta_orig_cls).expect("create meta_orig_cls");
    compile_java8(
        &meta_orig_cls,
        &[
            (
                "q/GuardedToken.java",
                r#"package q;
public final class GuardedToken {
    private static final String MARK = "pad-assert";
    private final long salt;
    private final int amount;

    public GuardedToken(long salt, int amount) {
        this.salt = salt;
        this.amount = amount;
    }

    public int helperPad(int n) {
        return n + (int) this.salt + MARK.length();
    }

    public static GuardedToken create(long salt, int amount) {
        return new GuardedToken(salt, amount);
    }

    public int verifyAmount() {
        assert this.amount > 10 : "too-small";
        return this.amount + helperPad(1);
    }
}
"#,
            ),
            (
                "q/MetaDriver.java",
                r#"package q;
public class MetaDriver {
    public static void main(String[] args) {
        GuardedToken good = GuardedToken.create(17L, 25);
        StringBuilder out = new StringBuilder();
        out.append("good=").append(good.verifyAmount()).append('|');
        GuardedToken bad = GuardedToken.create(17L, 4);
        try {
            out.append("bad=").append(bad.verifyAmount());
        } catch (AssertionError err) {
            out.append("caught=").append(err.getMessage());
        }
        System.out.println(out.toString());
    }
}
"#,
            ),
        ],
        false,
    );

    let meta_orig_ea = run_java_verified_with_flags(&meta_orig_cls, &["-ea"], "q.MetaDriver");
    let meta_orig_da = run_java_verified_with_flags(&meta_orig_cls, &["-da"], "q.MetaDriver");
    assert_ne!(meta_orig_ea, meta_orig_da);

    let meta_jar = jar_from_dir(&meta_orig_cls, &["q/GuardedToken.class"]);
    let meta_snap = open_snapshot(meta_jar);
    let meta_report = recover_public_class_source(&meta_snap, "q/GuardedToken");

    assert!(
        matches!(meta_report.execution, ExecutionReport::Complete { .. }),
        "metamorphic ordinary factory with assert must complete: {:?}\ndiagnostics={:?}",
        meta_report.execution,
        meta_report.diagnostics
    );
    assert_eq!(
        meta_report.anonymous_interface_projection,
        ClassSourceAnonymousInterfaceProjection::Absent
    );
    let meta_body = non_comment_text(&meta_report.text);
    assert!(
        meta_body.contains("assert ") && !meta_body.contains("$assertionsDisabled"),
        "metamorphic ordinary factory with assert must project assert and hide $assertionsDisabled:\n{}",
        meta_report.text
    );

    let meta_recomp_src = dir.path().join("meta_recomp_src");
    let meta_recomp_cls = dir.path().join("meta_recomp_cls");
    copy_dir_recursive(&meta_orig_cls, &meta_recomp_cls);
    fs::remove_file(meta_recomp_cls.join("q/GuardedToken.class"))
        .expect("remove original GuardedToken");
    compile_java8_with_classpath(
        &meta_recomp_src,
        &meta_recomp_cls,
        &[("q/GuardedToken.java", &meta_report.text)],
        Some(&meta_orig_cls),
    );
    assert_eq!(
        run_java_verified_with_flags(&meta_recomp_cls, &["-ea"], "q.MetaDriver"),
        meta_orig_ea
    );
    assert_eq!(
        run_java_verified_with_flags(&meta_recomp_cls, &["-da"], "q.MetaDriver"),
        meta_orig_da
    );

    // Control: a genuine anonymous interface return alongside an `assert` statement must keep the
    // existing `anonymous_candidate` safety boundary so assert staging does not drop/block the
    // anonymous interface projection.
    let anon_assert_cls = dir.path().join("anon_assert_cls");
    fs::create_dir_all(&anon_assert_cls).expect("create anon_assert_cls");
    compile_java8(
        &anon_assert_cls,
        &[
            (
                "I.java",
                r#"public interface I {
    int value();
}
"#,
            ),
            (
                "AnonWithAssert.java",
                r#"public class AnonWithAssert {
    public static int checkPositive(int x) {
        assert x >= 0;
        return x;
    }

    public static I make() {
        return new I() {
            @Override
            public int value() {
                return 7;
            }
        };
    }
}
"#,
            ),
        ],
        false,
    );
    let anon_assert_jar = jar_from_dir(
        &anon_assert_cls,
        &["I.class", "AnonWithAssert.class", "AnonWithAssert$1.class"],
    );
    let anon_assert_snap = open_snapshot(anon_assert_jar);
    let anon_assert_report = recover_public_class_source(&anon_assert_snap, "AnonWithAssert");
    assert!(
        matches!(
            anon_assert_report.execution,
            ExecutionReport::Complete { .. }
        ),
        "genuine anonymous interface + assert must remain Complete: {:?}\ndiagnostics={:?}",
        anon_assert_report.execution,
        anon_assert_report.diagnostics
    );
    assert!(
        matches!(
            anon_assert_report.anonymous_interface_projection,
            ClassSourceAnonymousInterfaceProjection::Projected { .. }
        ),
        "genuine anonymous interface + assert must preserve anonymous projection boundary: {:?}\n{}",
        anon_assert_report.anonymous_interface_projection,
        anon_assert_report.text
    );
    let anon_assert_body = non_comment_text(&anon_assert_report.text);
    assert!(
        anon_assert_body.contains("$assertionsDisabled")
            && anon_assert_body.contains("return new I() {")
            && !anon_assert_body.contains("AnonWithAssert$1"),
        "genuine anonymous interface + assert must keep physical assert guard while folding anonymous class:\n{}",
        anon_assert_report.text
    );
}
