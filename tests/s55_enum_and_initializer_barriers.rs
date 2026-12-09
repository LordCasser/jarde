//! Task 6.5 / A5.2 gate: enum constant family closure (without `src/enum_constants.rs`) and
//! static/instance field initializer JLS §12.4.2 / §12.5 effect, delegation, and forward-read
//! barriers, verified end-to-end across Corretto 8 and JDK 23 `--release 8`.

mod common;

use common::{ScratchDir, non_comment_text, open_snapshot, recover_class_source, store_jar};
use jarde::*;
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
fn static_initializer_external_call_and_throwable_barriers_keep_exact_order() {
    let toolchain = active_release_8_toolchain();

    // Case A: external call between static field writes MUST NOT extract `b` above the call.
    let log_src = r#"package p;
public class TraceLog {
    public static final StringBuilder BUF = new StringBuilder();
    public static void mark(String s) { BUF.append(s).append(';'); }
}
"#;
    let ext_call_src = r#"package p;
public class StaticCallBarrier {
    public static int a;
    public static int b;
    static {
        a = 1;
        TraceLog.mark("mid:" + a + ":" + b);
        b = 2;
    }
    public static void main(String[] args) {
        System.out.println(TraceLog.BUF.toString() + a + ":" + b);
    }
}
"#;
    let (orig_dir, jar) = compile_to_jar(
        &toolchain,
        "s55-static-call-barrier",
        &[
            ("p/TraceLog.java", log_src),
            ("p/StaticCallBarrier.java", ext_call_src),
        ],
        &["p/TraceLog.class", "p/StaticCallBarrier.class"],
    );
    let expected = toolchain.run(orig_dir.path(), "p.StaticCallBarrier");
    assert_eq!(expected.trim(), "mid:1:0;1:2");

    let snap = open_snapshot(jar);
    let mut budget = task_budget(&[]).unwrap();
    let report = recover_class_source(
        &snap,
        "p/StaticCallBarrier",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(
        matches!(
            report.initializer_proof,
            ClassSourceInitializerProof::Refused { .. }
        ),
        "external call between static writes must refuse static field extraction: {:?}",
        report.initializer_proof
    );
    let code = non_comment_text(&report.text);
    assert!(
        !code.contains("public static int b = 2;"),
        "b = 2 must never be hoisted above external call:\n{}",
        report.text
    );
    let recomp_dir = ScratchDir::new("s55-static-call-barrier-recomp");
    toolchain.compile(
        recomp_dir.path(),
        &[
            ("p/TraceLog.java", log_src),
            ("p/StaticCallBarrier.java", &report.text),
        ],
        false,
    );
    assert_eq!(
        toolchain.run(recomp_dir.path(), "p.StaticCallBarrier"),
        expected
    );

    // Case B: throwable operation between static field writes MUST NOT extract `b` above the throw.
    let throw_src = r#"package p;
public class StaticThrowBarrier {
    public static int a;
    public static int b;
    static {
        a = 10;
        a = Integer.parseInt("bad:" + a + ":" + b);
        b = 20;
    }
}
"#;
    let runner_src = r#"package p;
public class ThrowRunner {
    public static void main(String[] args) {
        try {
            int unused = StaticThrowBarrier.a;
            System.out.println("no-throw:" + unused);
        } catch (ExceptionInInitializerError e) {
            System.out.println(e.getCause().getClass().getSimpleName() + ":" + e.getCause().getMessage());
        }
    }
}
"#;
    let (orig_throw_dir, throw_jar) = compile_to_jar(
        &toolchain,
        "s55-static-throw-barrier",
        &[
            ("p/StaticThrowBarrier.java", throw_src),
            ("p/ThrowRunner.java", runner_src),
        ],
        &["p/StaticThrowBarrier.class", "p/ThrowRunner.class"],
    );
    let expected_throw = toolchain.run(orig_throw_dir.path(), "p.ThrowRunner");
    assert!(
        expected_throw.starts_with("NumberFormatException:"),
        "expected NumberFormatException, got {expected_throw:?}"
    );
    assert!(
        expected_throw.contains("bad:10:0"),
        "throw must observe a=10 and b=0 before throwing, got {expected_throw:?}"
    );

    let throw_snap = open_snapshot(throw_jar);
    let mut throw_budget = task_budget(&[]).unwrap();
    let throw_report = recover_class_source(
        &throw_snap,
        "p/StaticThrowBarrier",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut throw_budget,
    );
    assert!(
        matches!(
            throw_report.initializer_proof,
            ClassSourceInitializerProof::Refused { .. }
        ),
        "throwable barrier between static writes must refuse extraction: {:?}",
        throw_report.initializer_proof
    );
    let throw_code = non_comment_text(&throw_report.text);
    assert!(
        !throw_code.contains("public static int b = 20;"),
        "b = 20 must never be hoisted before throw:\n{}",
        throw_report.text
    );
    let recomp_throw_dir = ScratchDir::new("s55-static-throw-recomp");
    toolchain.compile(
        recomp_throw_dir.path(),
        &[
            ("p/StaticThrowBarrier.java", &throw_report.text),
            ("p/ThrowRunner.java", runner_src),
        ],
        false,
    );
    let got = toolchain.run(recomp_throw_dir.path(), "p.ThrowRunner");
    assert_eq!(
        got, expected_throw,
        "recovered StaticThrowBarrier:\n{}",
        throw_report.text
    );
}

#[test]
fn static_initializer_forward_read_barrier_respects_jls_12_4_2() {
    let toolchain = active_release_8_toolchain();
    let src = r#"package p;
public class ForwardReadBarrier {
    public static int first = ForwardReadBarrier.second + 1;
    public static int second = 5;
    public static void main(String[] args) {
        System.out.println(first + ":" + second);
    }
}
"#;
    let (orig_dir, jar) = compile_to_jar(
        &toolchain,
        "s55-forward-read",
        &[("p/ForwardReadBarrier.java", src)],
        &["p/ForwardReadBarrier.class"],
    );
    let expected = toolchain.run(orig_dir.path(), "p.ForwardReadBarrier");
    assert_eq!(expected.trim(), "1:5");

    let snap = open_snapshot(jar);
    let mut budget = task_budget(&[]).unwrap();
    let report = recover_class_source(
        &snap,
        "p/ForwardReadBarrier",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(
        matches!(
            report.initializer_proof,
            ClassSourceInitializerProof::Refused { .. }
        ),
        "ordinary class forward static read must refuse extraction per JLS 12.4.2: {:?}",
        report.initializer_proof
    );
    let recomp_dir = ScratchDir::new("s55-forward-read-recomp");
    toolchain.compile(
        recomp_dir.path(),
        &[("p/ForwardReadBarrier.java", &report.text)],
        false,
    );
    assert_eq!(
        toolchain.run(recomp_dir.path(), "p.ForwardReadBarrier"),
        expected
    );
}

#[test]
fn instance_constructor_delegation_and_effect_barriers_respect_jls_12_5() {
    let toolchain = active_release_8_toolchain();
    let log_src = r#"package p;
public class InitLog {
    public static final StringBuilder BUF = new StringBuilder();
    public static void mark(String s) { BUF.append(s).append(';'); }
}
"#;
    let barrier_src = r#"package p;
class InitBase {
    InitBase() {
        InitLog.mark("base");
    }
}
public class InstanceCtorBarrier extends InitBase {
    int[] first;
    int[] second;

    public InstanceCtorBarrier(int d) {
        super();
        this.first = new int[]{1, 2};
        InitLog.mark("mid:" + this.first.length + ":" + this.second);
        int q = 10 / d;
        this.second = new int[]{q, 4};
    }

    public InstanceCtorBarrier() {
        this(2);
        InitLog.mark("deleg");
    }
}
"#;
    let runner_src = r#"package p;
public class InstanceCtorRunner {
    public static void main(String[] args) {
        InstanceCtorBarrier ok = new InstanceCtorBarrier();
        InitLog.mark("ok:" + ok.first[0] + ":" + ok.second[0]);
        try {
            InstanceCtorBarrier bad = new InstanceCtorBarrier(0);
            InitLog.mark("unexpected:" + bad);
        } catch (ArithmeticException e) {
            InitLog.mark("div0");
        }
        System.out.println(InitLog.BUF.toString());
    }
}
"#;
    let (orig_dir, jar) = compile_to_jar(
        &toolchain,
        "s55-instance-barrier",
        &[
            ("p/InitLog.java", log_src),
            ("p/InstanceCtorBarrier.java", barrier_src),
            ("p/InstanceCtorRunner.java", runner_src),
        ],
        &[
            "p/InitLog.class",
            "p/InitBase.class",
            "p/InstanceCtorBarrier.class",
            "p/InstanceCtorRunner.class",
        ],
    );
    let expected = toolchain.run(orig_dir.path(), "p.InstanceCtorRunner");
    assert_eq!(
        expected.trim(),
        "base;mid:2:null;deleg;ok:1:5;base;mid:2:null;div0;"
    );

    let snap = open_snapshot(jar);
    let mut budget = task_budget(&[]).unwrap();
    let report = recover_class_source(
        &snap,
        "p/InstanceCtorBarrier",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    let code = non_comment_text(&report.text);
    // Neither field may be hoisted across the external call / throwable division / `this(2)` edge.
    assert!(
        !code.contains("int[] second ="),
        "second array assignment must not be hoisted across external call and division:\n{}",
        report.text
    );
    let recomp_dir = ScratchDir::new("s55-instance-barrier-recomp");
    let base_src = r#"package p;
class InitBase {
    InitBase() {
        InitLog.mark("base");
    }
}
"#;
    toolchain.compile(
        recomp_dir.path(),
        &[
            ("p/InitLog.java", log_src),
            ("p/InitBase.java", base_src),
            ("p/InstanceCtorBarrier.java", &report.text),
            ("p/InstanceCtorRunner.java", runner_src),
        ],
        false,
    );
    assert_eq!(
        toolchain.run(recomp_dir.path(), "p.InstanceCtorRunner"),
        expected
    );
}

#[test]
fn dual_compiler_enums_and_initializers_recompile_and_match_runtime() {
    let mut toolchains = vec![active_release_8_toolchain()];
    if let Some(jdk8) = discover_corretto_8() {
        toolchains.push(jdk8);
    }

    type BarrierFixtureCase<'a> = (&'a str, &'a str, &'a str, &'a [&'a str], &'a str, &'a str);
    let cases: &[BarrierFixtureCase<'_>] = &[
        (
            "plain-enum",
            "p/ColorEnum.java",
            r#"package p;
public enum ColorEnum {
    RED,
    GREEN,
    BLUE;

    public static void main(String[] args) {
        StringBuilder sb = new StringBuilder();
        for (ColorEnum c : ColorEnum.values()) {
            sb.append(c.name()).append('=').append(c.ordinal()).append(',');
        }
        System.out.println(sb.toString() + ColorEnum.valueOf("GREEN").ordinal());
    }
}
"#,
            &["p/ColorEnum.class"],
            "p/ColorEnum",
            "RED,",
        ),
        (
            "int-arg-enum",
            "p/LevelEnum.java",
            r#"package p;
public enum LevelEnum {
    LOW(1),
    HIGH(10);

    private final int weight;

    LevelEnum(int weight) {
        this.weight = weight;
    }

    public int weight() {
        return weight;
    }

    public static void main(String[] args) {
        System.out.println(LOW.weight() + ":" + HIGH.weight());
    }
}
"#,
            &["p/LevelEnum.class"],
            "p/LevelEnum",
            "LOW(1),",
        ),
        (
            "delegating-enum",
            "p/DelegEnum.java",
            r#"package p;
public enum DelegEnum {
    ZERO,
    ONE(1);

    private final int value;

    DelegEnum() {
        this(0);
    }

    DelegEnum(int value) {
        DelegEffects.record(value);
        this.value = value;
    }

    public int value() {
        return value;
    }
}
"#,
            &[
                "p/DelegEnum.class",
                "p/DelegEffects.class",
                "p/DelegRunner.class",
            ],
            "p/DelegEnum",
            "ONE(1);",
        ),
        (
            "static-initializer-chain",
            "p/StaticChainHost.java",
            r#"package p;
public class StaticChainHost {
    public static int a = 3;
    public static int b = a + 4;
    public static void main(String[] args) {
        System.out.println(a + ":" + b);
    }
}
"#,
            &["p/StaticChainHost.class"],
            "p/StaticChainHost",
            "public static int b = p.StaticChainHost.a + 4;",
        ),
        (
            "instance-array-initializer",
            "p/InstanceArrayHost.java",
            r#"package p;
public class InstanceArrayHost {
    public int[] nums = {1, 2, 3};
    public int tag;

    public InstanceArrayHost() {
        this.tag = 0;
    }

    public InstanceArrayHost(int tag) {
        this.tag = tag;
    }

    public static void main(String[] args) {
        InstanceArrayHost a = new InstanceArrayHost();
        InstanceArrayHost b = new InstanceArrayHost(9);
        System.out.println(a.nums.length + ":" + a.nums[2] + ":" + b.tag + ":" + b.nums[1]);
    }
}
"#,
            &["p/InstanceArrayHost.class"],
            "p/InstanceArrayHost",
            "public int[] nums = new int[]{1, 2, 3};",
        ),
    ];

    let deleg_effects_src = r#"package p;
public final class DelegEffects {
    public static final StringBuilder LOG = new StringBuilder();
    public static void record(int v) { LOG.append(v).append(','); }
}
"#;
    let deleg_runner_src = r#"package p;
public class DelegRunner {
    public static void main(String[] args) {
        System.out.println(DelegEnum.ZERO.value() + ":" + DelegEnum.ONE.value() + "|" + DelegEffects.LOG);
    }
}
"#;

    let mut per_case_outputs: Vec<Vec<(&'static str, String)>> = vec![Vec::new(); cases.len()];
    for toolchain in &toolchains {
        for (idx, (name, filename, source, classes, internal, expected_snippet)) in
            cases.iter().enumerate()
        {
            let mut sources: Vec<(&str, &str)> = vec![(filename, source)];
            if *name == "delegating-enum" {
                sources.push(("p/DelegEffects.java", deleg_effects_src));
                sources.push(("p/DelegRunner.java", deleg_runner_src));
            }
            let (orig_dir, jar) = compile_to_jar(
                toolchain,
                &format!("s55-{}-{name}", toolchain.label),
                &sources,
                classes,
            );
            let main_class = if *name == "delegating-enum" {
                "p.DelegRunner".to_owned()
            } else {
                internal.replace('/', ".")
            };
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
            assert!(
                body.contains(expected_snippet),
                "{} {name}: expected projected snippet `{expected_snippet}` in:\n{}",
                toolchain.label,
                report.text
            );

            let recomp_dir = ScratchDir::new(&format!("s55-recomp-{}-{name}", toolchain.label));
            let mut recomp_sources: Vec<(&str, &str)> = vec![(filename, &report.text)];
            if *name == "delegating-enum" {
                recomp_sources.push(("p/DelegEffects.java", deleg_effects_src));
                recomp_sources.push(("p/DelegRunner.java", deleg_runner_src));
            }
            toolchain.compile(recomp_dir.path(), &recomp_sources, false);
            let recomp_out = toolchain.run(recomp_dir.path(), &main_class);
            assert_eq!(
                recomp_out, orig_out,
                "{} {name}: recompiled runtime diverged from original",
                toolchain.label
            );
            per_case_outputs[idx].push((toolchain.label, recomp_out));
        }
    }

    for (idx, outputs) in per_case_outputs.iter().enumerate() {
        let first = &outputs[0].1;
        for (label, out) in outputs.iter().skip(1) {
            assert_eq!(
                out, first,
                "dual-compiler mismatch on {}: {} vs {}",
                cases[idx].0, outputs[0].0, label
            );
        }
    }
}
