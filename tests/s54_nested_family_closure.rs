//! Task 6.4 / A5.2 gate: unified nested-family projection closure, multi-creation-site rollback,
//! metamorphic rename immunity, and dual-compiler (`Corretto 8` / `JDK 23 --release 8`) parity.

mod common;

use common::{
    ScratchDir, compile_java8, non_comment_text, open_snapshot, recover_class_source, store_jar,
};
use jarde::*;
use jarde_java::class_unit::channels::nested_family::{outer_relation_agrees, prove_target};
use jarde_reader::classfile::class_member_facts;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct JdkToolchain {
    label: &'static str,
    javac: PathBuf,
    java: PathBuf,
    release_8: bool,
}

impl JdkToolchain {
    fn compile(&self, dir: &Path, sources: &[(&str, &str)], debug_info: bool) {
        let mut paths = Vec::with_capacity(sources.len());
        for (filename, content) in sources {
            let path = dir.join(filename);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create source parent directory");
            }
            fs::write(&path, content).expect("write Java source");
            paths.push(path);
        }
        let mut cmd = Command::new(&self.javac);
        if self.release_8 {
            cmd.args(["--release", "8"]);
        }
        if !debug_info {
            cmd.arg("-g:none");
        }
        cmd.arg("-d").arg(dir).args(&paths);
        let output = cmd.output().expect("javac starts");
        assert!(
            output.status.success(),
            "{} javac failed:\n{}",
            self.label,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn run(&self, classpath: &Path, main_class: &str) -> String {
        let output = Command::new(&self.java)
            .args(["-Xverify:all", "-cp"])
            .arg(classpath)
            .arg(main_class)
            .output()
            .expect("java runs");
        assert!(
            output.status.success(),
            "{} java {main_class} failed:\n{}",
            self.label,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("utf-8 stdout")
    }
}

fn discover_corretto_8() -> Option<JdkToolchain> {
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("JARDE_CORRETTO_8_HOME") {
        candidates.push(PathBuf::from(home));
    }
    if let Ok(output) = Command::new("/usr/libexec/java_home")
        .args(["-v", "1.8"])
        .output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !text.is_empty() {
            candidates.push(PathBuf::from(text));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let user_jvms = PathBuf::from(home).join("Library/Java/JavaVirtualMachines");
        if let Ok(entries) = fs::read_dir(user_jvms) {
            for entry in entries.flatten() {
                candidates.push(entry.path().join("Contents/Home"));
            }
        }
    }
    if let Ok(entries) = fs::read_dir("/Library/Java/JavaVirtualMachines") {
        for entry in entries.flatten() {
            candidates.push(entry.path().join("Contents/Home"));
        }
    }
    for home in candidates {
        let javac = home.join("bin/javac");
        let java = home.join("bin/java");
        if !javac.is_file() || !java.is_file() {
            continue;
        }
        let version = Command::new(&java)
            .arg("-version")
            .output()
            .map(|o| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
            })
            .unwrap_or_default();
        if version.contains("1.8.0") {
            return Some(JdkToolchain {
                label: "jdk8",
                javac,
                java,
                release_8: false,
            });
        }
    }
    None
}

fn active_release_8_toolchain() -> JdkToolchain {
    JdkToolchain {
        label: "jdk23-release8",
        javac: common::java_tool("javac"),
        java: common::java_tool("java"),
        release_8: true,
    }
}

fn compile_to_jar(
    toolchain: &JdkToolchain,
    prefix: &str,
    sources: &[(&str, &str)],
    class_files: &[&str],
) -> (ScratchDir, Vec<u8>) {
    let dir = ScratchDir::new(prefix);
    toolchain.compile(dir.path(), sources, false);
    let owned: Vec<(Vec<u8>, Vec<u8>)> = class_files
        .iter()
        .map(|rel| {
            let bytes = fs::read(dir.path().join(rel))
                .unwrap_or_else(|e| panic!("missing compiled `{rel}`: {e}"));
            (rel.as_bytes().to_vec(), bytes)
        })
        .collect();
    let refs: Vec<(&[u8], &[u8])> = owned
        .iter()
        .map(|(n, b)| (n.as_slice(), b.as_slice()))
        .collect();
    let jar = store_jar(&refs);
    (dir, jar)
}

#[test]
fn multi_creation_site_member_family_atomicity_and_budget_rollback() {
    let toolchain = active_release_8_toolchain();
    let source = r#"package p;
public class MultiSiteOuter {
    private int secret = 11;

    public class Inner {
        private final int delta;
        public Inner(int delta) { this.delta = delta; }
        public int value() { return secret + delta; }
    }

    public Inner buildFirst() { return new Inner(3); }
    public Inner buildSecond() { return new Inner(7); }

    public static void main(String[] args) {
        MultiSiteOuter o = new MultiSiteOuter();
        System.out.println(o.buildFirst().value() + ":" + o.buildSecond().value());
    }
}
"#;
    let (orig_dir, jar) = compile_to_jar(
        &toolchain,
        "s54-multi-site-ok",
        &[("p/MultiSiteOuter.java", source)],
        &["p/MultiSiteOuter.class", "p/MultiSiteOuter$Inner.class"],
    );
    let expected_stdout = toolchain.run(orig_dir.path(), "p.MultiSiteOuter");
    assert_eq!(expected_stdout.trim(), "14:18");

    let snap = open_snapshot(jar);
    let mut budget = task_budget(&[]).unwrap();
    let report = recover_class_source(
        &snap,
        "p/MultiSiteOuter",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    let code = non_comment_text(&report.text);
    assert!(
        code.contains("class Inner"),
        "nested Inner must be folded:\n{}",
        report.text
    );
    assert!(
        !code.contains("MultiSiteOuter$Inner"),
        "folded multi-site family must leave zero dangling MultiSiteOuter$Inner:\n{}",
        report.text
    );
    assert!(
        !code.contains("access$"),
        "closed JAR must hide access$ bridge:\n{}",
        report.text
    );

    // Recompile & run the recovered source and verify runtime parity.
    let recompile_dir = ScratchDir::new("s54-multi-site-recomp");
    toolchain.compile(
        recompile_dir.path(),
        &[("p/MultiSiteOuter.java", &report.text)],
        false,
    );
    let actual_stdout = toolchain.run(recompile_dir.path(), "p.MultiSiteOuter");
    assert_eq!(actual_stdout, expected_stdout);

    // Failure case 1: an external creation site outside the family forces atomic rollback of ALL
    // sites and child folding (neither site is half-projected while hiding `Inner`).
    let external_source = r#"package p;
public class ExternalCreator {
    public static MultiSiteOuter.Inner create(MultiSiteOuter o) {
        return o.new Inner(99);
    }
}
"#;
    let (_ext_dir, ext_jar) = compile_to_jar(
        &toolchain,
        "s54-multi-site-ext",
        &[
            ("p/MultiSiteOuter.java", source),
            ("p/ExternalCreator.java", external_source),
        ],
        &[
            "p/MultiSiteOuter.class",
            "p/MultiSiteOuter$Inner.class",
            "p/ExternalCreator.class",
        ],
    );
    let ext_snap = open_snapshot(ext_jar);
    let mut ext_budget = task_budget(&[]).unwrap();
    let ext_report = recover_class_source(
        &ext_snap,
        "p/MultiSiteOuter",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut ext_budget,
    );
    let ext_code = non_comment_text(&ext_report.text);
    assert!(
        !ext_code.contains("class Inner"),
        "external creation site must roll back the entire fold:\n{}",
        ext_report.text
    );
    assert!(
        ext_code.contains("MultiSiteOuter$Inner"),
        "unfolded class must retain valid physical references at both creation sites:\n{}",
        ext_report.text
    );

    // Failure case 2: budget sweep across tight OutputBytes / AnalysisSteps limits must NEVER
    // emit a half-folded family (either nested `class Inner` with zero `$Inner`, or unfolded).
    let req = common::class_source_request(&snap, "p/MultiSiteOuter", EnvironmentPolicy::PlainJar);
    let full_output = budget.usage().output_bytes;
    let full_steps = budget.usage().analysis_steps;
    for (out_limit, step_limit) in [
        (full_output.saturating_sub(1), u64::MAX),
        (full_output / 2, u64::MAX),
        (u64::MAX, full_steps.saturating_sub(1)),
        (u64::MAX, full_steps / 2),
    ] {
        let mut limits = Limits::default();
        if out_limit != u64::MAX {
            limits.output_bytes = out_limit;
        }
        if step_limit != u64::MAX {
            limits.analysis_steps = step_limit;
        }
        let mut tight = Budget::new(limits);
        if let Ok(OperationOutcome::Performed(partial)) = Engine::new().class_source_with_evidence(
            std::slice::from_ref(&snap),
            &req,
            &RecoveryEvidenceRequest::essential(),
            &mut tight,
        ) {
            let text = non_comment_text(&partial.text);
            let has_nested = text.contains("class Inner");
            let has_dollar = text.contains("MultiSiteOuter$Inner");
            assert!(
                !(has_nested && has_dollar),
                "tight budget ({out_limit}, {step_limit}) must never mix folded Inner with dangling $Inner:\n{}",
                partial.text
            );
        }
    }
}

#[test]
fn double_brace_multi_method_budget_stop_never_leaves_dangling_child() {
    let toolchain = active_release_8_toolchain();
    let source = r#"package p;
import java.util.ArrayList;
import java.util.List;
public class DoubleBracePair {
    public static List<String> first() {
        return new ArrayList<String>() {{
            add("a");
            add("b");
        }};
    }
    public static List<String> second() {
        return new ArrayList<String>() {{
            add("c");
            add("d");
        }};
    }
    public static void main(String[] args) {
        System.out.println(first() + "|" + second());
    }
}
"#;
    let (_dir, jar) = compile_to_jar(
        &toolchain,
        "s54-double-brace-pair",
        &[("p/DoubleBracePair.java", source)],
        &[
            "p/DoubleBracePair.class",
            "p/DoubleBracePair$1.class",
            "p/DoubleBracePair$2.class",
        ],
    );
    let snap = open_snapshot(jar);
    let mut baseline_budget = task_budget(&[]).unwrap();
    let baseline = recover_class_source(
        &snap,
        "p/DoubleBracePair",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut baseline_budget,
    );
    assert!(matches!(
        baseline.execution,
        ExecutionReport::Complete { .. }
    ));
    let req = common::class_source_request(&snap, "p/DoubleBracePair", EnvironmentPolicy::PlainJar);

    // Budget sweep: verify no stopped run claims an anonymous/double-brace projection while
    // retaining a dangling hidden child reference in the same projected method.
    let full_steps = baseline_budget.usage().analysis_steps;
    let full_out = baseline_budget.usage().output_bytes;
    for (out_limit, step_limit) in [
        (full_out.saturating_sub(1), u64::MAX),
        (full_out * 3 / 4, u64::MAX),
        (u64::MAX, full_steps.saturating_sub(1)),
        (u64::MAX, full_steps * 3 / 4),
    ] {
        let mut limits = Limits::default();
        if out_limit != u64::MAX {
            limits.output_bytes = out_limit;
        }
        if step_limit != u64::MAX {
            limits.analysis_steps = step_limit;
        }
        let mut tight = Budget::new(limits);
        if let Ok(OperationOutcome::Performed(partial)) = Engine::new().class_source_with_evidence(
            std::slice::from_ref(&snap),
            &req,
            &RecoveryEvidenceRequest::essential(),
            &mut tight,
        ) {
            if let ClassSourceAnonymousInterfaceProjection::Projected { .. } =
                &partial.anonymous_interface_projection
            {
                // Any method rewritten by double-brace must not still spell `$1` or `$2` in its
                // own projected text.
                for method in &partial.methods {
                    let body = non_comment_text(&method.text);
                    if body.contains("new java.util.ArrayList") && body.contains("{{") {
                        assert!(
                            !body.contains("DoubleBracePair$1")
                                && !body.contains("DoubleBracePair$2"),
                            "projected double-brace method must not keep dangling $N:\n{}",
                            method.text
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn metamorphic_generic_member_inner_accepts_renamed_type_parameters() {
    let dir = ScratchDir::new("s54-metamorphic-generic-inner");
    compile_java8(
        dir.path(),
        &[(
            "m/Host.java",
            r#"package m;
public class Host {
    public static class Box<K> {
        public class Item<E> {
            public Item(E value) {}
        }
    }
}
"#,
        )],
        false,
    );
    let box_bytes = fs::read(dir.path().join("m/Host$Box.class")).unwrap();
    let item_bytes = fs::read(dir.path().join("m/Host$Box$Item.class")).unwrap();
    let mut budget = task_budget(&[]).unwrap();
    let item_facts = class_member_facts(&item_bytes, &mut budget).unwrap();
    let target = prove_target(
        &item_bytes,
        &item_facts,
        &JvmBytes::from_unicode("m/Host$Box$Item"),
        &JvmBytes::from_unicode("(Lm/Host$Box;Ljava/lang/Object;)V"),
        &mut budget,
    )
    .unwrap()
    .expect("generic member inner with type parameter <E> must prove");
    assert!(target.generic_diamond);
    assert_eq!(target.simple_name, "Item");

    let box_facts = class_member_facts(&box_bytes, &mut budget).unwrap();
    let outer = outer_relation_agrees(&box_bytes, &box_facts, &target, &mut budget)
        .unwrap()
        .expect("enclosing static generic class <K> must agree");
    assert_eq!(outer.simple_name, "Box");
    assert_eq!(outer.type_parameter_count, 1);
}

#[test]
fn dual_compiler_nested_family_recompiles_and_matches_runtime() {
    let mut toolchains = vec![active_release_8_toolchain()];
    if let Some(jdk8) = discover_corretto_8() {
        toolchains.push(jdk8);
    }

    let cases: &[(&str, &str, &str, &[&str], &str)] = &[
        (
            "static-and-instance-member",
            "p/FamilyHost.java",
            r#"package p;
public class FamilyHost {
    private int base = 10;
    static class StaticLeaf {
        int bump(int x) { return x + 1; }
    }
    public class InstanceLeaf {
        private final int add;
        public InstanceLeaf(int add) { this.add = add; }
        public int compute() { return base + add; }
    }
    public InstanceLeaf first() { return new InstanceLeaf(2); }
    public InstanceLeaf second() { return new InstanceLeaf(5); }
    public static void main(String[] args) {
        FamilyHost h = new FamilyHost();
        StaticLeaf s = new StaticLeaf();
        System.out.println(s.bump(h.first().compute()) + "," + h.second().compute());
    }
}
"#,
            &[
                "p/FamilyHost.class",
                "p/FamilyHost$StaticLeaf.class",
                "p/FamilyHost$InstanceLeaf.class",
            ],
            "p/FamilyHost",
        ),
        (
            "nested-enum",
            "p/NestedEnumHost.java",
            r#"package p;
public class NestedEnumHost {
    public enum Mode {
        FAST,
        SAFE;
    }
    public static void main(String[] args) {
        System.out.println(Mode.FAST.name() + ":" + Mode.SAFE.ordinal());
    }
}
"#,
            &["p/NestedEnumHost.class", "p/NestedEnumHost$Mode.class"],
            "p/NestedEnumHost",
        ),
        (
            "nested-annotation",
            "p/NestedAnnoHost.java",
            r#"package p;
public class NestedAnnoHost {
    public @interface Tag {
        float value() default 1.5f;
    }
    public static void main(String[] args) throws Exception {
        Class<?>[] nested = NestedAnnoHost.class.getDeclaredClasses();
        System.out.println(nested.length + ":" + nested[0].isAnnotation() + ":" + nested[0].getMethod("value").getDefaultValue());
    }
}
"#,
            &["p/NestedAnnoHost.class", "p/NestedAnnoHost$Tag.class"],
            "p/NestedAnnoHost",
        ),
        (
            "anonymous-interface",
            "p/AnonIfaceHost.java",
            r#"package p;
public class AnonIfaceHost {
    public static Runnable make() {
        return new Runnable() {
            @Override
            public void run() {
                System.out.println("ran-iface");
            }
        };
    }
    public static void main(String[] args) {
        make().run();
    }
}
"#,
            &["p/AnonIfaceHost.class", "p/AnonIfaceHost$1.class"],
            "p/AnonIfaceHost",
        ),
        (
            "anonymous-superclass",
            "p/AnonSuperHost.java",
            r#"package p;
class Greeter {
    final String prefix;
    Greeter(String prefix) { this.prefix = prefix; }
    String greet() { return prefix; }
}
public class AnonSuperHost {
    public static Greeter make() {
        return new Greeter("hello") {
            @Override
            String greet() {
                return super.greet() + "!";
            }
        };
    }
    public static void main(String[] args) {
        System.out.println(make().greet());
    }
}
"#,
            &[
                "p/Greeter.class",
                "p/AnonSuperHost.class",
                "p/AnonSuperHost$1.class",
            ],
            "p/AnonSuperHost",
        ),
    ];

    let mut per_case_outputs: Vec<Vec<(&'static str, String)>> = vec![Vec::new(); cases.len()];
    for toolchain in &toolchains {
        for (case_idx, (name, filename, source, classes, internal)) in cases.iter().enumerate() {
            let (orig_dir, jar) = compile_to_jar(
                toolchain,
                &format!("s54-{}-{name}", toolchain.label),
                &[(filename, source)],
                classes,
            );
            let main_class = internal.replace('/', ".");
            let orig_out = toolchain.run(orig_dir.path(), &main_class);

            let snap = open_snapshot(jar);
            let mut budget = task_budget(&[]).unwrap();
            let report = recover_class_source(
                &snap,
                internal,
                EnvironmentPolicy::PlainJar,
                &RecoveryEvidenceRequest::essential(),
                &mut budget,
            );
            assert!(
                matches!(report.execution, ExecutionReport::Complete { .. }),
                "{} {name}: expected Complete, got {:?}",
                toolchain.label,
                report.execution
            );
            let body = non_comment_text(&report.text);
            // Strip string literals before checking for dangling `$` binary class names
            // (NestedAnnoHost's main intentionally passes `"p.NestedAnnoHost$Tag"` to Class.forName).
            let mut without_strings = String::with_capacity(body.len());
            let mut in_string = false;
            let mut escaped = false;
            for ch in body.chars() {
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        in_string = false;
                    }
                } else if ch == '"' {
                    in_string = true;
                } else {
                    without_strings.push(ch);
                }
            }
            assert!(
                !without_strings.contains('$'),
                "{} {name}: recovered nested family must not keep dangling `$` child names\nmember_family={:?}\nnested_enum_family={:?}\ntext:\n{}",
                toolchain.label,
                report.member_family,
                report.nested_enum_family,
                report.text
            );

            let recomp_dir = ScratchDir::new(&format!("s54-recomp-{}-{name}", toolchain.label));
            let mut recomp_sources: Vec<(&str, &str)> = vec![(filename, &report.text)];
            if *name == "anonymous-superclass" {
                recomp_sources.push((
                    "p/Greeter.java",
                    r#"package p;
class Greeter {
    final String prefix;
    Greeter(String prefix) { this.prefix = prefix; }
    String greet() { return prefix; }
}
"#,
                ));
            }
            toolchain.compile(recomp_dir.path(), &recomp_sources, false);
            let recomp_out = toolchain.run(recomp_dir.path(), &main_class);
            assert_eq!(
                recomp_out, orig_out,
                "{} {name}: recompiled runtime diverged from original",
                toolchain.label
            );
            per_case_outputs[case_idx].push((toolchain.label, recomp_out));
        }
    }

    for (case_idx, outputs) in per_case_outputs.iter().enumerate() {
        let first = &outputs[0].1;
        for (label, output) in outputs.iter().skip(1) {
            assert_eq!(
                output, first,
                "dual-compiler runtime mismatch on case {}: {} vs {}",
                cases[case_idx].0, outputs[0].0, label
            );
        }
    }
}
