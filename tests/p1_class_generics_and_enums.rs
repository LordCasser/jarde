//! Public Engine end-to-end verification for Step 5 (P1.2):
//! 1. Standard non-Java-8 (Java 7) enum constant projection (`may_capture_group_code`).
//! 2. Nested enum with 3 constant-specific anonymous bodies folded into its enclosing class
//!    with `private Op(...)` constructor naming and folded subclass suppression in `source-tree`.
//! 3. Parameterized superclass `IntBox extends Box<Integer>` over a bounded generic parent
//!    `Box<T extends Number & Comparable<T>>` with covariant `Number`/`Integer` bridge hiding.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::fs;
use std::process::Command;
use std::slice;

const JAVA7_ENUM_SOURCE: &str = r#"package probe;

public enum Mode7 {
    STRICT,
    LENIENT;

    public static void main(String[] args) {
        System.out.println(STRICT.name() + "," + LENIENT.ordinal() + "," + values().length);
    }
}
"#;

const NESTED_BODY_ENUM_SOURCE: &str = r#"package probe;

public class CalcHost {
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

        private final String sym;

        Op(String sym) {
            this.sym = sym;
        }

        public String sym() {
            return sym;
        }

        public abstract int apply(int a, int b);
    }

    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        for (Op op : Op.values()) {
            sb.append(op.name()).append(op.sym()).append(op.apply(6, 7)).append(';');
        }
        sb.append(Op.class.isEnum()).append(',').append(Op.class.getEnumConstants().length);
        System.out.println(sb);
    }
}
"#;

const GENERIC_BRIDGE_SOURCE: &str = r#"package probe;

public class GenericBridgeHost {
    public static class Box<T extends Number & Comparable<T>> {
        public Box() {
        }

        public T get() {
            return null;
        }
    }

    public static class IntBox extends Box<Integer> {
        private final Integer value;

        public IntBox(Integer value) {
            this.value = value;
        }

        @Override
        public Integer get() {
            return value;
        }
    }

    public static void main(String[] args) {
        IntBox box = new IntBox(42);
        System.out.println("val=" + box.get()
            + ",sig=" + IntBox.class.getGenericSuperclass()
            + ",bounds=" + Box.class.getTypeParameters()[0].getBounds().length);
    }
}
"#;

const GENERIC_PARAM_BOX_SOURCE: &str = r#"package probe;

public class ParamBox<T extends Number & Comparable<T>> {
    private final T value;

    public ParamBox(T value) {
        this.value = value;
    }

    public T get() {
        return value;
    }
}
"#;

const GENERIC_PARAM_INT_BOX_SOURCE: &str = r#"package probe;

public class ParamIntBox extends ParamBox<Integer> {
    public ParamIntBox(Integer value) {
        super(value);
    }
}
"#;

const GENERIC_PARAM_DRIVER_SOURCE: &str = r#"package probe;

public class ParamBoxDriver {
    public static void main(String[] args) {
        ParamIntBox box = new ParamIntBox(42);
        System.out.println("val=" + box.get()
            + ",sig=" + ParamIntBox.class.getGenericSuperclass());
    }
}
"#;

fn compile_dir_to_jar(
    scratch: &ScratchDir,
    subdir: &str,
    release: &str,
    file_name: &str,
    source: &str,
) -> (Vec<u8>, std::path::PathBuf) {
    let src_dir = scratch.path().join(format!("{subdir}/src/probe"));
    let cls_dir = scratch.path().join(format!("{subdir}/orig"));
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();
    let src_file = src_dir.join(file_name);
    fs::write(&src_file, source).unwrap();
    let cc = Command::new(java_tool("javac"))
        .args(["--release", release, "-g:none", "-d"])
        .arg(&cls_dir)
        .arg(&src_file)
        .output()
        .expect("javac");
    assert!(
        cc.status.success(),
        "javac orig failed for {file_name}: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let mut entries = Vec::new();
    let probe_dir = cls_dir.join("probe");
    let mut names: Vec<_> = fs::read_dir(&probe_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    for name in names {
        let bytes = fs::read(probe_dir.join(&name)).unwrap();
        entries.push((format!("probe/{name}").into_bytes(), bytes));
    }
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(name, bytes)| (name.as_slice(), bytes.as_slice()))
        .collect();
    (store_jar(&refs), cls_dir)
}

fn run_java(cp: &std::path::Path, main_class: &str) -> String {
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(cp)
        .arg(main_class)
        .output()
        .expect("java");
    assert!(
        out.status.success(),
        "java {main_class} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn java7_enum_projects_constants_cleanly() {
    let scratch = ScratchDir::new("p1-java7-enum");
    let (jar, orig_cls) =
        compile_dir_to_jar(&scratch, "mode7", "8", "Mode7.java", JAVA7_ENUM_SOURCE);
    // Patch the single classfile's major version from 52 (Java 8) to 51 (Java 7) so this test
    // exercises non-Java-8 standard classfile admission even on modern JDK toolchains that drop
    // `--release 7`.
    let mut class_bytes = fs::read(orig_cls.join("probe/Mode7.class")).unwrap();
    class_bytes[6] = 0;
    class_bytes[7] = 51;
    let jar7 = store_jar(&[(b"probe/Mode7.class", &class_bytes)]);
    let orig_stdout = run_java(&orig_cls, "probe.Mode7");
    let _ = jar;

    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = open_snapshot(jar7);
    let request = class_source_request(&snapshot, "probe/Mode7", EnvironmentPolicy::PlainJar);
    let OperationOutcome::Performed(report) = engine
        .class_source(slice::from_ref(&snapshot), &request, &mut budget)
        .expect("class_source")
    else {
        panic!("expected performed class_source");
    };
    assert!(
        report.text.contains("STRICT,") && report.text.contains("LENIENT;"),
        "Java 7 enum must project its constants:\n{}",
        report.text
    );
    assert!(!report.text.contains("$VALUES"));

    let recomp_src = scratch.path().join("mode7/recomp_src/probe");
    let recomp_cls = scratch.path().join("mode7/recomp");
    fs::create_dir_all(&recomp_src).unwrap();
    fs::create_dir_all(&recomp_cls).unwrap();
    let out_file = recomp_src.join("Mode7.java");
    fs::write(&out_file, &report.text).unwrap();
    let cc2 = Command::new(java_tool("javac"))
        .args(["--release", "8", "-d"])
        .arg(&recomp_cls)
        .arg(&out_file)
        .output()
        .expect("javac recomp");
    assert!(
        cc2.status.success(),
        "javac recomp failed:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&cc2.stderr),
        report.text
    );
    assert_eq!(run_java(&recomp_cls, "probe.Mode7"), orig_stdout);
}

#[test]
fn nested_body_enum_and_generic_covariant_bridge_roundtrip_end_to_end() {
    let scratch = ScratchDir::new("p1-nested-enum-and-generics");
    for (subdir, file_name, main_class, source, expected_snippet) in [
        (
            "calc",
            "CalcHost.java",
            "probe.CalcHost",
            NESTED_BODY_ENUM_SOURCE,
            "private Op(java.lang.String",
        ),
        (
            "gen",
            "GenericBridgeHost.java",
            "probe.GenericBridgeHost",
            GENERIC_BRIDGE_SOURCE,
            "extends probe.GenericBridgeHost$Box<Integer>",
        ),
    ] {
        let (jar, orig_cls) = compile_dir_to_jar(&scratch, subdir, "8", file_name, source);
        let orig_stdout = run_java(&orig_cls, main_class);

        let engine = Engine::new();
        let mut budget = bulk_budget(&[]).unwrap();
        let snapshot = open_snapshot(jar);
        let out_dir = scratch.path().join(format!("{subdir}/tree"));
        let env =
            class_source_request(&snapshot, "probe/Host", EnvironmentPolicy::PlainJar).environment;
        let report = engine
            .export_source_tree(
                slice::from_ref(&snapshot),
                &SourceTreeRequest {
                    source_target: SourceTarget::JAVA_8,
                    environment: env,
                    copy_resources: false,
                    path_policy: SourceTreePathPolicy::DisambiguatePhysical,
                    workers: 1,
                    class_limits: Some(task_limits(&[]).unwrap()),
                    style: EmissionStyle::Ergonomic,
                },
                &out_dir,
                &mut budget,
            )
            .expect("export_source_tree");
        assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

        let mut java_files = Vec::new();
        let mut combined = String::new();
        let probe_out = out_dir.join("sources/probe");
        for entry in fs::read_dir(&probe_out).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) == Some("java") {
                combined.push_str(&fs::read_to_string(&path).unwrap());
                java_files.push(path);
            }
        }
        java_files.sort();
        assert!(
            combined.contains(expected_snippet),
            "expected `{expected_snippet}` in recovered {subdir} sources:\n{combined}"
        );
        if subdir == "calc" {
            assert!(
                !java_files
                    .iter()
                    .any(|p| p.to_string_lossy().contains("Op$")),
                "folded enum constant subclasses must not be written standalone: {java_files:?}"
            );
        }

        let recomp_cls = scratch.path().join(format!("{subdir}/recomp"));
        fs::create_dir_all(&recomp_cls).unwrap();
        let mut cmd = Command::new(java_tool("javac"));
        cmd.args(["--release", "8", "-d"]).arg(&recomp_cls);
        for file in &java_files {
            cmd.arg(file);
        }
        let cc2 = cmd.output().expect("javac recomp");
        assert!(
            cc2.status.success(),
            "javac recomp failed for {subdir}:\n{}\n--- sources ---\n{combined}",
            String::from_utf8_lossy(&cc2.stderr)
        );
        assert_eq!(run_java(&recomp_cls, main_class), orig_stdout);
    }

    // Positive PlainJar proof: when `ParamIntBox(Integer)` calls parameterized `ParamBox(T)` via
    // `super(value)` under `PlainJar` (no JDK headers), direct-superclass `<init>` proof preserves
    // `extends probe.ParamBox<java.lang.Integer>` and lowers `super(arg1);` with NO erasing
    // `(java.lang.Number)` cast, compiling cleanly against the real `ParamBox.class` and matching
    // both runtime output and `getGenericSuperclass()`.
    let super_src = scratch.path().join("gen-super-plain/src/probe");
    let super_orig_cls = scratch.path().join("gen-super-plain/orig");
    fs::create_dir_all(&super_src).unwrap();
    fs::create_dir_all(&super_orig_cls).unwrap();
    let box_java = super_src.join("ParamBox.java");
    let int_box_orig_java = super_src.join("ParamIntBox.java");
    let driver_orig_java = super_src.join("ParamBoxDriver.java");
    fs::write(&box_java, GENERIC_PARAM_BOX_SOURCE).unwrap();
    fs::write(&int_box_orig_java, GENERIC_PARAM_INT_BOX_SOURCE).unwrap();
    fs::write(&driver_orig_java, GENERIC_PARAM_DRIVER_SOURCE).unwrap();
    let cc_orig = Command::new(java_tool("javac"))
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&super_orig_cls)
        .arg(&box_java)
        .arg(&int_box_orig_java)
        .arg(&driver_orig_java)
        .output()
        .expect("javac orig ParamBox/ParamIntBox");
    assert!(
        cc_orig.status.success(),
        "{}",
        String::from_utf8_lossy(&cc_orig.stderr)
    );
    let super_orig_stdout = run_java(&super_orig_cls, "probe.ParamBoxDriver");
    assert!(
        super_orig_stdout.contains("sig=probe.ParamBox<java.lang.Integer>"),
        "unexpected orig stdout: {super_orig_stdout}"
    );
    let param_box_bytes = fs::read(super_orig_cls.join("probe/ParamBox.class")).unwrap();
    let param_int_box_bytes = fs::read(super_orig_cls.join("probe/ParamIntBox.class")).unwrap();
    let super_jar = store_jar(&[
        (b"probe/ParamBox.class", &param_box_bytes),
        (b"probe/ParamIntBox.class", &param_int_box_bytes),
    ]);
    let super_engine = Engine::new();
    let super_snapshot = open_snapshot(super_jar);
    let super_req = class_source_request(
        &super_snapshot,
        "probe/ParamIntBox",
        EnvironmentPolicy::PlainJar,
    );
    let OperationOutcome::Performed(super_report) = super_engine
        .class_source(
            slice::from_ref(&super_snapshot),
            &super_req,
            &mut task_budget(&[]).unwrap(),
        )
        .expect("class_source plain-jar ParamIntBox")
    else {
        panic!("expected performed plain-jar ParamIntBox");
    };
    assert!(
        super_report
            .text
            .contains("class ParamIntBox extends probe.ParamBox<java.lang.Integer> {")
            && super_report.text.contains("super(arg1);")
            && !super_report.text.contains("(java.lang.Number)"),
        "PlainJar ParamIntBox must preserve parameterized superclass and super(arg1) without erasing cast:\n{}",
        super_report.text
    );
    // Verify ArtifactSubject::dependencies on ParamIntBox.<init> tracks ParamBox.
    let init_method = super_report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"<init>")
        .expect("ParamIntBox.<init>");
    let ClassSourceOutcome::Recovered {
        report: init_report,
        ..
    } = &init_method.outcome
    else {
        panic!("expected recovered ParamIntBox.<init>");
    };
    let init_binding = init_report
        .artifact
        .binding()
        .expect("ParamIntBox.<init> binding");
    assert!(
        init_binding.dependencies().iter().any(|dep| {
            matches!(
                &dep.definition.location,
                PhysicalClassLocation::ArchiveEntry { entry }
                    if entry.raw_name.0 == b"probe/ParamBox.class"
            )
        }),
        "ParamIntBox.<init> artifact dependencies must track ParamBox: {:?}",
        init_binding.dependencies()
    );
    let super_recomp_src = scratch.path().join("gen-super-plain/recomp-src/probe");
    let super_recomp_cls = scratch.path().join("gen-super-plain/recomp-cls");
    fs::create_dir_all(&super_recomp_src).unwrap();
    fs::create_dir_all(super_recomp_cls.join("probe")).unwrap();
    fs::copy(
        super_orig_cls.join("probe/ParamBox.class"),
        super_recomp_cls.join("probe/ParamBox.class"),
    )
    .unwrap();
    let int_box_java = super_recomp_src.join("ParamIntBox.java");
    let driver_recomp_java = super_recomp_src.join("ParamBoxDriver.java");
    fs::write(&int_box_java, &super_report.text).unwrap();
    fs::write(&driver_recomp_java, GENERIC_PARAM_DRIVER_SOURCE).unwrap();
    let cc_super = Command::new(java_tool("javac"))
        .args(["--release", "8", "-cp"])
        .arg(&super_recomp_cls)
        .args(["-d"])
        .arg(&super_recomp_cls)
        .arg(&int_box_java)
        .arg(&driver_recomp_java)
        .output()
        .expect("javac recomp plain-jar ParamIntBox against real ParamBox.class");
    assert!(
        cc_super.status.success(),
        "PlainJar ParamIntBox failed to compile against real ParamBox.class:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&cc_super.stderr),
        super_report.text
    );
    assert_eq!(
        run_java(&super_recomp_cls, "probe.ParamBoxDriver"),
        super_orig_stdout
    );
}

#[test]
fn plain_jar_direct_super_init_nested_a5_metamorphic_and_negative_controls() {
    let scratch = ScratchDir::new("p1-direct-super-init-matrix");

    // 1. Nested static A5-style generic hierarchy + metamorphic renamed/reordered/multi-arg variant.
    let a5_source = r#"package probe;

public class A5ParamHost {
    public static class Box<T extends Number & Comparable<T>> {
        private final T value;

        public Box(T value) {
            this.value = value;
        }

        public T get() {
            return value;
        }
    }

    public static class IntBox extends Box<Integer> {
        public IntBox(Integer value) {
            super(value);
        }

        @Override
        public Integer get() {
            return super.get();
        }
    }

    public static void main(String[] args) {
        IntBox box = new IntBox(42);
        System.out.println("val=" + box.get()
            + ",sig=" + IntBox.class.getGenericSuperclass()
            + ",bounds=" + Box.class.getTypeParameters()[0].getBounds().length);
    }
}
"#;

    let meta_source = r#"package probe;

import java.util.Comparator;

public class MetaCarrierHost {
    public static class Carrier<Kind, Elem extends Number & Comparable<Elem>> {
        private final boolean flag;
        private final Comparator<Elem> order;
        private final String tag;
        private final Elem item;
        private final int scale;

        public Carrier(boolean flag, Comparator<Elem> order, String tag, Elem item, int scale) {
            this.flag = flag;
            this.order = order;
            this.tag = tag;
            this.item = item;
            this.scale = scale;
        }

        public String describe() {
            String orderState = "set";
            if (order == null) {
                orderState = "null";
            }
            return flag + ":" + orderState + ":" + tag + ":" + item + ":" + scale;
        }
    }

    public static class LongCarrier extends Carrier<String, Long> {
        private final int extra;

        public LongCarrier(Long payload, String label) {
            super(true, null, label, payload, 9);
            int shifted = 17;
            this.extra = shifted + 3;
        }

        public int extra() {
            return extra;
        }
    }

    public static void main(String[] args) {
        LongCarrier carrier = new LongCarrier(99L, "ok");
        System.out.println(carrier.describe()
            + "|extra=" + carrier.extra()
            + "|sig=" + LongCarrier.class.getGenericSuperclass());
    }
}
"#;

    for (subdir, file_name, main_class, source, expected_header, expected_super) in [
        (
            "a5-nested",
            "A5ParamHost.java",
            "probe.A5ParamHost",
            a5_source,
            "extends probe.A5ParamHost$Box<Integer>",
            "super(arg1);",
        ),
        (
            "meta-multi",
            "MetaCarrierHost.java",
            "probe.MetaCarrierHost",
            meta_source,
            "extends probe.MetaCarrierHost$Carrier<String, Long>",
            "super(true, null, arg2, arg1, 9);",
        ),
    ] {
        let (jar, orig_cls) = compile_dir_to_jar(&scratch, subdir, "8", file_name, source);
        let orig_stdout = run_java(&orig_cls, main_class);

        let engine = Engine::new();
        let mut budget = bulk_budget(&[]).unwrap();
        let snapshot = open_snapshot(jar);
        let out_dir = scratch.path().join(format!("{subdir}/tree"));
        let env =
            class_source_request(&snapshot, "probe/Host", EnvironmentPolicy::PlainJar).environment;
        let report = engine
            .export_source_tree(
                slice::from_ref(&snapshot),
                &SourceTreeRequest {
                    source_target: SourceTarget::JAVA_8,
                    environment: env,
                    copy_resources: false,
                    path_policy: SourceTreePathPolicy::DisambiguatePhysical,
                    workers: 1,
                    class_limits: Some(task_limits(&[]).unwrap()),
                    style: EmissionStyle::Ergonomic,
                },
                &out_dir,
                &mut budget,
            )
            .expect("export_source_tree");
        assert!(matches!(report.execution, ExecutionReport::Complete { .. }));

        let mut java_files = Vec::new();
        let mut combined = String::new();
        let probe_out = out_dir.join("sources/probe");
        for entry in fs::read_dir(&probe_out).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) == Some("java") {
                combined.push_str(&fs::read_to_string(&path).unwrap());
                java_files.push(path);
            }
        }
        java_files.sort();
        assert!(
            combined.contains(expected_header)
                && combined.contains(expected_super)
                && !combined.contains("(Number)")
                && !combined.contains("(java.lang.Number)"),
            "PlainJar {subdir} must preserve `{expected_header}` + `{expected_super}` without erasing Number cast:\n{combined}"
        );

        let recomp_cls = scratch.path().join(format!("{subdir}/recomp"));
        fs::create_dir_all(&recomp_cls).unwrap();
        let mut cmd = Command::new(java_tool("javac"));
        cmd.args(["--release", "8", "-d"]).arg(&recomp_cls);
        for file in &java_files {
            cmd.arg(file);
        }
        let cc2 = cmd.output().expect("javac recomp");
        assert!(
            cc2.status.success(),
            "javac recomp failed for {subdir}:\n{}\n--- sources ---\n{combined}",
            String::from_utf8_lossy(&cc2.stderr)
        );
        assert_eq!(run_java(&recomp_cls, main_class), orig_stdout);
    }

    // Also compile a top-level multi-arg metamorphic child directly against its real original
    // parent `.class` (preserving the parent's generic constructor `Signature` in bytecode).
    let top_meta_src = scratch.path().join("top-meta/src/probe");
    let top_meta_orig_cls = scratch.path().join("top-meta/orig");
    fs::create_dir_all(&top_meta_src).unwrap();
    fs::create_dir_all(&top_meta_orig_cls).unwrap();
    let top_parent_src = r#"package probe;
import java.util.Comparator;
public class TopCarrier<Kind, Elem extends Number & Comparable<Elem>> {
    private final boolean flag;
    private final Comparator<Elem> order;
    private final String tag;
    private final Elem item;
    private final int scale;

    public TopCarrier(boolean flag, Comparator<Elem> order, String tag, Elem item, int scale) {
        this.flag = flag;
        this.order = order;
        this.tag = tag;
        this.item = item;
        this.scale = scale;
    }

    public String describe() {
        return flag + ":" + (order == null) + ":" + tag + ":" + item + ":" + scale;
    }
}
"#;
    let top_child_src = r#"package probe;
public class TopLongCarrier extends TopCarrier<String, Long> {
    private final int extra;
    public TopLongCarrier(Long payload, String label) {
        super(true, null, label, payload, 9);
        int shifted = 17;
        this.extra = shifted + 3;
    }
    public int extra() { return extra; }
}
"#;
    let top_driver_src = r#"package probe;
public class TopMetaDriver {
    public static void main(String[] args) {
        TopLongCarrier c = new TopLongCarrier(99L, "ok");
        System.out.println(c.describe()
            + "|extra=" + c.extra()
            + "|sig=" + TopLongCarrier.class.getGenericSuperclass());
    }
}
"#;
    fs::write(top_meta_src.join("TopCarrier.java"), top_parent_src).unwrap();
    fs::write(top_meta_src.join("TopLongCarrier.java"), top_child_src).unwrap();
    fs::write(top_meta_src.join("TopMetaDriver.java"), top_driver_src).unwrap();
    let cc_top = Command::new(java_tool("javac"))
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&top_meta_orig_cls)
        .arg(top_meta_src.join("TopCarrier.java"))
        .arg(top_meta_src.join("TopLongCarrier.java"))
        .arg(top_meta_src.join("TopMetaDriver.java"))
        .output()
        .expect("javac orig top-meta");
    assert!(
        cc_top.status.success(),
        "{}",
        String::from_utf8_lossy(&cc_top.stderr)
    );
    let top_orig_stdout = run_java(&top_meta_orig_cls, "probe.TopMetaDriver");
    let top_entries = collect_class_entries(&top_meta_orig_cls, "");
    let top_entry_refs: Vec<(&[u8], &[u8])> = top_entries
        .iter()
        .map(|(k, v)| (k.as_bytes(), v.as_slice()))
        .collect();
    let top_snap = open_snapshot(store_jar(&top_entry_refs));
    let top_engine = Engine::new();
    let top_req = class_source_request(
        &top_snap,
        "probe/TopLongCarrier",
        EnvironmentPolicy::PlainJar,
    );
    let OperationOutcome::Performed(top_rep) = top_engine
        .class_source(
            slice::from_ref(&top_snap),
            &top_req,
            &mut task_budget(&[]).unwrap(),
        )
        .expect("class_source TopLongCarrier")
    else {
        panic!("expected performed TopLongCarrier");
    };
    assert!(
        top_rep
            .text
            .contains("extends probe.TopCarrier<java.lang.String, java.lang.Long>")
            && top_rep.text.contains("super(true, null, arg2, arg1, 9);")
            && !top_rep.text.contains("(java.lang.Number)"),
        "PlainJar TopLongCarrier must preserve multi-arg parameterized super:\n{}",
        top_rep.text
    );
    let top_recomp_src = scratch.path().join("top-meta/recomp-src/probe");
    let top_recomp_cls = scratch.path().join("top-meta/recomp-cls");
    fs::create_dir_all(&top_recomp_src).unwrap();
    fs::create_dir_all(top_recomp_cls.join("probe")).unwrap();
    fs::copy(
        top_meta_orig_cls.join("probe/TopCarrier.class"),
        top_recomp_cls.join("probe/TopCarrier.class"),
    )
    .unwrap();
    fs::write(top_recomp_src.join("TopLongCarrier.java"), &top_rep.text).unwrap();
    fs::write(top_recomp_src.join("TopMetaDriver.java"), top_driver_src).unwrap();
    let cc_top_recomp = Command::new(java_tool("javac"))
        .args(["--release", "8", "-cp"])
        .arg(&top_recomp_cls)
        .args(["-d"])
        .arg(&top_recomp_cls)
        .arg(top_recomp_src.join("TopLongCarrier.java"))
        .arg(top_recomp_src.join("TopMetaDriver.java"))
        .output()
        .expect("javac recomp TopLongCarrier against real TopCarrier.class");
    assert!(
        cc_top_recomp.status.success(),
        "TopLongCarrier recomp failed against real TopCarrier.class:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&cc_top_recomp.stderr),
        top_rep.text
    );
    assert_eq!(
        run_java(&top_recomp_cls, "probe.TopMetaDriver"),
        top_orig_stdout
    );

    // 2. Concrete array formal (`T[]` -> `String[]`) positive PlainJar test.
    let arr_src = scratch.path().join("arr-exact/src/probe");
    let arr_orig_cls = scratch.path().join("arr-exact/orig");
    fs::create_dir_all(&arr_src).unwrap();
    fs::create_dir_all(&arr_orig_cls).unwrap();
    let arr_base_src = r#"package probe;
public class ArrayCarrier<T> {
    private final T[] items;
    public ArrayCarrier(T[] items) { this.items = items; }
    public int count() { return items.length; }
}
"#;
    let arr_sub_src = r#"package probe;
public class StringArrayCarrier extends ArrayCarrier<String> {
    public StringArrayCarrier(String[] items) { super(items); }
}
"#;
    let arr_driver_src = r#"package probe;
public class ArrayDriver {
    public static void main(String[] args) {
        StringArrayCarrier c = new StringArrayCarrier(new String[] { "a", "b" });
        System.out.println(c.count() + "|" + StringArrayCarrier.class.getGenericSuperclass());
    }
}
"#;
    fs::write(arr_src.join("ArrayCarrier.java"), arr_base_src).unwrap();
    fs::write(arr_src.join("StringArrayCarrier.java"), arr_sub_src).unwrap();
    fs::write(arr_src.join("ArrayDriver.java"), arr_driver_src).unwrap();
    let cc_arr = Command::new(java_tool("javac"))
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&arr_orig_cls)
        .arg(arr_src.join("ArrayCarrier.java"))
        .arg(arr_src.join("StringArrayCarrier.java"))
        .arg(arr_src.join("ArrayDriver.java"))
        .output()
        .expect("javac orig array carrier");
    assert!(
        cc_arr.status.success(),
        "{}",
        String::from_utf8_lossy(&cc_arr.stderr)
    );
    let arr_orig_stdout = run_java(&arr_orig_cls, "probe.ArrayDriver");
    let arr_entries = collect_class_entries(&arr_orig_cls, "");
    let arr_entry_refs: Vec<(&[u8], &[u8])> = arr_entries
        .iter()
        .map(|(k, v)| (k.as_bytes(), v.as_slice()))
        .collect();
    let arr_snap = open_snapshot(store_jar(&arr_entry_refs));
    let arr_engine = Engine::new();
    let arr_req = class_source_request(
        &arr_snap,
        "probe/StringArrayCarrier",
        EnvironmentPolicy::PlainJar,
    );
    let OperationOutcome::Performed(arr_rep) = arr_engine
        .class_source(
            slice::from_ref(&arr_snap),
            &arr_req,
            &mut task_budget(&[]).unwrap(),
        )
        .expect("class_source StringArrayCarrier")
    else {
        panic!("expected performed StringArrayCarrier");
    };
    assert!(
        arr_rep
            .text
            .contains("extends probe.ArrayCarrier<java.lang.String>")
            && arr_rep.text.contains("super(arg1);")
            && !arr_rep.text.contains("(java.lang.Object[])"),
        "PlainJar StringArrayCarrier must preserve ArrayCarrier<String> and super(arg1) without erasing Object[] cast:\n{}",
        arr_rep.text
    );
    let arr_recomp_src = scratch.path().join("arr-exact/recomp-src/probe");
    let arr_recomp_cls = scratch.path().join("arr-exact/recomp-cls");
    fs::create_dir_all(&arr_recomp_src).unwrap();
    fs::create_dir_all(arr_recomp_cls.join("probe")).unwrap();
    fs::copy(
        arr_orig_cls.join("probe/ArrayCarrier.class"),
        arr_recomp_cls.join("probe/ArrayCarrier.class"),
    )
    .unwrap();
    fs::write(
        arr_recomp_src.join("StringArrayCarrier.java"),
        &arr_rep.text,
    )
    .unwrap();
    fs::write(arr_recomp_src.join("ArrayDriver.java"), arr_driver_src).unwrap();
    let cc_arr_recomp = Command::new(java_tool("javac"))
        .args(["--release", "8", "-cp"])
        .arg(&arr_recomp_cls)
        .args(["-d"])
        .arg(&arr_recomp_cls)
        .arg(arr_recomp_src.join("StringArrayCarrier.java"))
        .arg(arr_recomp_src.join("ArrayDriver.java"))
        .output()
        .expect("javac recomp StringArrayCarrier");
    assert!(
        cc_arr_recomp.status.success(),
        "StringArrayCarrier recomp failed:\n{}\n--- source ---\n{}",
        String::from_utf8_lossy(&cc_arr_recomp.stderr),
        arr_rep.text
    );
    assert_eq!(
        run_java(&arr_recomp_cls, "probe.ArrayDriver"),
        arr_orig_stdout
    );

    // 3. Explicit negative PlainJar rollback controls:
    //    (a1) Parent has two arity-1 constructors (public overload ambiguity),
    //    (a2) Parent has a private same-arity constructor (closed inventory across ALL visibilities),
    //    (b1) Parent has a public varargs constructor,
    //    (b2) Parent has a private varargs constructor (ALL visibilities),
    //    (c1) Child passes non-null subtype-widened arg (Integer -> Number formal),
    //    (c2) Child passes non-null parameterized formal arg (List<Integer> -> List<T> formal),
    //    (c3) Parent is a non-static inner generic class (synthetic outer `this$0`).
    let neg_src = scratch.path().join("neg/src/probe");
    let neg_orig_cls = scratch.path().join("neg/orig");
    fs::create_dir_all(&neg_src).unwrap();
    fs::create_dir_all(&neg_orig_cls).unwrap();

    let neg_sources: &[(&str, &str)] = &[
        (
            "OverloadedBox.java",
            r#"package probe;
public class OverloadedBox<T extends Number> {
    private final String kind;
    public OverloadedBox(T value) { this.kind = "t:" + value; }
    public OverloadedBox(Object raw) { this.kind = "o:" + raw; }
    public String kind() { return kind; }
}
"#,
        ),
        (
            "OverloadedSub.java",
            r#"package probe;
public class OverloadedSub extends OverloadedBox<Integer> {
    public OverloadedSub(Integer value) { super(value); }
}
"#,
        ),
        (
            "PrivateArityBox.java",
            r#"package probe;
public class PrivateArityBox<T extends Number> {
    private final String kind;
    public PrivateArityBox(T value) { this.kind = "pub:" + value; }
    private PrivateArityBox(int unused) { this.kind = "priv:" + unused; }
    public String kind() { return kind; }
}
"#,
        ),
        (
            "PrivateAritySub.java",
            r#"package probe;
public class PrivateAritySub extends PrivateArityBox<Integer> {
    public PrivateAritySub(Integer value) { super(value); }
}
"#,
        ),
        (
            "VarargsBox.java",
            r#"package probe;
public class VarargsBox<T extends Number> {
    private final String kind;
    public VarargsBox(T value) { this.kind = "single:" + value; }
    @SafeVarargs
    public VarargsBox(T... values) { this.kind = "var:" + values.length; }
    public String kind() { return kind; }
}
"#,
        ),
        (
            "VarargsSub.java",
            r#"package probe;
public class VarargsSub extends VarargsBox<Integer> {
    public VarargsSub(Integer value) { super(value); }
}
"#,
        ),
        (
            "PrivateVarargsBox.java",
            r#"package probe;
public class PrivateVarargsBox<T extends Number> {
    private final String kind;
    public PrivateVarargsBox(T value) { this.kind = "pv:" + value; }
    private PrivateVarargsBox(String tag, T... more) { this.kind = tag + more.length; }
    public String kind() { return kind; }
}
"#,
        ),
        (
            "PrivateVarargsSub.java",
            r#"package probe;
public class PrivateVarargsSub extends PrivateVarargsBox<Integer> {
    public PrivateVarargsSub(Integer value) { super(value); }
}
"#,
        ),
        (
            "WideBox.java",
            r#"package probe;
public class WideBox<T> {
    private final T value;
    public WideBox(T value) { this.value = value; }
    public T value() { return value; }
}
"#,
        ),
        (
            "WidenedArgSub.java",
            r#"package probe;
public class WidenedArgSub extends WideBox<Number> {
    public WidenedArgSub(Integer value) { super(value); }
}
"#,
        ),
        (
            "ListBox.java",
            r#"package probe;
import java.util.List;
public class ListBox<T> {
    private final int size;
    public ListBox(List<T> items) { this.size = items.size(); }
    public int size() { return size; }
}
"#,
        ),
        (
            "ListArgSub.java",
            r#"package probe;
import java.util.List;
public class ListArgSub extends ListBox<Integer> {
    public ListArgSub(List<Integer> items) { super(items); }
}
"#,
        ),
        (
            "InnerHost.java",
            r#"package probe;
public class InnerHost {
    public class InnerBox<T extends Number> {
        private final T v;
        public InnerBox(T v) { this.v = v; }
        public T get() { return v; }
    }
    public class InnerIntSub extends InnerBox<Integer> {
        public InnerIntSub(Integer v) { super(v); }
    }
}
"#,
        ),
        (
            "NegDriver.java",
            r#"package probe;
import java.util.Collections;
public class NegDriver {
    public static void main(String[] args) {
        OverloadedSub a = new OverloadedSub(7);
        PrivateAritySub a2 = new PrivateAritySub(12);
        VarargsSub b = new VarargsSub(8);
        PrivateVarargsSub b2 = new PrivateVarargsSub(13);
        WidenedArgSub c = new WidenedArgSub(9);
        ListArgSub d = new ListArgSub(Collections.singletonList(10));
        InnerHost host = new InnerHost();
        InnerHost.InnerIntSub e = host.new InnerIntSub(11);
        System.out.println(a.kind() + "|" + a2.kind() + "|" + b.kind() + "|" + b2.kind() + "|" + c.value() + "|" + d.size() + "|" + e.get());
    }
}
"#,
        ),
    ];

    let mut neg_paths = Vec::new();
    for (file, src) in neg_sources {
        let p = neg_src.join(file);
        fs::write(&p, src).unwrap();
        neg_paths.push(p);
    }
    let cc_neg = Command::new(java_tool("javac"))
        .args(["--release", "8", "-g:none", "-d"])
        .arg(&neg_orig_cls)
        .args(&neg_paths)
        .output()
        .expect("javac orig neg controls");
    assert!(
        cc_neg.status.success(),
        "{}",
        String::from_utf8_lossy(&cc_neg.stderr)
    );
    let neg_orig_stdout = run_java(&neg_orig_cls, "probe.NegDriver");

    let neg_entries = collect_class_entries(&neg_orig_cls, "");
    let neg_entry_refs: Vec<(&[u8], &[u8])> = neg_entries
        .iter()
        .map(|(k, v)| (k.as_bytes(), v.as_slice()))
        .collect();
    let neg_jar = store_jar(&neg_entry_refs);
    let neg_engine = Engine::new();
    let neg_snapshot = open_snapshot(neg_jar);

    let neg_recomp_src = scratch.path().join("neg/recomp-src/probe");
    let neg_recomp_cls = scratch.path().join("neg/recomp-cls");
    fs::create_dir_all(&neg_recomp_src).unwrap();
    fs::create_dir_all(neg_recomp_cls.join("probe")).unwrap();
    for parent in [
        "OverloadedBox",
        "PrivateArityBox",
        "VarargsBox",
        "PrivateVarargsBox",
        "WideBox",
        "ListBox",
        "InnerHost",
        "InnerHost$InnerBox",
        "InnerHost$InnerIntSub",
    ] {
        fs::copy(
            neg_orig_cls.join(format!("probe/{parent}.class")),
            neg_recomp_cls.join(format!("probe/{parent}.class")),
        )
        .unwrap();
    }

    for (child, parent) in [
        ("OverloadedSub", "OverloadedBox"),
        ("PrivateAritySub", "PrivateArityBox"),
        ("VarargsSub", "VarargsBox"),
        ("PrivateVarargsSub", "PrivateVarargsBox"),
        ("WidenedArgSub", "WideBox"),
        ("ListArgSub", "ListBox"),
    ] {
        let req = class_source_request(
            &neg_snapshot,
            &format!("probe/{child}"),
            EnvironmentPolicy::PlainJar,
        );
        let OperationOutcome::Performed(rep) = neg_engine
            .class_source(
                slice::from_ref(&neg_snapshot),
                &req,
                &mut task_budget(&[]).unwrap(),
            )
            .expect("neg class_source")
        else {
            panic!("expected performed neg {child}");
        };
        assert!(
            rep.text
                .contains(&format!("class {child} extends probe.{parent} {{"))
                && !rep.text.contains(&format!("extends probe.{parent}<")),
            "PlainJar negative control {child} must roll back cleanly to raw {parent}:\n{}",
            rep.text
        );
        fs::write(neg_recomp_src.join(format!("{child}.java")), &rep.text).unwrap();
    }

    // Non-static inner parent control: InnerHost$InnerIntSub must NOT prove direct-super init
    // over non-static inner InnerHost$InnerBox.
    let inner_req = class_source_request(
        &neg_snapshot,
        "probe/InnerHost$InnerIntSub",
        EnvironmentPolicy::PlainJar,
    );
    let OperationOutcome::Performed(inner_rep) = neg_engine
        .class_source(
            slice::from_ref(&neg_snapshot),
            &inner_req,
            &mut task_budget(&[]).unwrap(),
        )
        .expect("neg class_source InnerHost$InnerIntSub")
    else {
        panic!("expected performed InnerHost$InnerIntSub");
    };
    assert!(
        !inner_rep.text.contains("extends probe.InnerHost$InnerBox<"),
        "PlainJar non-static inner parent InnerHost$InnerIntSub must not emit parameterized super:\n{}",
        inner_rep.text
    );

    fs::write(
        neg_recomp_src.join("NegDriver.java"),
        neg_sources.last().unwrap().1,
    )
    .unwrap();
    let cc_neg_recomp = Command::new(java_tool("javac"))
        .args(["--release", "8", "-cp"])
        .arg(&neg_recomp_cls)
        .args(["-d"])
        .arg(&neg_recomp_cls)
        .arg(neg_recomp_src.join("OverloadedSub.java"))
        .arg(neg_recomp_src.join("PrivateAritySub.java"))
        .arg(neg_recomp_src.join("VarargsSub.java"))
        .arg(neg_recomp_src.join("PrivateVarargsSub.java"))
        .arg(neg_recomp_src.join("WidenedArgSub.java"))
        .arg(neg_recomp_src.join("ListArgSub.java"))
        .arg(neg_recomp_src.join("NegDriver.java"))
        .output()
        .expect("javac recomp neg controls");
    assert!(
        cc_neg_recomp.status.success(),
        "PlainJar rolled-back negative controls failed to compile:\n{}",
        String::from_utf8_lossy(&cc_neg_recomp.stderr)
    );
    assert_eq!(
        run_java(&neg_recomp_cls, "probe.NegDriver"),
        neg_orig_stdout
    );
}

fn collect_class_entries(dir: &std::path::Path, prefix: &str) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), prefix.to_owned())];
    while let Some((cur, rel)) = stack.pop() {
        for entry in fs::read_dir(&cur).expect("read class dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let next_rel = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if path.is_dir() {
                stack.push((path, next_rel));
            } else if path.extension().and_then(|e| e.to_str()) == Some("class") {
                out.push((next_rel, fs::read(&path).expect("read class bytes")));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Replace an exact `CONSTANT_Utf8` entry in a compiled `.class` file, updating its 2-byte length.
fn patch_class_utf8(class_bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let cp_count = u16::from_be_bytes([class_bytes[8], class_bytes[9]]);
    let mut out = Vec::with_capacity(class_bytes.len() + to.len());
    out.extend_from_slice(&class_bytes[..10]);
    let mut pos = 10usize;
    let mut index = 1u16;
    let mut replaced = 0usize;
    while index < cp_count {
        let tag = class_bytes[pos];
        out.push(tag);
        pos += 1;
        match tag {
            1 => {
                let len = u16::from_be_bytes([class_bytes[pos], class_bytes[pos + 1]]) as usize;
                pos += 2;
                let value = &class_bytes[pos..pos + len];
                pos += len;
                if value == from {
                    out.extend_from_slice(&(u16::try_from(to.len()).unwrap()).to_be_bytes());
                    out.extend_from_slice(to);
                    replaced += 1;
                } else {
                    out.extend_from_slice(&(len as u16).to_be_bytes());
                    out.extend_from_slice(value);
                }
            }
            7 | 8 | 16 | 19 | 20 => {
                out.extend_from_slice(&class_bytes[pos..pos + 2]);
                pos += 2;
            }
            15 => {
                out.extend_from_slice(&class_bytes[pos..pos + 3]);
                pos += 3;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => {
                out.extend_from_slice(&class_bytes[pos..pos + 4]);
                pos += 4;
            }
            5 | 6 => {
                out.extend_from_slice(&class_bytes[pos..pos + 8]);
                pos += 8;
                index += 1;
            }
            other => panic!("unexpected CP tag {other} at offset {}", pos - 1),
        }
        index += 1;
    }
    assert!(
        replaced > 0,
        "expected CONSTANT_Utf8 `{}` to occur at least once",
        String::from_utf8_lossy(from)
    );
    out.extend_from_slice(&class_bytes[pos..]);
    out
}

/// Retarget a `CONSTANT_Methodref` or `CONSTANT_Fieldref` matching `(old_owner, name, desc)` to
/// `new_owner` by appending a fresh `CONSTANT_Utf8` + `CONSTANT_Class` pair to the constant pool.
fn retarget_member_ref_owner(
    class_bytes: &[u8],
    expected_tag: u8,
    old_owner: &[u8],
    member_name: &[u8],
    member_desc: &[u8],
    new_owner: &[u8],
) -> Vec<u8> {
    let cp_count = u16::from_be_bytes([class_bytes[8], class_bytes[9]]);
    let mut entries: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut utfs: std::collections::HashMap<u16, Vec<u8>> = std::collections::HashMap::new();
    let mut classes: std::collections::HashMap<u16, u16> = std::collections::HashMap::new();
    let mut nats: std::collections::HashMap<u16, (u16, u16)> = std::collections::HashMap::new();
    let mut pos = 10usize;
    let mut index = 1u16;
    while index < cp_count {
        let tag = class_bytes[pos];
        pos += 1;
        let payload = match tag {
            1 => {
                let len = u16::from_be_bytes([class_bytes[pos], class_bytes[pos + 1]]) as usize;
                let end = pos + 2 + len;
                utfs.insert(index, class_bytes[pos + 2..end].to_vec());
                let slice = class_bytes[pos..end].to_vec();
                pos = end;
                slice
            }
            7 => {
                let name_idx = u16::from_be_bytes([class_bytes[pos], class_bytes[pos + 1]]);
                classes.insert(index, name_idx);
                let slice = class_bytes[pos..pos + 2].to_vec();
                pos += 2;
                slice
            }
            8 | 16 | 19 | 20 => {
                let slice = class_bytes[pos..pos + 2].to_vec();
                pos += 2;
                slice
            }
            15 => {
                let slice = class_bytes[pos..pos + 3].to_vec();
                pos += 3;
                slice
            }
            12 => {
                let n = u16::from_be_bytes([class_bytes[pos], class_bytes[pos + 1]]);
                let d = u16::from_be_bytes([class_bytes[pos + 2], class_bytes[pos + 3]]);
                nats.insert(index, (n, d));
                let slice = class_bytes[pos..pos + 4].to_vec();
                pos += 4;
                slice
            }
            3 | 4 | 9 | 10 | 11 | 17 | 18 => {
                let slice = class_bytes[pos..pos + 4].to_vec();
                pos += 4;
                slice
            }
            5 | 6 => {
                let slice = class_bytes[pos..pos + 8].to_vec();
                pos += 8;
                entries.push((tag, slice));
                entries.push((0, Vec::new()));
                index += 2;
                continue;
            }
            other => panic!("unexpected CP tag {other}"),
        };
        entries.push((tag, payload));
        index += 1;
    }

    let new_utf_idx = cp_count;
    let new_cls_idx = cp_count + 1;
    let mut new_utf_payload = Vec::with_capacity(2 + new_owner.len());
    new_utf_payload.extend_from_slice(&(u16::try_from(new_owner.len()).unwrap()).to_be_bytes());
    new_utf_payload.extend_from_slice(new_owner);
    entries.push((1, new_utf_payload));
    entries.push((7, new_cls_idx.to_be_bytes().to_vec()));
    // Fix the newly appended Class entry to point at `new_utf_idx`.
    entries.last_mut().unwrap().1 = new_utf_idx.to_be_bytes().to_vec();

    let mut retargeted = 0usize;
    for (tag, payload) in &mut entries {
        if *tag == expected_tag {
            let cls_idx = u16::from_be_bytes([payload[0], payload[1]]);
            let nat_idx = u16::from_be_bytes([payload[2], payload[3]]);
            let owner_ok = classes
                .get(&cls_idx)
                .and_then(|u| utfs.get(u))
                .is_some_and(|o| o.as_slice() == old_owner);
            let nat_ok = nats.get(&nat_idx).is_some_and(|(n, d)| {
                utfs.get(n).is_some_and(|b| b.as_slice() == member_name)
                    && utfs.get(d).is_some_and(|b| b.as_slice() == member_desc)
            });
            if owner_ok && nat_ok {
                payload[0..2].copy_from_slice(&new_cls_idx.to_be_bytes());
                retargeted += 1;
            }
        }
    }
    assert!(
        retargeted > 0,
        "expected member ref ({}, {}, {}) with tag {expected_tag}",
        String::from_utf8_lossy(old_owner),
        String::from_utf8_lossy(member_name),
        String::from_utf8_lossy(member_desc)
    );

    let mut out = Vec::with_capacity(class_bytes.len() + new_owner.len() + 16);
    out.extend_from_slice(&class_bytes[..8]);
    out.extend_from_slice(&(cp_count + 2).to_be_bytes());
    for (tag, payload) in entries {
        if tag == 0 {
            continue;
        }
        out.push(tag);
        out.extend_from_slice(&payload);
    }
    out.extend_from_slice(&class_bytes[pos..]);
    out
}

#[test]
fn enum_constant_bodies_calling_inherited_static_helpers_fold_and_recompile() {
    let scratch = ScratchDir::new("p1-enum-inherited-static-helpers");

    // Variant 1: Gson `FieldNamingPolicy`-shaped 7-constant enum implementing a single-method
    // interface and invoking package-private, protected, and public static helpers on the parent.
    let policy_iface = r#"package policy;
import java.lang.reflect.Field;
public interface NamingStrategy {
    String translateName(Field f);
}
"#;
    let policy_enum = r#"package policy;
import java.lang.reflect.Field;
import java.util.Locale;

public enum NamingPolicy implements NamingStrategy {
    IDENTITY {
        @Override
        public String translateName(Field f) {
            return f.getName();
        }
    },
    UPPER_CAMEL_CASE {
        @Override
        public String translateName(Field f) {
            return upperCaseFirstLetter(f.getName());
        }
    },
    UPPER_CAMEL_CASE_WITH_SPACES {
        @Override
        public String translateName(Field f) {
            return upperCaseFirstLetter(separateCamelCase(f.getName(), ' '));
        }
    },
    UPPER_CASE_WITH_UNDERSCORES {
        @Override
        public String translateName(Field f) {
            return separateCamelCase(f.getName(), '_').toUpperCase(Locale.ENGLISH);
        }
    },
    LOWER_CASE_WITH_UNDERSCORES {
        @Override
        public String translateName(Field f) {
            return separateCamelCase(f.getName(), '_').toLowerCase(Locale.ENGLISH);
        }
    },
    LOWER_CASE_WITH_DASHES {
        @Override
        public String translateName(Field f) {
            return separateCamelCase(f.getName(), '-').toLowerCase(Locale.ENGLISH);
        }
    },
    LOWER_CASE_WITH_DOTS {
        @Override
        public String translateName(Field f) {
            return tagPrefix(separateCamelCase(f.getName(), '.').toLowerCase(Locale.ENGLISH));
        }
    };

    static String separateCamelCase(String name, char separator) {
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < name.length(); i++) {
            char c = name.charAt(i);
            if (Character.isUpperCase(c) && out.length() != 0) {
                out.append(separator);
            }
            out.append(c);
        }
        return out.toString();
    }

    protected static String upperCaseFirstLetter(String s) {
        if (s.isEmpty()) {
            return s;
        }
        return Character.toUpperCase(s.charAt(0)) + s.substring(1);
    }

    public static String tagPrefix(String s) {
        return "dot:" + s;
    }
}
"#;
    let policy_driver = r#"package policy;
import java.lang.reflect.Field;
public class Driver {
    public String camelCaseField;
    public static void main(String[] args) throws Exception {
        Field f = Driver.class.getField("camelCaseField");
        StringBuilder sb = new StringBuilder();
        sb.append(NamingPolicy.class.isEnum()).append('|')
          .append(NamingPolicy.class.getEnumConstants().length).append('|');
        for (NamingPolicy p : NamingPolicy.values()) {
            sb.append(p.name()).append('=').append(p.translateName(f)).append(';');
        }
        System.out.println(sb);
    }
}
"#;

    // Variant 2: Metamorphic rename + constant reorder + helper rename.
    let meta_iface = r#"package altpkg;
import java.lang.reflect.Field;
public interface LabelMapper {
    String mapField(Field f);
}
"#;
    let meta_enum = r#"package altpkg;
import java.lang.reflect.Field;
import java.util.Locale;

public enum TokenRule implements LabelMapper {
    DOT_RULE {
        @Override
        public String mapField(Field f) {
            return markTag(splitWords(f.getName(), '.').toLowerCase(Locale.ENGLISH));
        }
    },
    DASH_RULE {
        @Override
        public String mapField(Field f) {
            return splitWords(f.getName(), '-').toLowerCase(Locale.ENGLISH);
        }
    },
    RAW_RULE {
        @Override
        public String mapField(Field f) {
            return f.getName();
        }
    },
    TITLE_SPACE_RULE {
        @Override
        public String mapField(Field f) {
            return capLead(splitWords(f.getName(), ' '));
        }
    },
    SCREAM_RULE {
        @Override
        public String mapField(Field f) {
            return splitWords(f.getName(), '_').toUpperCase(Locale.ENGLISH);
        }
    },
    TITLE_RULE {
        @Override
        public String mapField(Field f) {
            return capLead(f.getName());
        }
    },
    SNAKE_RULE {
        @Override
        public String mapField(Field f) {
            return splitWords(f.getName(), '_').toLowerCase(Locale.ENGLISH);
        }
    };

    static String splitWords(String text, char sep) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < text.length(); i++) {
            char ch = text.charAt(i);
            if (Character.isUpperCase(ch) && sb.length() != 0) {
                sb.append(sep);
            }
            sb.append(ch);
        }
        return sb.toString();
    }

    protected static String capLead(String s) {
        if (s.isEmpty()) {
            return s;
        }
        return Character.toUpperCase(s.charAt(0)) + s.substring(1);
    }

    public static String markTag(String s) {
        return "v2:" + s;
    }
}
"#;
    let meta_driver = r#"package altpkg;
import java.lang.reflect.Field;
public class Runner {
    public String alphaBetaGamma;
    public static void main(String[] args) throws Exception {
        Field f = Runner.class.getField("alphaBetaGamma");
        StringBuilder sb = new StringBuilder();
        sb.append(TokenRule.class.isEnum()).append('|')
          .append(TokenRule.class.getEnumConstants().length).append('|');
        for (TokenRule r : TokenRule.values()) {
            sb.append(r.name()).append('=').append(r.mapField(f)).append(';');
        }
        System.out.println(sb);
    }
}
"#;

    for (
        tag,
        pkg,
        enum_name,
        iface_file,
        iface_src,
        enum_file,
        enum_src,
        driver_file,
        driver_src,
        driver_main,
    ) in [
        (
            "orig",
            "policy",
            "NamingPolicy",
            "policy/NamingStrategy.java",
            policy_iface,
            "policy/NamingPolicy.java",
            policy_enum,
            "policy/Driver.java",
            policy_driver,
            "policy.Driver",
        ),
        (
            "metamorphic",
            "altpkg",
            "TokenRule",
            "altpkg/LabelMapper.java",
            meta_iface,
            "altpkg/TokenRule.java",
            meta_enum,
            "altpkg/Runner.java",
            meta_driver,
            "altpkg.Runner",
        ),
    ] {
        let orig_dir = scratch.path().join(format!("{tag}/orig"));
        fs::create_dir_all(&orig_dir).unwrap();
        common::compile_java8(
            &orig_dir,
            &[
                (iface_file, iface_src),
                (enum_file, enum_src),
                (driver_file, driver_src),
            ],
            false,
        );
        let orig_stdout = run_java(&orig_dir, driver_main);

        let entries = collect_class_entries(&orig_dir, "");
        let jar_entries: Vec<(&[u8], &[u8])> = entries
            .iter()
            .filter(|(k, _)| !k.ends_with("Driver.class") && !k.ends_with("Runner.class"))
            .map(|(k, v)| (k.as_bytes(), v.as_slice()))
            .collect();
        assert_eq!(
            jar_entries.len(),
            9,
            "{tag}: expected interface + enum + 7 subclasses"
        );
        let jar = store_jar(&jar_entries);

        let engine = Engine::new();
        let snapshot = open_snapshot(jar);
        let internal_enum = format!("{pkg}/{enum_name}");

        // 1. Direct `Engine::class_source` proves and folds all 7 constant bodies with no `$N` leak.
        let mut cs_budget = task_budget(&[]).unwrap();
        let cs_report = common::recover_class_source(
            &snapshot,
            &internal_enum,
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut cs_budget,
        );
        assert!(matches!(
            cs_report.execution,
            ExecutionReport::Complete { .. }
        ));
        let code_only = common::non_comment_text(&cs_report.text);
        assert!(
            !code_only.contains("$VALUES"),
            "{tag}: expected folded enum constants without $VALUES:\n{}",
            cs_report.text
        );
        for idx in 1..=7 {
            let leaked = format!("{enum_name}${idx}");
            assert!(
                !code_only.contains(&leaked),
                "{tag}: folded enum source leaked `{leaked}`:\n{}",
                cs_report.text
            );
        }

        // 2. `Engine::export_source_tree` folds all 7 subclasses and compiles cleanly under javac 8.
        let out_dir = scratch.path().join(format!("{tag}/tree"));
        let mut tree_budget = bulk_budget(&[]).unwrap();
        let env = class_source_request(&snapshot, &internal_enum, EnvironmentPolicy::PlainJar)
            .environment;
        let manifest = engine
            .export_source_tree(
                slice::from_ref(&snapshot),
                &SourceTreeRequest {
                    source_target: SourceTarget::JAVA_8,
                    environment: env,
                    copy_resources: false,
                    path_policy: SourceTreePathPolicy::RefuseCollision,
                    workers: 1,
                    class_limits: Some(task_limits(&[]).unwrap()),
                    style: EmissionStyle::Canonical,
                },
                &out_dir,
                &mut tree_budget,
            )
            .expect("export_source_tree");
        assert!(matches!(
            manifest.execution,
            ExecutionReport::Complete { .. }
        ));

        let enum_unit = manifest
            .units
            .iter()
            .find(|u| u.declared_class.raw().0 == internal_enum.as_bytes())
            .expect("enum unit");
        assert_eq!(enum_unit.outcome, SourceUnitOutcome::Written);
        assert_eq!(enum_unit.folded_definitions.len(), 7);
        for idx in 1..=7 {
            let sub_name = format!("{internal_enum}${idx}");
            let sub_unit = manifest
                .units
                .iter()
                .find(|u| u.declared_class.raw().0 == sub_name.as_bytes())
                .unwrap_or_else(|| panic!("{tag}: missing unit {sub_name}"));
            assert!(
                matches!(
                    &sub_unit.outcome,
                    SourceUnitOutcome::FoldedIntoOwner { owner, .. } if owner == &enum_unit.definition
                ),
                "{tag}: expected {sub_name} FoldedIntoOwner, got {:?}",
                sub_unit.outcome
            );
            assert!(
                !out_dir
                    .join(format!("sources/{pkg}/{enum_name}${idx}.java"))
                    .exists(),
                "{tag}: folded {sub_name}.java must not be written"
            );
        }

        let recomp_dir = scratch.path().join(format!("{tag}/recomp"));
        fs::create_dir_all(&recomp_dir).unwrap();
        let driver_path = scratch
            .path()
            .join(format!("{tag}/recomp_driver/{driver_file}"));
        fs::create_dir_all(driver_path.parent().unwrap()).unwrap();
        fs::write(&driver_path, driver_src).unwrap();
        let mut javac = Command::new(java_tool("javac"));
        javac
            .args(["--release", "8", "-d"])
            .arg(&recomp_dir)
            .arg(out_dir.join(format!("sources/{iface_file}")))
            .arg(out_dir.join(format!("sources/{enum_file}")))
            .arg(&driver_path);
        let out = javac.output().expect("run javac recomp");
        assert!(
            out.status.success(),
            "{tag}: recompile failed:\n{}\n--- enum source ---\n{}",
            String::from_utf8_lossy(&out.stderr),
            fs::read_to_string(out_dir.join(format!("sources/{enum_file}"))).unwrap_or_default()
        );
        assert_eq!(run_java(&recomp_dir, driver_main), orig_stdout);
    }
}

#[test]
fn enum_constant_body_census_refuses_external_static_call_getstatic_and_implicit_values() {
    let scratch = ScratchDir::new("p1-enum-static-helper-negatives");
    let base_dir = scratch.path().join("base");
    fs::create_dir_all(&base_dir).unwrap();

    let base_enum_src = r#"package neg;
public enum Op {
    FIRST {
        @Override
        public String apply(String s) {
            return helper(s);
        }
    },
    SECOND {
        @Override
        public String apply(String s) {
            return helper(s + "!");
        }
    };
    static String helper(String s) { return s.trim(); }
    public abstract String apply(String s);
}
"#;
    let ext_caller_src = r#"package neg;
public class ExtCaller {
    public static String poke(String s) {
        return Op.helper(s);
    }
}
"#;
    common::compile_java8(
        &base_dir,
        &[
            ("neg/Op.java", base_enum_src),
            ("neg/ExtCaller.java", ext_caller_src),
        ],
        false,
    );
    let op_bytes = fs::read(base_dir.join("neg/Op.class")).unwrap();
    let op1_bytes = fs::read(base_dir.join("neg/Op$1.class")).unwrap();
    let op2_bytes = fs::read(base_dir.join("neg/Op$2.class")).unwrap();
    let ext_bytes = fs::read(base_dir.join("neg/ExtCaller.class")).unwrap();

    // Sanity check: unmodified JAR (with ExtCaller calling Op.helper) folds cleanly.
    {
        let jar = store_jar(&[
            (b"neg/Op.class", &op_bytes),
            (b"neg/Op$1.class", &op1_bytes),
            (b"neg/Op$2.class", &op2_bytes),
            (b"neg/ExtCaller.class", &ext_bytes),
        ]);
        let snap = open_snapshot(jar);
        let mut budget = task_budget(&[]).unwrap();
        let report = common::recover_class_source(
            &snap,
            "neg/Op",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert!(
            !common::non_comment_text(&report.text).contains("$VALUES"),
            "baseline with clean ExtCaller must fold:\n{}",
            report.text
        );
    }

    // Negative 1: External class invokes `neg/Op$2.helper(Ljava/lang/String;)Ljava/lang/String;`.
    {
        let mutated_ext = retarget_member_ref_owner(
            &ext_bytes,
            10, // CONSTANT_Methodref
            b"neg/Op",
            b"helper",
            b"(Ljava/lang/String;)Ljava/lang/String;",
            b"neg/Op$2",
        );
        let jar = store_jar(&[
            (b"neg/Op.class", &op_bytes),
            (b"neg/Op$1.class", &op1_bytes),
            (b"neg/Op$2.class", &op2_bytes),
            (b"neg/ExtCaller.class", &mutated_ext),
        ]);
        let snap = open_snapshot(jar);
        let mut budget = task_budget(&[]).unwrap();
        let report = common::recover_class_source(
            &snap,
            "neg/Op",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "external invokestatic targeting Op$2.helper must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 2: Child constant body reads `GetStatic neg/GetStaticOp$1.TAG` (mutated from `GetStaticOp.TAG`).
    {
        let gs_dir = scratch.path().join("getstatic");
        fs::create_dir_all(&gs_dir).unwrap();
        let gs_src = r#"package neg;
public enum GetStaticOp {
    FIRST {
        @Override
        public String apply(String s) {
            return GetStaticOp.TAG;
        }
    },
    SECOND {
        @Override
        public String apply(String s) {
            return s;
        }
    };
    static String TAG;
    public abstract String apply(String s);
}
"#;
        common::compile_java8(&gs_dir, &[("neg/GetStaticOp.java", gs_src)], false);
        let gs_op = fs::read(gs_dir.join("neg/GetStaticOp.class")).unwrap();
        let gs_op1 = fs::read(gs_dir.join("neg/GetStaticOp$1.class")).unwrap();
        let gs_op2 = fs::read(gs_dir.join("neg/GetStaticOp$2.class")).unwrap();

        // Discriminating control: unmutated GetStaticOp targeting GetStaticOp.TAG folds cleanly.
        let clean_jar = store_jar(&[
            (b"neg/GetStaticOp.class", &gs_op),
            (b"neg/GetStaticOp$1.class", &gs_op1),
            (b"neg/GetStaticOp$2.class", &gs_op2),
        ]);
        let clean_snap = open_snapshot(clean_jar);
        let mut clean_budget = task_budget(&[]).unwrap();
        let clean_report = common::recover_class_source(
            &clean_snap,
            "neg/GetStaticOp",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut clean_budget,
        );
        assert!(
            !common::non_comment_text(&clean_report.text).contains("$VALUES"),
            "unmutated GetStaticOp baseline must fold:\n{}",
            clean_report.text
        );

        let mutated_op1 = retarget_member_ref_owner(
            &gs_op1,
            9, // CONSTANT_Fieldref
            b"neg/GetStaticOp",
            b"TAG",
            b"Ljava/lang/String;",
            b"neg/GetStaticOp$1",
        );
        let jar = store_jar(&[
            (b"neg/GetStaticOp.class", &gs_op),
            (b"neg/GetStaticOp$1.class", &mutated_op1),
            (b"neg/GetStaticOp$2.class", &gs_op2),
        ]);
        let snap = open_snapshot(jar);
        let mut budget = task_budget(&[]).unwrap();
        let report = common::recover_class_source(
            &snap,
            "neg/GetStaticOp",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "child GetStatic targeting GetStaticOp$1.TAG must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 3: Child constant body calls `values()` or `$values()` via self-owner `ImplicitOp$1`.
    {
        let val_dir = scratch.path().join("implicit_values");
        fs::create_dir_all(&val_dir).unwrap();
        let val_src = r#"package neg;
public enum ImplicitOp {
    FIRST {
        @Override
        public int count() {
            return fakeValues().length;
        }
    },
    SECOND {
        @Override
        public int count() {
            return 2;
        }
    };
    static ImplicitOp[] fakeValues() { return new ImplicitOp[0]; }
    public abstract int count();
}
"#;
        common::compile_java8(&val_dir, &[("neg/ImplicitOp.java", val_src)], false);
        let v_op = fs::read(val_dir.join("neg/ImplicitOp.class")).unwrap();
        let v_op1 = fs::read(val_dir.join("neg/ImplicitOp$1.class")).unwrap();
        let v_op2 = fs::read(val_dir.join("neg/ImplicitOp$2.class")).unwrap();

        // Discriminating control: unmutated ImplicitOp calling fakeValues() folds cleanly.
        let clean_jar = store_jar(&[
            (b"neg/ImplicitOp.class", &v_op),
            (b"neg/ImplicitOp$1.class", &v_op1),
            (b"neg/ImplicitOp$2.class", &v_op2),
        ]);
        let clean_snap = open_snapshot(clean_jar);
        let mut clean_budget = task_budget(&[]).unwrap();
        let clean_report = common::recover_class_source(
            &clean_snap,
            "neg/ImplicitOp",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut clean_budget,
        );
        assert!(
            !common::non_comment_text(&clean_report.text).contains("$VALUES"),
            "unmutated ImplicitOp baseline must fold:\n{}",
            clean_report.text
        );

        for target_name in [b"values".as_slice(), b"$values".as_slice()] {
            // `javac` already emits `invokestatic neg/ImplicitOp$1.fakeValues:()[Lneg/ImplicitOp;`;
            // renaming the UTF-8 method name to `values` or `$values` targets the implicit enum method.
            let mutated_op1 = patch_class_utf8(&v_op1, b"fakeValues", target_name);
            let jar = store_jar(&[
                (b"neg/ImplicitOp.class", &v_op),
                (b"neg/ImplicitOp$1.class", &mutated_op1),
                (b"neg/ImplicitOp$2.class", &v_op2),
            ]);
            let snap = open_snapshot(jar);
            let mut budget = task_budget(&[]).unwrap();
            let report = common::recover_class_source(
                &snap,
                "neg/ImplicitOp",
                EnvironmentPolicy::PlainJar,
                &RecoveryEvidenceRequest::essential(),
                &mut budget,
            );
            assert!(
                common::non_comment_text(&report.text).contains("$VALUES"),
                "child invokestatic targeting ImplicitOp$1.{} must refuse folding:\n{}",
                String::from_utf8_lossy(target_name),
                report.text
            );
        }
    }
}

/// Compile Java sources either with `--release 8` (`release = Some(8)`) or with the native JDK
/// (`release = None`, e.g. JDK 17/21/23 with JEP 181 nestmates + `PermittedSubclasses`).
fn compile_sources(dir: &std::path::Path, release: Option<u16>, sources: &[(&str, &str)]) {
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent dir");
        }
        fs::write(&path, content).expect("write Java source");
        paths.push(path);
    }
    let mut cmd = Command::new(java_tool("javac"));
    if let Some(rel) = release {
        cmd.args(["--release", &rel.to_string()]);
    }
    cmd.arg("-g:none").arg("-d").arg(dir).args(&paths);
    let out = cmd.output().expect("javac starts");
    assert!(
        out.status.success(),
        "javac (release={release:?}) failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct ParsedClassFile {
    magic_and_version: [u8; 8],
    cp_entries: Vec<(u8, Vec<u8>)>,
    cp_utfs: std::collections::HashMap<u16, Vec<u8>>,
    cp_classes: std::collections::HashMap<u16, u16>,
    /// Bytes from `access_flags` through the end of `methods` (before `attributes_count`).
    body_before_attrs: Vec<u8>,
    /// `(offset_within_body_before_attrs, name_bytes)` for each method's `access_flags`.
    method_flag_offsets: Vec<(usize, Vec<u8>)>,
    /// Class attributes as `(name_cp_index, name_bytes, info_bytes)`.
    attributes: Vec<(u16, Vec<u8>, Vec<u8>)>,
}

impl ParsedClassFile {
    fn parse(bytes: &[u8]) -> Self {
        let mut magic_and_version = [0u8; 8];
        magic_and_version.copy_from_slice(&bytes[0..8]);
        let cp_count = u16::from_be_bytes([bytes[8], bytes[9]]);
        let mut cp_entries = Vec::new();
        let mut cp_utfs = std::collections::HashMap::new();
        let mut cp_classes = std::collections::HashMap::new();
        let mut pos = 10usize;
        let mut idx = 1u16;
        while idx < cp_count {
            let tag = bytes[pos];
            pos += 1;
            let payload = match tag {
                1 => {
                    let len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                    let end = pos + 2 + len;
                    cp_utfs.insert(idx, bytes[pos + 2..end].to_vec());
                    let slice = bytes[pos..end].to_vec();
                    pos = end;
                    slice
                }
                7 => {
                    let name_idx = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
                    cp_classes.insert(idx, name_idx);
                    let slice = bytes[pos..pos + 2].to_vec();
                    pos += 2;
                    slice
                }
                8 | 16 | 19 | 20 => {
                    let slice = bytes[pos..pos + 2].to_vec();
                    pos += 2;
                    slice
                }
                15 => {
                    let slice = bytes[pos..pos + 3].to_vec();
                    pos += 3;
                    slice
                }
                3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => {
                    let slice = bytes[pos..pos + 4].to_vec();
                    pos += 4;
                    slice
                }
                5 | 6 => {
                    let slice = bytes[pos..pos + 8].to_vec();
                    pos += 8;
                    cp_entries.push((tag, slice));
                    cp_entries.push((0, Vec::new()));
                    idx += 2;
                    continue;
                }
                other => panic!("unexpected CP tag {other}"),
            };
            cp_entries.push((tag, payload));
            idx += 1;
        }
        let body_start = pos;
        // access_flags(2), this_class(2), super_class(2)
        pos += 6;
        let interfaces_count = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos += 2 + interfaces_count * 2;
        // fields
        let fields_count = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos += 2;
        for _ in 0..fields_count {
            pos += 6;
            let ac = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            for _ in 0..ac {
                let len = u32::from_be_bytes([
                    bytes[pos + 2],
                    bytes[pos + 3],
                    bytes[pos + 4],
                    bytes[pos + 5],
                ]) as usize;
                pos += 6 + len;
            }
        }
        // methods
        let methods_count = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos += 2;
        let mut method_flag_offsets = Vec::new();
        for _ in 0..methods_count {
            let flags_off = pos - body_start;
            let name_idx = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]);
            let name = cp_utfs.get(&name_idx).cloned().unwrap_or_default();
            method_flag_offsets.push((flags_off, name));
            pos += 6;
            let ac = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            for _ in 0..ac {
                let len = u32::from_be_bytes([
                    bytes[pos + 2],
                    bytes[pos + 3],
                    bytes[pos + 4],
                    bytes[pos + 5],
                ]) as usize;
                pos += 6 + len;
            }
        }
        let body_before_attrs = bytes[body_start..pos].to_vec();
        let attrs_count = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos += 2;
        let mut attributes = Vec::with_capacity(attrs_count);
        for _ in 0..attrs_count {
            let name_idx = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
            let len = u32::from_be_bytes([
                bytes[pos + 2],
                bytes[pos + 3],
                bytes[pos + 4],
                bytes[pos + 5],
            ]) as usize;
            let info = bytes[pos + 6..pos + 6 + len].to_vec();
            let name = cp_utfs.get(&name_idx).cloned().unwrap_or_default();
            attributes.push((name_idx, name, info));
            pos += 6 + len;
        }
        Self {
            magic_and_version,
            cp_entries,
            cp_utfs,
            cp_classes,
            body_before_attrs,
            method_flag_offsets,
            attributes,
        }
    }

    fn ensure_utf8(&mut self, text: &[u8]) -> u16 {
        if let Some((&idx, _)) = self.cp_utfs.iter().find(|(_, v)| v.as_slice() == text) {
            return idx;
        }
        let idx = u16::try_from(self.cp_entries.len() + 1).unwrap();
        let mut payload = Vec::with_capacity(2 + text.len());
        payload.extend_from_slice(&(u16::try_from(text.len()).unwrap()).to_be_bytes());
        payload.extend_from_slice(text);
        self.cp_entries.push((1, payload));
        self.cp_utfs.insert(idx, text.to_vec());
        idx
    }

    fn ensure_class(&mut self, internal_name: &[u8]) -> u16 {
        let utf_idx = self.ensure_utf8(internal_name);
        if let Some((&idx, _)) = self.cp_classes.iter().find(|&(_, &u)| u == utf_idx) {
            return idx;
        }
        let idx = u16::try_from(self.cp_entries.len() + 1).unwrap();
        self.cp_entries.push((7, utf_idx.to_be_bytes().to_vec()));
        self.cp_classes.insert(idx, utf_idx);
        idx
    }

    fn class_name(&self, class_idx: u16) -> Option<&[u8]> {
        self.cp_classes
            .get(&class_idx)
            .and_then(|u| self.cp_utfs.get(u))
            .map(Vec::as_slice)
    }

    fn set_major(&mut self, major: u16) {
        self.magic_and_version[6..8].copy_from_slice(&major.to_be_bytes());
    }

    fn or_class_flags(&mut self, extra_flags: u16) {
        let current = u16::from_be_bytes([self.body_before_attrs[0], self.body_before_attrs[1]]);
        self.body_before_attrs[0..2].copy_from_slice(&(current | extra_flags).to_be_bytes());
    }

    fn set_empty_class_list_attr(&mut self, attr_name: &[u8]) {
        let name_idx = self.ensure_utf8(attr_name);
        self.drop_attr(attr_name);
        self.attributes
            .push((name_idx, attr_name.to_vec(), 0u16.to_be_bytes().to_vec()));
    }

    fn set_method_flags(&mut self, name: &[u8], flags: u16) {
        let mut matched = 0usize;
        for (off, method_name) in &self.method_flag_offsets {
            if method_name.as_slice() == name {
                self.body_before_attrs[*off..*off + 2].copy_from_slice(&flags.to_be_bytes());
                matched += 1;
            }
        }
        assert!(
            matched > 0,
            "method `{}` not found",
            String::from_utf8_lossy(name)
        );
    }

    fn drop_attr(&mut self, name: &[u8]) {
        self.attributes
            .retain(|(_, attr_name, _)| attr_name.as_slice() != name);
    }

    fn set_nest_host(&mut self, host_internal: &[u8]) {
        let host_cls = self.ensure_class(host_internal);
        let name_idx = self.ensure_utf8(b"NestHost");
        self.drop_attr(b"NestHost");
        self.attributes.push((
            name_idx,
            b"NestHost".to_vec(),
            host_cls.to_be_bytes().to_vec(),
        ));
    }

    fn filter_class_list_attr(&mut self, attr_name: &[u8], drop_member: &[u8]) {
        let mut found = false;
        let mut new_list = Vec::new();
        for (_, name, info) in &self.attributes {
            if name.as_slice() == attr_name {
                found = true;
                let count = u16::from_be_bytes([info[0], info[1]]) as usize;
                for i in 0..count {
                    let cls_idx = u16::from_be_bytes([info[2 + i * 2], info[3 + i * 2]]);
                    if self.class_name(cls_idx) != Some(drop_member) {
                        new_list.push(cls_idx);
                    }
                }
            }
        }
        assert!(
            found,
            "attribute `{}` not found",
            String::from_utf8_lossy(attr_name)
        );
        let mut info = Vec::with_capacity(2 + new_list.len() * 2);
        info.extend_from_slice(&(u16::try_from(new_list.len()).unwrap()).to_be_bytes());
        for cls_idx in new_list {
            info.extend_from_slice(&cls_idx.to_be_bytes());
        }
        let name_idx = self.ensure_utf8(attr_name);
        self.drop_attr(attr_name);
        self.attributes.push((name_idx, attr_name.to_vec(), info));
    }

    fn append_class_list_attr(&mut self, attr_name: &[u8], extra_member: &[u8]) {
        let extra_cls = self.ensure_class(extra_member);
        let mut found = false;
        let mut new_list = Vec::new();
        for (_, name, info) in &self.attributes {
            if name.as_slice() == attr_name {
                found = true;
                let count = u16::from_be_bytes([info[0], info[1]]) as usize;
                for i in 0..count {
                    new_list.push(u16::from_be_bytes([info[2 + i * 2], info[3 + i * 2]]));
                }
            }
        }
        assert!(
            found,
            "attribute `{}` not found",
            String::from_utf8_lossy(attr_name)
        );
        new_list.push(extra_cls);
        let mut info = Vec::with_capacity(2 + new_list.len() * 2);
        info.extend_from_slice(&(u16::try_from(new_list.len()).unwrap()).to_be_bytes());
        for cls_idx in new_list {
            info.extend_from_slice(&cls_idx.to_be_bytes());
        }
        let name_idx = self.ensure_utf8(attr_name);
        self.drop_attr(attr_name);
        self.attributes.push((name_idx, attr_name.to_vec(), info));
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.magic_and_version);
        let cp_count = u16::try_from(self.cp_entries.len() + 1).unwrap();
        out.extend_from_slice(&cp_count.to_be_bytes());
        for (tag, payload) in &self.cp_entries {
            if *tag == 0 {
                continue;
            }
            out.push(*tag);
            out.extend_from_slice(payload);
        }
        out.extend_from_slice(&self.body_before_attrs);
        out.extend_from_slice(&(u16::try_from(self.attributes.len()).unwrap()).to_be_bytes());
        for (name_idx, _, info) in &self.attributes {
            out.extend_from_slice(&name_idx.to_be_bytes());
            out.extend_from_slice(&(u32::try_from(info.len()).unwrap()).to_be_bytes());
            out.extend_from_slice(info);
        }
        out
    }
}

#[test]
fn jep181_nestmate_and_permitted_subclasses_enum_folding_dual_compiler_positives() {
    let scratch = ScratchDir::new("p1-jep181-enum-positives");

    // Case 1a: Top-level 7-constant enum implementing an interface + calling parent static helpers.
    let top_iface = r#"package modern;
public interface Formatter {
    String format(String input);
}
"#;
    let top_enum = r#"package modern;
public enum SevenModern implements Formatter {
    ONE { @Override public String format(String s) { return wrap(s, 1); } },
    TWO { @Override public String format(String s) { return wrap(s, 2); } },
    THREE { @Override public String format(String s) { return shout(wrap(s, 3)); } },
    FOUR { @Override public String format(String s) { return wrap(s, 4); } },
    FIVE { @Override public String format(String s) { return shout(s); } },
    SIX { @Override public String format(String s) { return wrap(s, 6); } },
    SEVEN { @Override public String format(String s) { return shout(wrap(s, 7)); } };

    static String wrap(String s, int n) {
        return new StringBuilder().append(s).append('#').append(n).toString();
    }

    public static String shout(String s) {
        return s.toUpperCase(java.util.Locale.ENGLISH);
    }
}
"#;
    let top_driver = r#"package modern;
public class TopDriver {
    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        sb.append(SevenModern.class.isEnum()).append('|')
          .append(SevenModern.values().length).append('|');
        for (SevenModern m : SevenModern.values()) {
            sb.append(m.name()).append(':').append(m.format("ab")).append(';');
        }
        System.out.println(sb);
    }
}
"#;

    // Case 1b: Top-level abstract-method enum + static helper.
    let top_abs_enum = r#"package modern;
public enum AbsModern {
    PLUS { @Override public int apply(int a, int b) { return adjust(a + b); } },
    MINUS { @Override public int apply(int a, int b) { return adjust(a - b); } },
    TIMES { @Override public int apply(int a, int b) { return adjust(a * b); } };

    static int adjust(int v) { return v + 100; }
    public abstract int apply(int a, int b);

    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        sb.append(AbsModern.class.isEnum()).append('|');
        for (AbsModern op : AbsModern.values()) {
            sb.append(op.name()).append('=').append(op.apply(9, 4)).append(';');
        }
        System.out.println(sb);
    }
}
"#;

    // Case 2: Nested enum `OuterHost.Op` with constant bodies (shared enclosing `NestHost: OuterHost`).
    let nested_src = r#"package modern;
public class OuterHost {
    public enum Op {
        ADD { @Override public int eval(int a, int b) { return scale(a + b); } },
        SUB { @Override public int eval(int a, int b) { return scale(a - b); } },
        MUL { @Override public int eval(int a, int b) { return scale(a * b); } };

        static int scale(int x) { return x * 10; }
        public abstract int eval(int a, int b);
    }

    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        sb.append(Op.class.isEnum()).append('|')
          .append(Op.values().length).append('|');
        for (Op op : Op.values()) {
            sb.append(op.name()).append('=').append(op.eval(8, 3)).append(';');
        }
        System.out.println(sb);
    }
}
"#;

    // Case 3: Metamorphic rename + value + reorder variant of nested enum (with constructor args).
    let meta_nested_src = r#"package meta;
public class ContainerAlt {
    public enum Rule {
        ZETA("z") { @Override public int compute(int x) { return bump(x) + 3; } },
        ALPHA("a") { @Override public int compute(int x) { return bump(x) + 1; } },
        MID("m") { @Override public int compute(int x) { return bump(x) + 2; } };

        private final String tag;
        Rule(String tag) { this.tag = tag; }
        public String tag() { return tag; }
        static int bump(int v) { return v * 5; }
        public abstract int compute(int x);
    }

    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        sb.append(Rule.class.isEnum()).append('|');
        for (Rule r : Rule.values()) {
            sb.append(r.name()).append('/').append(r.tag()).append('=').append(r.compute(4)).append(';');
        }
        System.out.println(sb);
    }
}
"#;

    for (compiler_tag, release, source_target) in [
        ("jdk8_target8", Some(8u16), SourceTarget::JAVA_8),
        ("native_target8", None, SourceTarget::JAVA_8),
        ("native_target17", None, SourceTarget::JAVA_17),
    ] {
        // --- Sub-case 1a: Top-level 7-constant interface + static helpers enum ---
        {
            let tag = format!("top7_{compiler_tag}");
            let orig_dir = scratch.path().join(format!("{tag}/orig"));
            fs::create_dir_all(&orig_dir).unwrap();
            compile_sources(
                &orig_dir,
                release,
                &[
                    ("modern/Formatter.java", top_iface),
                    ("modern/SevenModern.java", top_enum),
                    ("modern/TopDriver.java", top_driver),
                ],
            );
            let orig_stdout = run_java(&orig_dir, "modern.TopDriver");

            let entries = collect_class_entries(&orig_dir, "");
            let jar_entries: Vec<(&[u8], &[u8])> = entries
                .iter()
                .filter(|(k, _)| !k.ends_with("TopDriver.class"))
                .map(|(k, v)| (k.as_bytes(), v.as_slice()))
                .collect();
            let jar = store_jar(&jar_entries);

            let engine = Engine::new();
            let snapshot = open_snapshot(jar);
            let mut req =
                class_source_request(&snapshot, "modern/SevenModern", EnvironmentPolicy::PlainJar);
            req.source_target = source_target;
            req.environment.profile.java_release = source_target.java_release();

            let mut cs_budget = task_budget(&[]).unwrap();
            let OperationOutcome::Performed(cs_report) = engine
                .class_source(slice::from_ref(&snapshot), &req, &mut cs_budget)
                .expect("class_source")
            else {
                panic!("{tag}: expected Performed");
            };
            assert!(matches!(
                cs_report.execution,
                ExecutionReport::Complete { .. }
            ));
            assert!(
                !cs_report.diagnostics.iter().any(|d| matches!(
                    d.code.as_str(),
                    "source_target_refused" | "sealed_projection_refused"
                )),
                "{tag}: folded JDK 17+ enum must suppress sealed/target refusal diagnostics: {:?}",
                cs_report.diagnostics
            );
            let code_only = common::non_comment_text(&cs_report.text);
            assert!(
                !code_only.contains("$VALUES") && !code_only.contains("sealed "),
                "{tag}: expected clean folded enum:\n{}",
                cs_report.text
            );

            let out_dir = scratch.path().join(format!("{tag}/tree"));
            let mut tree_budget = bulk_budget(&[]).unwrap();
            let manifest = engine
                .export_source_tree(
                    slice::from_ref(&snapshot),
                    &SourceTreeRequest {
                        source_target,
                        environment: req.environment.clone(),
                        copy_resources: false,
                        path_policy: SourceTreePathPolicy::RefuseCollision,
                        workers: 1,
                        class_limits: Some(task_limits(&[]).unwrap()),
                        style: EmissionStyle::Canonical,
                    },
                    &out_dir,
                    &mut tree_budget,
                )
                .expect("export_source_tree");
            assert!(matches!(
                manifest.execution,
                ExecutionReport::Complete { .. }
            ));
            let enum_unit = manifest
                .units
                .iter()
                .find(|u| u.declared_class.raw().0 == b"modern/SevenModern")
                .expect("SevenModern unit");
            assert_eq!(enum_unit.outcome, SourceUnitOutcome::Written);
            assert_eq!(enum_unit.folded_definitions.len(), 7);
            for idx in 1..=7 {
                let sub = format!("modern/SevenModern${idx}");
                let sub_unit = manifest
                    .units
                    .iter()
                    .find(|u| u.declared_class.raw().0 == sub.as_bytes())
                    .unwrap_or_else(|| panic!("{tag}: missing {sub}"));
                assert!(matches!(
                    &sub_unit.outcome,
                    SourceUnitOutcome::FoldedIntoOwner { owner, .. } if owner == &enum_unit.definition
                ));
                assert!(
                    !out_dir
                        .join(format!("sources/modern/SevenModern${idx}.java"))
                        .exists()
                );
            }

            let recomp_dir = scratch.path().join(format!("{tag}/recomp"));
            fs::create_dir_all(&recomp_dir).unwrap();
            let driver_path = scratch
                .path()
                .join(format!("{tag}/driver/modern/TopDriver.java"));
            fs::create_dir_all(driver_path.parent().unwrap()).unwrap();
            fs::write(&driver_path, top_driver).unwrap();
            let mut javac = Command::new(java_tool("javac"));
            if let Some(rel) = release {
                javac.args(["--release", &rel.to_string()]);
            }
            javac
                .arg("-d")
                .arg(&recomp_dir)
                .arg(out_dir.join("sources/modern/Formatter.java"))
                .arg(out_dir.join("sources/modern/SevenModern.java"))
                .arg(&driver_path);
            let out = javac.output().expect("javac recomp");
            assert!(
                out.status.success(),
                "{tag}: recompile failed:\n{}\n--- source ---\n{}",
                String::from_utf8_lossy(&out.stderr),
                fs::read_to_string(out_dir.join("sources/modern/SevenModern.java"))
                    .unwrap_or_default()
            );
            assert_eq!(run_java(&recomp_dir, "modern.TopDriver"), orig_stdout);
        }

        // --- Sub-case 1b: Top-level abstract-method enum + static helper ---
        {
            let tag = format!("top_abs_{compiler_tag}");
            let orig_dir = scratch.path().join(format!("{tag}/orig"));
            fs::create_dir_all(&orig_dir).unwrap();
            compile_sources(
                &orig_dir,
                release,
                &[("modern/AbsModern.java", top_abs_enum)],
            );
            let orig_stdout = run_java(&orig_dir, "modern.AbsModern");

            let entries = collect_class_entries(&orig_dir, "");
            let jar_entries: Vec<(&[u8], &[u8])> = entries
                .iter()
                .map(|(k, v)| (k.as_bytes(), v.as_slice()))
                .collect();
            let jar = store_jar(&jar_entries);

            let engine = Engine::new();
            let snapshot = open_snapshot(jar);
            let mut req =
                class_source_request(&snapshot, "modern/AbsModern", EnvironmentPolicy::PlainJar);
            req.source_target = source_target;
            req.environment.profile.java_release = source_target.java_release();

            let out_dir = scratch.path().join(format!("{tag}/tree"));
            let mut tree_budget = bulk_budget(&[]).unwrap();
            let manifest = engine
                .export_source_tree(
                    slice::from_ref(&snapshot),
                    &SourceTreeRequest {
                        source_target,
                        environment: req.environment.clone(),
                        copy_resources: false,
                        path_policy: SourceTreePathPolicy::RefuseCollision,
                        workers: 1,
                        class_limits: Some(task_limits(&[]).unwrap()),
                        style: EmissionStyle::Canonical,
                    },
                    &out_dir,
                    &mut tree_budget,
                )
                .expect("export_source_tree abs");
            assert!(matches!(
                manifest.execution,
                ExecutionReport::Complete { .. }
            ));
            let enum_unit = manifest
                .units
                .iter()
                .find(|u| u.declared_class.raw().0 == b"modern/AbsModern")
                .expect("AbsModern unit");
            assert_eq!(enum_unit.folded_definitions.len(), 3);
            for idx in 1..=3 {
                assert!(
                    !out_dir
                        .join(format!("sources/modern/AbsModern${idx}.java"))
                        .exists()
                );
            }

            let recomp_dir = scratch.path().join(format!("{tag}/recomp"));
            fs::create_dir_all(&recomp_dir).unwrap();
            let mut javac = Command::new(java_tool("javac"));
            if let Some(rel) = release {
                javac.args(["--release", &rel.to_string()]);
            }
            javac
                .arg("-d")
                .arg(&recomp_dir)
                .arg(out_dir.join("sources/modern/AbsModern.java"));
            let out = javac.output().expect("javac abs recomp");
            assert!(
                out.status.success(),
                "{tag}: recompile failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(run_java(&recomp_dir, "modern.AbsModern"), orig_stdout);
        }

        // --- Sub-cases 2 & 3: Nested enum `OuterHost.Op` + metamorphic `ContainerAlt.Rule` ---
        for (sub_tag, pkg, host_name, enum_name, src, main_cls, sub_count) in [
            (
                "nested",
                "modern",
                "OuterHost",
                "Op",
                nested_src,
                "modern.OuterHost",
                3usize,
            ),
            (
                "meta_nested",
                "meta",
                "ContainerAlt",
                "Rule",
                meta_nested_src,
                "meta.ContainerAlt",
                3usize,
            ),
        ] {
            let tag = format!("{sub_tag}_{compiler_tag}");
            let orig_dir = scratch.path().join(format!("{tag}/orig"));
            fs::create_dir_all(&orig_dir).unwrap();
            let rel_java = format!("{pkg}/{host_name}.java");
            compile_sources(&orig_dir, release, &[(&rel_java, src)]);
            let orig_stdout = run_java(&orig_dir, main_cls);

            let entries = collect_class_entries(&orig_dir, "");
            let jar_entries: Vec<(&[u8], &[u8])> = entries
                .iter()
                .map(|(k, v)| (k.as_bytes(), v.as_slice()))
                .collect();
            let jar = store_jar(&jar_entries);

            let engine = Engine::new();
            let snapshot = open_snapshot(jar);
            let host_internal = format!("{pkg}/{host_name}");
            let mut req =
                class_source_request(&snapshot, &host_internal, EnvironmentPolicy::PlainJar);
            req.source_target = source_target;
            req.environment.profile.java_release = source_target.java_release();

            let out_dir = scratch.path().join(format!("{tag}/tree"));
            let mut tree_budget = bulk_budget(&[]).unwrap();
            let manifest = engine
                .export_source_tree(
                    slice::from_ref(&snapshot),
                    &SourceTreeRequest {
                        source_target,
                        environment: req.environment.clone(),
                        copy_resources: false,
                        path_policy: SourceTreePathPolicy::RefuseCollision,
                        workers: 1,
                        class_limits: Some(task_limits(&[]).unwrap()),
                        style: EmissionStyle::Canonical,
                    },
                    &out_dir,
                    &mut tree_budget,
                )
                .expect("export_source_tree nested");
            assert!(matches!(
                manifest.execution,
                ExecutionReport::Complete { .. }
            ));
            assert!(
                !manifest.diagnostics.iter().any(|d| matches!(
                    d.code.as_str(),
                    "source_target_refused" | "sealed_projection_refused"
                )),
                "{tag}: nested folded enum must emit zero sealed/target refusals: {:?}",
                manifest.diagnostics
            );

            let host_unit = manifest
                .units
                .iter()
                .find(|u| u.declared_class.raw().0 == host_internal.as_bytes())
                .expect("host unit");
            assert_eq!(host_unit.outcome, SourceUnitOutcome::Written);

            let nested_enum_internal = format!("{host_internal}${enum_name}");
            let nested_unit = manifest
                .units
                .iter()
                .find(|u| u.declared_class.raw().0 == nested_enum_internal.as_bytes())
                .expect("nested enum unit");
            assert!(
                matches!(
                    &nested_unit.outcome,
                    SourceUnitOutcome::FoldedIntoOwner { owner, .. } if owner == &host_unit.definition
                ),
                "{tag}: expected {nested_enum_internal} FoldedIntoOwner, got {:?}",
                nested_unit.outcome
            );
            for idx in 1..=sub_count {
                let sub_internal = format!("{nested_enum_internal}${idx}");
                let sub_unit = manifest
                    .units
                    .iter()
                    .find(|u| u.declared_class.raw().0 == sub_internal.as_bytes())
                    .unwrap_or_else(|| panic!("{tag}: missing {sub_internal}"));
                assert!(
                    matches!(
                        &sub_unit.outcome,
                        SourceUnitOutcome::FoldedIntoOwner { owner, .. } if owner == &host_unit.definition
                    ),
                    "{tag}: expected {sub_internal} FoldedIntoOwner, got {:?}",
                    sub_unit.outcome
                );
                assert!(
                    !out_dir
                        .join(format!("sources/{pkg}/{host_name}${enum_name}${idx}.java"))
                        .exists(),
                    "{tag}: folded {sub_internal}.java must not exist"
                );
            }

            let host_java = out_dir.join(format!("sources/{rel_java}"));
            let host_source = fs::read_to_string(&host_java).expect("read host java");
            let code_only = common::non_comment_text(&host_source);
            assert!(
                !code_only.contains("$VALUES") && !code_only.contains("sealed "),
                "{tag}: expected clean folded nested enum in {host_name}.java:\n{host_source}"
            );

            let recomp_dir = scratch.path().join(format!("{tag}/recomp"));
            fs::create_dir_all(&recomp_dir).unwrap();
            let mut javac = Command::new(java_tool("javac"));
            if let Some(rel) = release {
                javac.args(["--release", &rel.to_string()]);
            }
            javac.arg("-d").arg(&recomp_dir).arg(&host_java);
            let out = javac.output().expect("javac nested recomp");
            assert!(
                out.status.success(),
                "{tag}: nested recompile failed:\n{}\n--- source ---\n{host_source}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(run_java(&recomp_dir, main_cls), orig_stdout);
        }
    }
}

#[test]
fn jep181_nestmate_and_permitted_subclasses_negative_matrix_refuses_folding() {
    let scratch = ScratchDir::new("p1-jep181-enum-negatives");

    let top_src = r#"package negm;
public enum Mode {
    A { @Override public int val() { return 1; } },
    B { @Override public int val() { return 2; } };
    public abstract int val();
}
"#;
    let native_dir = scratch.path().join("native_top");
    let java8_dir = scratch.path().join("java8_top");
    fs::create_dir_all(&native_dir).unwrap();
    fs::create_dir_all(&java8_dir).unwrap();
    compile_sources(&native_dir, None, &[("negm/Mode.java", top_src)]);
    compile_sources(&java8_dir, Some(8), &[("negm/Mode.java", top_src)]);

    let mode_native = fs::read(native_dir.join("negm/Mode.class")).unwrap();
    let mode1_native = fs::read(native_dir.join("negm/Mode$1.class")).unwrap();
    let mode2_native = fs::read(native_dir.join("negm/Mode$2.class")).unwrap();

    let mode_j8 = fs::read(java8_dir.join("negm/Mode.class")).unwrap();
    let mode1_j8 = fs::read(java8_dir.join("negm/Mode$1.class")).unwrap();
    let mode2_j8 = fs::read(java8_dir.join("negm/Mode$2.class")).unwrap();

    let recover_mode = |entries: &[(&[u8], &[u8])], target: SourceTarget| -> ClassSourceReport {
        let snap = open_snapshot(store_jar(entries));
        let mut req = class_source_request(&snap, "negm/Mode", EnvironmentPolicy::PlainJar);
        req.source_target = target;
        req.environment.profile.java_release = target.java_release();
        let mut budget = task_budget(&[]).unwrap();
        let OperationOutcome::Performed(report) = Engine::new()
            .class_source(slice::from_ref(&snap), &req, &mut budget)
            .expect("class_source")
        else {
            panic!("expected Performed");
        };
        report
    };

    // Discriminating baselines: unmutated native and Java 8 bundles both fold cleanly.
    {
        let clean = recover_mode(
            &[
                (b"negm/Mode.class", &mode_native),
                (b"negm/Mode$1.class", &mode1_native),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            !common::non_comment_text(&clean.text).contains("$VALUES"),
            "unmutated native Mode must fold:\n{}",
            clean.text
        );
        let clean_j8 = recover_mode(
            &[
                (b"negm/Mode.class", &mode_j8),
                (b"negm/Mode$1.class", &mode1_j8),
                (b"negm/Mode$2.class", &mode2_j8),
            ],
            SourceTarget::JAVA_8,
        );
        assert!(
            !common::non_comment_text(&clean_j8.text).contains("$VALUES"),
            "unmutated java8 Mode must fold:\n{}",
            clean_j8.text
        );
    }

    // Negative 1: Broken `NestHost` (dropped from `Mode$1`).
    {
        let mut c1 = ParsedClassFile::parse(&mode1_native);
        c1.drop_attr(b"NestHost");
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &mode_native),
                (b"negm/Mode$1.class", &c1.encode()),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "missing NestHost on Mode$1 must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 2: Dropped `NestMembers` entry (`Mode$1` removed from `Mode`'s `NestMembers`).
    {
        let mut parent = ParsedClassFile::parse(&mode_native);
        parent.filter_class_list_attr(b"NestMembers", b"negm/Mode$1");
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &parent.encode()),
                (b"negm/Mode$1.class", &mode1_native),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "dropped NestMembers entry for Mode$1 must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 3: Mismatched `NestHost` between nested enum `Boxed$Kind` (`NestHost: Boxed`) and
    // child `Boxed$Kind$1` (`NestHost: negm/Boxed$Kind` instead of `negm/Boxed`).
    {
        let nested_src = r#"package negm;
public class Boxed {
    public enum Kind {
        X { @Override public int id() { return 1; } },
        Y { @Override public int id() { return 2; } };
        public abstract int id();
    }
}
"#;
        let ndir = scratch.path().join("native_nested");
        fs::create_dir_all(&ndir).unwrap();
        compile_sources(&ndir, None, &[("negm/Boxed.java", nested_src)]);
        let boxed = fs::read(ndir.join("negm/Boxed.class")).unwrap();
        let kind = fs::read(ndir.join("negm/Boxed$Kind.class")).unwrap();
        let kind1 = fs::read(ndir.join("negm/Boxed$Kind$1.class")).unwrap();
        let kind2 = fs::read(ndir.join("negm/Boxed$Kind$2.class")).unwrap();

        let snap_ok = open_snapshot(store_jar(&[
            (b"negm/Boxed.class", &boxed),
            (b"negm/Boxed$Kind.class", &kind),
            (b"negm/Boxed$Kind$1.class", &kind1),
            (b"negm/Boxed$Kind$2.class", &kind2),
        ]));
        let mut req_ok =
            class_source_request(&snap_ok, "negm/Boxed$Kind", EnvironmentPolicy::PlainJar);
        req_ok.source_target = SourceTarget::JAVA_17;
        req_ok.environment.profile.java_release = 17;
        let OperationOutcome::Performed(ok_rep) = Engine::new()
            .class_source(
                slice::from_ref(&snap_ok),
                &req_ok,
                &mut task_budget(&[]).unwrap(),
            )
            .expect("ok nested")
        else {
            panic!("expected Performed");
        };
        assert!(
            !common::non_comment_text(&ok_rep.text).contains("$VALUES"),
            "unmutated nested Boxed$Kind baseline must fold:\n{}",
            ok_rep.text
        );

        let mut bad_kind1 = ParsedClassFile::parse(&kind1);
        bad_kind1.set_nest_host(b"negm/Boxed$Kind");
        let snap_bad = open_snapshot(store_jar(&[
            (b"negm/Boxed.class", &boxed),
            (b"negm/Boxed$Kind.class", &kind),
            (b"negm/Boxed$Kind$1.class", &bad_kind1.encode()),
            (b"negm/Boxed$Kind$2.class", &kind2),
        ]));
        let mut req_bad =
            class_source_request(&snap_bad, "negm/Boxed$Kind", EnvironmentPolicy::PlainJar);
        req_bad.source_target = SourceTarget::JAVA_17;
        req_bad.environment.profile.java_release = 17;
        let OperationOutcome::Performed(bad_rep) = Engine::new()
            .class_source(
                slice::from_ref(&snap_bad),
                &req_bad,
                &mut task_budget(&[]).unwrap(),
            )
            .expect("bad nested")
        else {
            panic!("expected Performed");
        };
        assert!(
            common::non_comment_text(&bad_rep.text).contains("$VALUES"),
            "mismatched NestHost between Boxed$Kind and Boxed$Kind$1 must refuse folding:\n{}",
            bad_rep.text
        );

        // Negative 7a: Cross-package shared `NestHost` (`otherpkg/Boxed` listing `negm/Boxed$Kind*`,
        // with `negm/Boxed$Kind*` all pointing `NestHost: otherpkg/Boxed`) violates JVMS §5.4.4.
        {
            let xpkg_host = patch_class_utf8(&boxed, b"negm/Boxed", b"otherpkg/Boxed");
            let mut xpkg_kind = ParsedClassFile::parse(&kind);
            xpkg_kind.set_nest_host(b"otherpkg/Boxed");
            let mut xpkg_kind1 = ParsedClassFile::parse(&kind1);
            xpkg_kind1.set_nest_host(b"otherpkg/Boxed");
            let mut xpkg_kind2 = ParsedClassFile::parse(&kind2);
            xpkg_kind2.set_nest_host(b"otherpkg/Boxed");
            let snap_xpkg = open_snapshot(store_jar(&[
                (b"otherpkg/Boxed.class", &xpkg_host),
                (b"negm/Boxed$Kind.class", &xpkg_kind.encode()),
                (b"negm/Boxed$Kind$1.class", &xpkg_kind1.encode()),
                (b"negm/Boxed$Kind$2.class", &xpkg_kind2.encode()),
            ]));
            let mut req_xpkg =
                class_source_request(&snap_xpkg, "negm/Boxed$Kind", EnvironmentPolicy::PlainJar);
            req_xpkg.source_target = SourceTarget::JAVA_17;
            req_xpkg.environment.profile.java_release = 17;
            let OperationOutcome::Performed(xpkg_rep) = Engine::new()
                .class_source(
                    slice::from_ref(&snap_xpkg),
                    &req_xpkg,
                    &mut task_budget(&[]).unwrap(),
                )
                .expect("xpkg shared host")
            else {
                panic!("expected Performed");
            };
            assert!(
                common::non_comment_text(&xpkg_rep.text).contains("$VALUES"),
                "cross-package shared NestHost must refuse folding (JVMS §5.4.4):\n{}",
                xpkg_rep.text
            );
        }

        // Negative 8b: Nested enum carrying BOTH `NestHost` and an empty `NestMembers` attribute
        // violates JVMS §4.7.28/§4.7.29 mutual exclusion.
        {
            let mut both_kind = ParsedClassFile::parse(&kind);
            both_kind.set_empty_class_list_attr(b"NestMembers");
            let snap_both = open_snapshot(store_jar(&[
                (b"negm/Boxed.class", &boxed),
                (b"negm/Boxed$Kind.class", &both_kind.encode()),
                (b"negm/Boxed$Kind$1.class", &kind1),
                (b"negm/Boxed$Kind$2.class", &kind2),
            ]));
            let mut req_both =
                class_source_request(&snap_both, "negm/Boxed$Kind", EnvironmentPolicy::PlainJar);
            req_both.source_target = SourceTarget::JAVA_17;
            req_both.environment.profile.java_release = 17;
            let OperationOutcome::Performed(both_rep) = Engine::new()
                .class_source(
                    slice::from_ref(&snap_both),
                    &req_both,
                    &mut task_budget(&[]).unwrap(),
                )
                .expect("nested enum with both NestHost and empty NestMembers")
            else {
                panic!("expected Performed");
            };
            assert!(
                common::non_comment_text(&both_rep.text).contains("$VALUES"),
                "nested enum carrying both NestHost and empty NestMembers must refuse folding:\n{}",
                both_rep.text
            );
        }
    }

    // Negative 4: Java 8 (`major 52`) with forged `NestHost`/`NestMembers` and NO synthetic bridge
    // constructor (downgraded native JDK 23 classes with `PermittedSubclasses` removed).
    {
        let mut p = ParsedClassFile::parse(&mode_native);
        p.drop_attr(b"PermittedSubclasses");
        p.set_major(52);
        let mut c1 = ParsedClassFile::parse(&mode1_native);
        c1.set_major(52);
        let mut c2 = ParsedClassFile::parse(&mode2_native);
        c2.set_major(52);
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &p.encode()),
                (b"negm/Mode$1.class", &c1.encode()),
                (b"negm/Mode$2.class", &c2.encode()),
            ],
            SourceTarget::JAVA_8,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "Java 8 (major 52) forged NestHost without synthetic bridge ctor must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 5: Unproved extra entry in `PermittedSubclasses` (`negm/RogueSub`) must refuse
    // folding AND must NOT suppress the sealed-class refusal diagnostic.
    {
        let mut parent = ParsedClassFile::parse(&mode_native);
        parent.append_class_list_attr(b"PermittedSubclasses", b"negm/RogueSub");
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &parent.encode()),
                (b"negm/Mode$1.class", &mode1_native),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "extra unproved PermittedSubclasses entry must refuse folding:\n{}",
            report.text
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "sealed_projection_refused"),
            "extra unproved PermittedSubclasses entry must NOT suppress sealed_projection_refused: {:?}",
            report.diagnostics
        );
    }

    // Negative 6a: Altered child `<init>` flags under NestmateDirectPrivate (`ACC_PUBLIC` = 0x0001).
    {
        let mut c1 = ParsedClassFile::parse(&mode1_native);
        c1.set_method_flags(b"<init>", 0x0001);
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &mode_native),
                (b"negm/Mode$1.class", &c1.encode()),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "ACC_PUBLIC child <init> under NestmateDirectPrivate must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 6b: Altered child `<init>` flags under SyntheticBridge (Java 8: `ACC_PRIVATE` = 0x0002).
    {
        let mut c1 = ParsedClassFile::parse(&mode1_j8);
        c1.set_method_flags(b"<init>", 0x0002);
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &mode_j8),
                (b"negm/Mode$1.class", &c1.encode()),
                (b"negm/Mode$2.class", &mode2_j8),
            ],
            SourceTarget::JAVA_8,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "ACC_PRIVATE child <init> under SyntheticBridge (Java 8) must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 7b: Cross-package constant subclass (`otherpkg/Mode$1` referenced consistently by
    // `negm/Mode` in <clinit>, InnerClasses, NestMembers, PermittedSubclasses) violates JVMS §5.4.4.
    {
        let parent_xpkg = patch_class_utf8(&mode_native, b"negm/Mode$1", b"otherpkg/Mode$1");
        let child1_xpkg = patch_class_utf8(&mode1_native, b"negm/Mode$1", b"otherpkg/Mode$1");
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &parent_xpkg),
                (b"otherpkg/Mode$1.class", &child1_xpkg),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "cross-package constant subclass otherpkg/Mode$1 must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 8a: Child carrying BOTH `NestHost` and an empty `NestMembers` attribute (JVMS §4.7.28/29).
    {
        let mut c1 = ParsedClassFile::parse(&mode1_native);
        c1.set_empty_class_list_attr(b"NestMembers");
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &mode_native),
                (b"negm/Mode$1.class", &c1.encode()),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "child carrying both NestHost and empty NestMembers must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 8c: Final constant subclass carrying an empty `PermittedSubclasses` attribute (JVMS §4.7.31).
    {
        let mut c1 = ParsedClassFile::parse(&mode1_native);
        c1.set_empty_class_list_attr(b"PermittedSubclasses");
        let report = recover_mode(
            &[
                (b"negm/Mode.class", &mode_native),
                (b"negm/Mode$1.class", &c1.encode()),
                (b"negm/Mode$2.class", &mode2_native),
            ],
            SourceTarget::JAVA_17,
        );
        assert!(
            common::non_comment_text(&report.text).contains("$VALUES"),
            "final constant subclass carrying empty PermittedSubclasses must refuse folding:\n{}",
            report.text
        );
    }

    // Negative 9: `ACC_FINAL`-patched non-abstract constant-body enum with `PermittedSubclasses`
    // (JVMS §5.3.5 / §4.7.31) must refuse folding AND must NOT suppress `sealed_projection_refused`.
    {
        let non_abs_src = r#"package negm;
public enum NonAbsMode {
    A { @Override public int val() { return 10; } },
    B { @Override public int val() { return 20; } };
    public int val() { return 0; }
}
"#;
        let ndir = scratch.path().join("native_non_abs");
        fs::create_dir_all(&ndir).unwrap();
        compile_sources(&ndir, None, &[("negm/NonAbsMode.java", non_abs_src)]);
        let na = fs::read(ndir.join("negm/NonAbsMode.class")).unwrap();
        let na1 = fs::read(ndir.join("negm/NonAbsMode$1.class")).unwrap();
        let na2 = fs::read(ndir.join("negm/NonAbsMode$2.class")).unwrap();

        let recover_non_abs = |parent_bytes: &[u8]| -> ClassSourceReport {
            let snap = open_snapshot(store_jar(&[
                (b"negm/NonAbsMode.class", parent_bytes),
                (b"negm/NonAbsMode$1.class", &na1),
                (b"negm/NonAbsMode$2.class", &na2),
            ]));
            let mut req =
                class_source_request(&snap, "negm/NonAbsMode", EnvironmentPolicy::PlainJar);
            req.source_target = SourceTarget::JAVA_17;
            req.environment.profile.java_release = 17;
            let OperationOutcome::Performed(rep) = Engine::new()
                .class_source(slice::from_ref(&snap), &req, &mut task_budget(&[]).unwrap())
                .expect("recover NonAbsMode")
            else {
                panic!("expected Performed");
            };
            rep
        };

        // Discriminating control: unmutated non-abstract constant-body enum folds cleanly with
        // zero sealed refusal diagnostics.
        let clean = recover_non_abs(&na);
        assert!(
            !common::non_comment_text(&clean.text).contains("$VALUES")
                && !clean
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "sealed_projection_refused"),
            "unmutated NonAbsMode baseline must fold cleanly:\n{}\ndiags={:?}",
            clean.text,
            clean.diagnostics
        );

        let mut final_enum = ParsedClassFile::parse(&na);
        final_enum.or_class_flags(0x0010); // ACC_FINAL
        let refused = recover_non_abs(&final_enum.encode());
        assert!(
            common::non_comment_text(&refused.text).contains("$VALUES"),
            "ACC_FINAL constant-body enum must refuse folding:\n{}",
            refused.text
        );
        assert!(
            refused
                .diagnostics
                .iter()
                .any(|d| d.code == "sealed_projection_refused"),
            "ACC_FINAL constant-body enum with PermittedSubclasses must NOT suppress sealed_projection_refused: {:?}",
            refused.diagnostics
        );
    }
}
