//! End-to-end tests for P3 2c.22 / JV-C.2: recovering Java 9+ `StringConcatFactory`
//! `invokedynamic` sites (`makeConcatWithConstants` and `makeConcat`) into existing `+`
//! (`ExprKind::Concat`) without mutating classfile major versions.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};

use jarde::*;
use jarde_jvm::ir::Quality;
use jarde_reader::budget::{Budget, CancellationToken, Limits};
use jarde_reader::classfile::{class_facts, method_code_facts};
use jarde_reader::model::ExecutionReport;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-indy-concat-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn compile_java(dir: &Path, filename: &str, source: &str, release: Option<&str>) -> PathBuf {
    let src_path = dir.join(filename);
    if let Some(parent) = src_path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(&src_path, source).expect("write java source");
    let mut cmd = Command::new("javac");
    if let Some(rel) = release {
        cmd.arg("--release").arg(rel);
    }
    let output = cmd
        .arg("-cp")
        .arg(dir)
        .arg("-d")
        .arg(dir)
        .arg(&src_path)
        .output()
        .expect("invoke javac");
    assert!(
        output.status.success(),
        "javac failed for {filename} (release={release:?}):\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    src_path.with_extension("class")
}

fn run_java(classpath: &Path, main_class: &str) -> String {
    let output = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(classpath)
        .arg(main_class)
        .output()
        .expect("invoke java");
    assert!(
        output.status.success(),
        "java -Xverify:all {main_class} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

fn recover_class_with_release(
    bytes: &[u8],
    internal_name: &str,
    java_release: u16,
    evidence: RecoveryEvidenceRequest,
) -> ClassSourceReport {
    recover_at_target(
        bytes,
        internal_name,
        java_release,
        SourceTarget::JAVA_8,
        evidence,
    )
}

fn recover_at_target(
    bytes: &[u8],
    internal_name: &str,
    java_release: u16,
    source_target: SourceTarget,
    evidence: RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let mut budget = task_budget(&[]).expect("task budget");
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("open class bytes");
    let request = ClassSourceRequest {
        source_target,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(internal_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let outcome = engine
        .class_source_with_evidence(slice::from_ref(&snapshot), &request, &evidence, &mut budget)
        .expect("class_source");
    match outcome {
        OperationOutcome::Performed(report) => report,
        other => panic!("expected Performed class source, got {other:?}"),
    }
}

fn find_method<'a>(
    report: &'a ClassSourceReport,
    name: &str,
    descriptor: &str,
) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|m| {
            m.item.name.raw().0 == name.as_bytes()
                && m.item.descriptor.raw().0 == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("missing method {name}{descriptor}"))
}

fn recovered_body(member: &ClassSourceMethod) -> &RecoveryReport {
    match &member.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!(
            "expected Recovered for {:?}, got {other:?}",
            member.item.name
        ),
    }
}

fn method_instructions(
    bytes: &[u8],
    name: &str,
    descriptor: &str,
) -> Vec<jarde_reader::classfile::InstructionFact> {
    let mut budget = task_budget(&[]).expect("budget");
    let facts = class_facts(bytes, &mut budget).expect("class_facts");
    assert!(
        facts.major_version >= 53,
        "expected unpatched modern major version >= 53, got {}",
        facts.major_version
    );
    let member = facts
        .methods
        .iter()
        .find(|m| {
            m.name.raw().0 == name.as_bytes() && m.descriptor.raw().0 == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("missing method header {name}{descriptor}"));
    let code = method_code_facts(bytes, member, &mut budget).expect("method_code_facts");
    assert!(code.stopped_at.is_none());
    code.instructions
}

fn assert_cached_unary_refusal(bytes: &[u8], member: &ClassSourceMethod) {
    let body = recovered_body(member);
    assert_ne!(body.quality, Quality::Structured, "{}", body.text);
    assert!(body.text.contains("cached unary"), "{}", body.text);
    let name = std::str::from_utf8(&member.item.name.raw().0).unwrap();
    let desc = std::str::from_utf8(&member.item.descriptor.raw().0).unwrap();
    let site = method_instructions(bytes, name, desc)
        .into_iter()
        .find(|i| i.opcode == 0xba)
        .unwrap();
    assert!(
        body.text.lines().any(
            |line| line
                .trim()
                .strip_prefix("// @bytecode ")
                .is_some_and(|bcis| bcis
                    .split_whitespace()
                    .any(|bci| bci.parse::<u32>() == Ok(site.bci)))
        ),
        "{}",
        body.text
    );
}

fn assert_full_source_map_coverage(bytes: &[u8], member: &ClassSourceMethod) {
    let name = std::str::from_utf8(&member.item.name.raw().0).expect("utf8");
    let desc = std::str::from_utf8(&member.item.descriptor.raw().0).expect("utf8");
    let body = recovered_body(member);
    let physical: BTreeSet<_> = method_instructions(bytes, name, desc)
        .into_iter()
        .map(|i| i.bci)
        .collect();
    let mut mapped = BTreeSet::new();
    for seg in body.source_map.segments() {
        assert!(seg.start() <= seg.end());
        assert!(body.text.get(seg.start()..seg.end()).is_some());
        for anchor in std::iter::once(seg.origin().primary()).chain(seg.origin().derived()) {
            mapped.insert(anchor.bci());
        }
    }
    let gap: Vec<u32> = physical.difference(&mapped).copied().collect();
    assert!(
        gap.is_empty(),
        "source map gap for {name}{desc}: missing BCIs {gap:?}\ntext:\n{}",
        body.text
    );
}

#[test]
fn modern_javac_make_concat_with_constants_recovers_recompiles_and_matches_runtime() {
    let src_dir = TempDir::new("modern-src");
    let recompile_dir = TempDir::new("modern-recompile");

    let sample_src = r#"package demo;

import java.util.function.Function;

public class ModernConcat {
    static int counter = 0;

    static String tick(int v) {
        counter = counter + 1;
        return "t" + counter + "=" + v;
    }

    public static String join(String a, String b) {
        return a + "/" + b;
    }

    public static String onlyInt(int x) {
        return "" + x;
    }

    public static String onlyString(String s) {
        return "" + s;
    }

    public static String onlyChar(char c) {
        return "" + c;
    }

    public static String plain(String a, String b) {
        return a + b;
    }

    public static String pairInts(int a, int b) {
        return "" + a + b;
    }

    public static String arithmeticPrecedence(int a, int b) {
        return (a + b) + "!";
    }

    public static String storeLocal(String a, String b) {
        String combined = a + "/" + b;
        return combined;
    }

    public static String withSideEffects(String a, int x) {
        return a + "/" + tick(x) + ":" + tick(x + 1);
    }

    public static String preconverted(Object value) {
        return "" + value + tick(7);
    }

    public static String mixed(
        byte b,
        short s,
        char c,
        boolean z,
        int i,
        long l,
        float f,
        double d,
        Object o,
        char[] ca,
        CharSequence cs
    ) {
        return "" + b + "|" + s + "|" + c + "|" + z + "|" + i + "|" + l + "|" + f + "|" + d + "|" + o + "|" + ca + "|" + cs;
    }

    public static String lambdaControl(String s) {
        Function<String, String> fn = x -> x.toUpperCase();
        return fn.apply(s);
    }
}
"#;

    let runner_src = r##"package demo;

public class Runner {
    public static void main(String[] args) {
        System.out.println("join=" + ModernConcat.join("left", "right"));
        System.out.println("joinNull=" + ModernConcat.join(null, "r"));
        System.out.println("onlyInt=" + ModernConcat.onlyInt(42));
        System.out.println("onlyStr=" + ModernConcat.onlyString("hi"));
        System.out.println("onlyStrNull=" + ModernConcat.onlyString(null));
        System.out.println("onlyChar=" + ModernConcat.onlyChar('A'));
        System.out.println("plain=" + ModernConcat.plain("a", "b"));
        System.out.println("plainNull=" + ModernConcat.plain(null, null));
        System.out.println("pairInts=" + ModernConcat.pairInts(1, 2));
        System.out.println("arith=" + ModernConcat.arithmeticPrecedence(3, 4));
        System.out.println("local=" + ModernConcat.storeLocal("x", "y"));
        ModernConcat.counter = 0;
        System.out.println("fx=" + ModernConcat.withSideEffects("p", 10) + "#" + ModernConcat.counter);
        Object witness = new Object() {
            public String toString() { return "before=" + ModernConcat.counter; }
        };
        System.out.println(ModernConcat.preconverted(witness));
        char[] chars = new char[] { 'x', 'y' };
        String mixedOut = ModernConcat.mixed(
            (byte) 5,
            (short) 300,
            'Z',
            true,
            7,
            99L,
            1.5f,
            2.25d,
            "obj",
            chars,
            new StringBuilder("cs")
        );
        // Replace identity hash of char[] for deterministic cross-JVM comparison.
        String stableMixed = mixedOut.replaceAll("\\[C@[0-9a-fA-F]+", "[C@HASH");
        System.out.println("mixed=" + stableMixed);
        System.out.println("lambda=" + ModernConcat.lambdaControl("abc"));
    }
}
"##;

    // Compile with native modern javac (no --release 8, no major-version patching).
    let class_path = compile_java(src_dir.path(), "demo/ModernConcat.java", sample_src, None);
    let _runner_class = compile_java(src_dir.path(), "demo/Runner.java", runner_src, None);
    let original_bytes = fs::read(&class_path).expect("read ModernConcat.class");
    let original_output = run_java(src_dir.path(), "demo.Runner");

    // Verify major version is genuinely modern (>= 55) and untouched.
    let mut b = task_budget(&[]).expect("budget");
    let facts = class_facts(&original_bytes, &mut b).expect("class_facts");
    assert!(
        facts.major_version >= 55,
        "expected unpatched modern javac major >= 55, got {}",
        facts.major_version
    );

    let report = recover_class_with_release(
        &original_bytes,
        "demo/ModernConcat",
        21,
        RecoveryEvidenceRequest::all(),
    );
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "expected Complete class source, got {:?}",
        report.execution
    );

    // Check exact expected recovery spellings for every method.
    let join = find_method(
        &report,
        "join",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    );
    let join_body = recovered_body(join);
    assert_eq!(join_body.quality, Quality::Structured);
    assert!(
        join_body.text.contains("return arg0 + \"/\" + arg1;"),
        "unexpected join:\n{}",
        join_body.text
    );
    assert!(
        join_body.lambdas.is_empty(),
        "concat must not record lambda"
    );
    assert!(
        !join_body.text.contains("@bytecode"),
        "join must not fall back"
    );
    assert_full_source_map_coverage(&original_bytes, join);

    let only_int = find_method(&report, "onlyInt", "(I)Ljava/lang/String;");
    let only_int_body = recovered_body(only_int);
    assert_eq!(only_int_body.quality, Quality::Structured);
    assert!(
        only_int_body.text.contains("return \"\" + arg0;"),
        "onlyInt must include \"\" +:\n{}",
        only_int_body.text
    );
    assert!(
        !only_int_body.text.contains("return arg0;"),
        "onlyInt must not return bare arg0"
    );
    assert_full_source_map_coverage(&original_bytes, only_int);

    let only_str = find_method(
        &report,
        "onlyString",
        "(Ljava/lang/String;)Ljava/lang/String;",
    );
    let only_str_body = recovered_body(only_str);
    assert_eq!(only_str_body.quality, Quality::Structured);
    assert!(
        only_str_body.text.contains("return \"\" + arg0;"),
        "onlyString must include \"\" + so null becomes \"null\":\n{}",
        only_str_body.text
    );
    assert!(
        !only_str_body.text.contains("return arg0;"),
        "onlyString must never collapse to return arg0;"
    );
    assert_full_source_map_coverage(&original_bytes, only_str);

    let only_char = find_method(&report, "onlyChar", "(C)Ljava/lang/String;");
    let only_char_body = recovered_body(only_char);
    assert_eq!(only_char_body.quality, Quality::Structured);
    assert!(
        only_char_body.text.contains("return \"\" + arg0;"),
        "onlyChar:\n{}",
        only_char_body.text
    );
    assert_full_source_map_coverage(&original_bytes, only_char);

    let plain = find_method(
        &report,
        "plain",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    );
    let plain_body = recovered_body(plain);
    assert_eq!(plain_body.quality, Quality::Structured);
    assert!(
        plain_body.text.contains("return arg0 + arg1;"),
        "plain:\n{}",
        plain_body.text
    );
    assert_full_source_map_coverage(&original_bytes, plain);

    let pair_ints = find_method(&report, "pairInts", "(II)Ljava/lang/String;");
    let pair_ints_body = recovered_body(pair_ints);
    assert_eq!(pair_ints_body.quality, Quality::Structured);
    assert!(
        pair_ints_body.text.contains("return \"\" + arg0 + arg1;"),
        "pairInts:\n{}",
        pair_ints_body.text
    );

    let arith = find_method(&report, "arithmeticPrecedence", "(II)Ljava/lang/String;");
    let arith_body = recovered_body(arith);
    assert_eq!(arith_body.quality, Quality::Structured);
    assert!(
        arith_body
            .text
            .contains("return \"\" + (arg0 + arg1) + \"!\";"),
        "arithmeticPrecedence:\n{}",
        arith_body.text
    );

    let local = find_method(
        &report,
        "storeLocal",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    );
    let local_body = recovered_body(local);
    assert_eq!(local_body.quality, Quality::Structured);
    assert!(
        local_body.text.contains("arg0 + \"/\" + arg1"),
        "storeLocal:\n{}",
        local_body.text
    );
    assert_full_source_map_coverage(&original_bytes, local);

    let fx = find_method(
        &report,
        "withSideEffects",
        "(Ljava/lang/String;I)Ljava/lang/String;",
    );
    let fx_body = recovered_body(fx);
    assert_eq!(fx_body.quality, Quality::Structured);
    assert!(
        fx_body.text.contains("tick(arg1)") && fx_body.text.contains("tick(arg1 + 1)"),
        "withSideEffects:\n{}",
        fx_body.text
    );
    assert_full_source_map_coverage(&original_bytes, fx);

    let preconverted = find_method(
        &report,
        "preconverted",
        "(Ljava/lang/Object;)Ljava/lang/String;",
    );
    let body = recovered_body(preconverted);
    assert_eq!(body.quality, Quality::Structured, "{}", body.text);
    assert!(body.text.contains("String.valueOf(arg0)"), "{}", body.text);
    assert_full_source_map_coverage(&original_bytes, preconverted);

    // Lambda site in the same class stays a lambda (or method reference), NOT `+`.
    let lambda_method = find_method(
        &report,
        "lambdaControl",
        "(Ljava/lang/String;)Ljava/lang/String;",
    );
    let lambda_body = recovered_body(lambda_method);
    assert_eq!(lambda_body.quality, Quality::Structured);
    assert!(
        !lambda_body.lambdas.is_empty() && lambda_body.lambdas.iter().all(|l| l.presented()),
        "lambdaControl must remain a presented lambda:\n{}\nlambdas: {:?}",
        lambda_body.text,
        lambda_body.lambdas
    );
    assert!(
        lambda_body.text.contains("->") || lambda_body.text.contains("::"),
        "lambdaControl must spell a lambda or method reference:\n{}",
        lambda_body.text
    );

    // Recompile the entire recovered class into an isolated directory and verify runtime parity!
    let _recompiled = compile_java(
        recompile_dir.path(),
        "demo/ModernConcat.java",
        &report.text,
        None,
    );
    let _runner2 = compile_java(recompile_dir.path(), "demo/Runner.java", runner_src, None);
    let recompiled_output = run_java(recompile_dir.path(), "demo.Runner");
    assert_eq!(
        recompiled_output, original_output,
        "recompiled class output must match original bytecode output line-for-line\nrecovered source:\n{}",
        report.text
    );
}

#[test]
fn release_8_string_builder_concat_remains_unchanged() {
    let dir = TempDir::new("rel8");
    let src = r#"package demo;
public class LegacyConcat {
    public static String join(String a, String b) { return a + "/" + b; }
    public static String only(int x) { return "" + x; }
    public static String plain(String a, String b) { return a + b; }
}
"#;
    let class_path = compile_java(dir.path(), "demo/LegacyConcat.java", src, Some("8"));
    let bytes = fs::read(&class_path).expect("read class");
    let report = recover_class_with_release(
        &bytes,
        "demo/LegacyConcat",
        8,
        RecoveryEvidenceRequest::all(),
    );
    let join = recovered_body(find_method(
        &report,
        "join",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    ));
    assert_eq!(join.quality, Quality::Structured);
    assert!(join.text.contains("return arg0 + \"/\" + arg1;"));
    assert_eq!(
        join.concats.len(),
        1,
        "Java 8 StringBuilder chain must still emit ConcatRecord"
    );
    let only = recovered_body(find_method(&report, "only", "(I)Ljava/lang/String;"));
    assert!(only.text.contains("return \"\" + arg0;"));
    let plain = recovered_body(find_method(
        &report,
        "plain",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    ));
    assert!(plain.text.contains("return arg0 + arg1;"));
}

#[test]
fn metamorphic_renamed_shifted_and_unicode_literals_recover_and_match_runtime() {
    let src_dir = TempDir::new("meta-src");
    let recompile_dir = TempDir::new("meta-re");
    let src = r#"package altpkg;

public class RenamedConcatV2 {
    public static String shiftedJoin(String leftVal, String rightVal) {
        int pad = 17;
        pad = pad + 25;
        if (pad < 0) {
            return "unreachable";
        }
        return "[" + leftVal + " :: \"quoted\" \\ \u2603 \uD83D\uDE00 " + rightVal + "]";
    }

    public static String shiftedOnly(int code) {
        int extra = code + 1;
        return "" + extra;
    }
}
"#;
    let runner = r#"package altpkg;
public class MetaRunner {
    public static void main(String[] args) {
        System.out.println(RenamedConcatV2.shiftedJoin("alpha", "beta"));
        System.out.println(RenamedConcatV2.shiftedJoin(null, "z"));
        System.out.println(RenamedConcatV2.shiftedOnly(99));
    }
}
"#;
    let class_path = compile_java(
        src_dir.path(),
        "altpkg/RenamedConcatV2.java",
        src,
        Some("17"),
    );
    let _r = compile_java(src_dir.path(), "altpkg/MetaRunner.java", runner, Some("17"));
    let bytes = fs::read(&class_path).expect("read class");
    let expected = run_java(src_dir.path(), "altpkg.MetaRunner");

    let report = recover_class_with_release(
        &bytes,
        "altpkg/RenamedConcatV2",
        17,
        RecoveryEvidenceRequest::all(),
    );
    let m1 = find_method(
        &report,
        "shiftedJoin",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    );
    assert_eq!(recovered_body(m1).quality, Quality::Structured);
    assert_full_source_map_coverage(&bytes, m1);

    let m2 = find_method(&report, "shiftedOnly", "(I)Ljava/lang/String;");
    assert_eq!(recovered_body(m2).quality, Quality::Structured);
    assert!(recovered_body(m2).text.contains("\"\" + "));
    assert_full_source_map_coverage(&bytes, m2);

    let _rc = compile_java(
        recompile_dir.path(),
        "altpkg/RenamedConcatV2.java",
        &report.text,
        Some("17"),
    );
    let _r2 = compile_java(
        recompile_dir.path(),
        "altpkg/MetaRunner.java",
        runner,
        Some("17"),
    );
    let actual = run_java(recompile_dir.path(), "altpkg.MetaRunner");
    assert_eq!(actual, expected);
}

#[test]
fn real_javac_u0002_constant_placeholder_keeps_a04_refusal_and_never_becomes_lambda() {
    let dir = TempDir::new("u0002-real");
    // In javac 9+, concatenating a literal containing U+0001 or U+0002 emits
    // makeConcatWithConstants with a U+0002 placeholder AND an extra BSM constant argument.
    let src = r#"package demo;
public class ConstPlaceholder {
    public static String withSpecial(String a) {
        return a + "\u0001" + "\u0002";
    }
}
"#;
    let class_path = compile_java(dir.path(), "demo/ConstPlaceholder.java", src, None);
    let bytes = fs::read(&class_path).expect("read class");

    let report = recover_class_with_release(
        &bytes,
        "demo/ConstPlaceholder",
        21,
        RecoveryEvidenceRequest::all(),
    );
    let member = find_method(
        &report,
        "withSpecial",
        "(Ljava/lang/String;)Ljava/lang/String;",
    );
    let body = recovered_body(member);
    assert_ne!(
        body.quality,
        Quality::Structured,
        "U+0002 recipe must stay refused:\n{}",
        body.text
    );
    assert!(
        body.lambdas.len() == 1
            && !body.lambdas[0].presented()
            && body.lambdas[0]
                .refusal
                .as_ref()
                .is_some_and(|r| r.code == "jre_lambda_bootstrap"),
        "must preserve existing A04 refusal, got lambdas={:?}",
        body.lambdas
    );
    assert!(
        !body.text.contains("->") && !body.text.contains("::"),
        "must never render as lambda:\n{}",
        body.text
    );
}

// ---------------------------------------------------------------------------
// Minimal JVMS-valid Java 11 (major 55) classfile builder for `makeConcat`
// and targeted negative controls (extra BSM args, U+0002, placeholder mismatch).
// ---------------------------------------------------------------------------

struct PoolBuilder {
    entries: Vec<Vec<u8>>,
}

impl PoolBuilder {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    fn push(&mut self, entry: Vec<u8>) -> u16 {
        self.entries.push(entry);
        u16::try_from(self.entries.len()).expect("cp index")
    }

    fn utf8(&mut self, bytes: &[u8]) -> u16 {
        let mut out = vec![1u8];
        out.extend_from_slice(&(u16::try_from(bytes.len()).unwrap()).to_be_bytes());
        out.extend_from_slice(bytes);
        self.push(out)
    }

    fn class(&mut self, name_utf8: u16) -> u16 {
        let mut out = vec![7u8];
        out.extend_from_slice(&name_utf8.to_be_bytes());
        self.push(out)
    }

    fn string(&mut self, utf8_idx: u16) -> u16 {
        let mut out = vec![8u8];
        out.extend_from_slice(&utf8_idx.to_be_bytes());
        self.push(out)
    }

    fn name_and_type(&mut self, name_idx: u16, desc_idx: u16) -> u16 {
        let mut out = vec![12u8];
        out.extend_from_slice(&name_idx.to_be_bytes());
        out.extend_from_slice(&desc_idx.to_be_bytes());
        self.push(out)
    }

    fn method_ref(&mut self, class_idx: u16, nat_idx: u16) -> u16 {
        let mut out = vec![10u8];
        out.extend_from_slice(&class_idx.to_be_bytes());
        out.extend_from_slice(&nat_idx.to_be_bytes());
        self.push(out)
    }

    fn method_handle(&mut self, kind: u8, ref_idx: u16) -> u16 {
        let mut out = vec![15u8, kind];
        out.extend_from_slice(&ref_idx.to_be_bytes());
        self.push(out)
    }

    fn invoke_dynamic(&mut self, bsm_idx: u16, nat_idx: u16) -> u16 {
        let mut out = vec![18u8];
        out.extend_from_slice(&bsm_idx.to_be_bytes());
        out.extend_from_slice(&nat_idx.to_be_bytes());
        self.push(out)
    }
}

struct MethodDef {
    name: u16,
    descriptor: u16,
    max_stack: u16,
    max_locals: u16,
    code: Vec<u8>,
}

fn build_classfile(
    pool: &PoolBuilder,
    this_class: u16,
    super_class: u16,
    code_attr_name: u16,
    bsm_attr_name: u16,
    methods: &[MethodDef],
    bsms: &[(u16, Vec<u16>)],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xCAFEBABEu32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // minor
    out.extend_from_slice(&55u16.to_be_bytes()); // major = Java 11
    out.extend_from_slice(&(u16::try_from(pool.entries.len() + 1).unwrap()).to_be_bytes());
    for entry in &pool.entries {
        out.extend_from_slice(entry);
    }
    out.extend_from_slice(&0x0021u16.to_be_bytes()); // ACC_PUBLIC | ACC_SUPER
    out.extend_from_slice(&this_class.to_be_bytes());
    out.extend_from_slice(&super_class.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // interfaces
    out.extend_from_slice(&0u16.to_be_bytes()); // fields
    out.extend_from_slice(&(u16::try_from(methods.len()).unwrap()).to_be_bytes());
    for m in methods {
        out.extend_from_slice(&0x0009u16.to_be_bytes()); // ACC_PUBLIC | ACC_STATIC
        out.extend_from_slice(&m.name.to_be_bytes());
        out.extend_from_slice(&m.descriptor.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes()); // 1 attribute (Code)
        let code_attr_len = 12 + m.code.len();
        out.extend_from_slice(&code_attr_name.to_be_bytes());
        out.extend_from_slice(&(u32::try_from(code_attr_len).unwrap()).to_be_bytes());
        out.extend_from_slice(&m.max_stack.to_be_bytes());
        out.extend_from_slice(&m.max_locals.to_be_bytes());
        out.extend_from_slice(&(u32::try_from(m.code.len()).unwrap()).to_be_bytes());
        out.extend_from_slice(&m.code);
        out.extend_from_slice(&0u16.to_be_bytes()); // exception_table_length
        out.extend_from_slice(&0u16.to_be_bytes()); // code attributes_count
    }
    // Class attributes: BootstrapMethods
    out.extend_from_slice(&1u16.to_be_bytes());
    let mut bsm_body = Vec::new();
    bsm_body.extend_from_slice(&(u16::try_from(bsms.len()).unwrap()).to_be_bytes());
    for (method_ref, args) in bsms {
        bsm_body.extend_from_slice(&method_ref.to_be_bytes());
        bsm_body.extend_from_slice(&(u16::try_from(args.len()).unwrap()).to_be_bytes());
        for a in args {
            bsm_body.extend_from_slice(&a.to_be_bytes());
        }
    }
    out.extend_from_slice(&bsm_attr_name.to_be_bytes());
    out.extend_from_slice(&(u32::try_from(bsm_body.len()).unwrap()).to_be_bytes());
    out.extend_from_slice(&bsm_body);
    out
}

#[test]
fn make_concat_without_bootstrap_args_recovers_recompiles_and_matches_jvm_execution() {
    let mut pool = PoolBuilder::new();
    let this_name = pool.utf8(b"MakeConcatBox");
    let this_class = pool.class(this_name);
    let obj_name = pool.utf8(b"java/lang/Object");
    let obj_class = pool.class(obj_name);
    let code_attr = pool.utf8(b"Code");
    let bsm_attr = pool.utf8(b"BootstrapMethods");

    let scf_name = pool.utf8(b"java/lang/invoke/StringConcatFactory");
    let scf_class = pool.class(scf_name);
    let mc_name = pool.utf8(b"makeConcat");
    let mc_desc = pool.utf8(
        b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;",
    );
    let mc_nat = pool.name_and_type(mc_name, mc_desc);
    let mc_ref = pool.method_ref(scf_class, mc_nat);
    let mc_handle = pool.method_handle(6, mc_ref);

    // plain(String, String) -> arg0 + arg1
    let plain_name = pool.utf8(b"plain");
    let plain_desc = pool.utf8(b"(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;");
    let plain_site_nat = pool.name_and_type(mc_name, plain_desc);
    let plain_indy = pool.invoke_dynamic(0, plain_site_nat);

    // onlyStr(String) -> "" + arg0 (never return arg0)
    let only_str_name = pool.utf8(b"onlyStr");
    let only_str_desc = pool.utf8(b"(Ljava/lang/String;)Ljava/lang/String;");
    let only_str_site_nat = pool.name_and_type(mc_name, only_str_desc);
    let only_str_indy = pool.invoke_dynamic(0, only_str_site_nat);

    // pairInts(int, int) -> "" + arg0 + arg1
    let pair_name = pool.utf8(b"pairInts");
    let pair_desc = pool.utf8(b"(II)Ljava/lang/String;");
    let pair_site_nat = pool.name_and_type(mc_name, pair_desc);
    let pair_indy = pool.invoke_dynamic(0, pair_site_nat);

    let indy_code = |prefix: &[u8], cp: u16| {
        let mut c = prefix.to_vec();
        c.push(0xba);
        c.extend_from_slice(&cp.to_be_bytes());
        c.extend_from_slice(&[0x00, 0x00, 0xb0]);
        c
    };

    let bytes = build_classfile(
        &pool,
        this_class,
        obj_class,
        code_attr,
        bsm_attr,
        &[
            MethodDef {
                name: plain_name,
                descriptor: plain_desc,
                max_stack: 2,
                max_locals: 2,
                code: indy_code(&[0x2a, 0x2b], plain_indy), // aload_0, aload_1
            },
            MethodDef {
                name: only_str_name,
                descriptor: only_str_desc,
                max_stack: 1,
                max_locals: 1,
                code: indy_code(&[0x2a], only_str_indy), // aload_0
            },
            MethodDef {
                name: pair_name,
                descriptor: pair_desc,
                max_stack: 2,
                max_locals: 2,
                code: indy_code(&[0x1a, 0x1b], pair_indy), // iload_0, iload_1
            },
        ],
        &[(mc_handle, vec![])],
    );

    // Run original synthetic classfile under real `java -Xverify:all` first!
    let orig_dir = TempDir::new("mc-orig");
    fs::write(orig_dir.path().join("MakeConcatBox.class"), &bytes).expect("write class");
    let runner_src = r#"public class MakeConcatRunner {
    public static void main(String[] args) {
        System.out.println("plain=" + MakeConcatBox.plain("hi", "there"));
        System.out.println("plainNull=" + MakeConcatBox.plain(null, "x"));
        System.out.println("onlyStr=" + MakeConcatBox.onlyStr("ok"));
        System.out.println("onlyStrNull=" + MakeConcatBox.onlyStr(null));
        System.out.println("pairInts=" + MakeConcatBox.pairInts(7, 8));
    }
}
"#;
    let _r = compile_java(orig_dir.path(), "MakeConcatRunner.java", runner_src, None);
    let expected = run_java(orig_dir.path(), "MakeConcatRunner");

    // Recover through public Engine.
    let report =
        recover_class_with_release(&bytes, "MakeConcatBox", 11, RecoveryEvidenceRequest::all());
    let plain = find_method(
        &report,
        "plain",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    );
    assert_eq!(recovered_body(plain).quality, Quality::Structured);
    assert!(recovered_body(plain).text.contains("return arg0 + arg1;"));
    assert_full_source_map_coverage(&bytes, plain);

    let only_str = find_method(&report, "onlyStr", "(Ljava/lang/String;)Ljava/lang/String;");
    assert_eq!(recovered_body(only_str).quality, Quality::Structured);
    assert!(
        recovered_body(only_str)
            .text
            .contains("return \"\" + arg0;"),
        "makeConcat(String) must emit \"\" + arg0:\n{}",
        recovered_body(only_str).text
    );
    assert!(!recovered_body(only_str).text.contains("return arg0;"));
    assert_full_source_map_coverage(&bytes, only_str);

    let pair = find_method(&report, "pairInts", "(II)Ljava/lang/String;");
    assert_eq!(recovered_body(pair).quality, Quality::Structured);
    assert!(
        recovered_body(pair)
            .text
            .contains("return \"\" + arg0 + arg1;")
    );
    assert_full_source_map_coverage(&bytes, pair);

    // Recompile recovered source and confirm identical execution!
    let re_dir = TempDir::new("mc-re");
    let _c = compile_java(re_dir.path(), "MakeConcatBox.java", &report.text, None);
    let _r2 = compile_java(re_dir.path(), "MakeConcatRunner.java", runner_src, None);
    let actual = run_java(re_dir.path(), "MakeConcatRunner");
    assert_eq!(actual, expected);
}

#[test]
fn object_conversion_preserves_dynamic_operand_evaluation_order() {
    let side = r#"class Side {
        static String events = "";
        static Object hit() { events += "side;"; return "S"; }
        static Object witness(String text) { return new Object() {
            public String toString() { events += text + ";"; return text; }
        }; }
    }"#;
    for with_recipe in [false, true] {
        let mut pool = PoolBuilder::new();
        let name = pool.utf8(b"Order");
        let class = pool.class(name);
        let name = pool.utf8(b"java/lang/Object");
        let object = pool.class(name);
        let code = pool.utf8(b"Code");
        let bootstrap = pool.utf8(b"BootstrapMethods");
        let name = pool.utf8(b"Side");
        let side_class = pool.class(name);
        let hit = pool.utf8(b"hit");
        let descriptor = pool.utf8(b"()Ljava/lang/Object;");
        let nat = pool.name_and_type(hit, descriptor);
        let hit = pool.method_ref(side_class, nat).to_be_bytes();
        let name = pool.utf8(b"java/lang/invoke/StringConcatFactory");
        let factory = pool.class(name);
        let (method, descriptor, args) = if with_recipe {
            let recipe = pool.utf8(b"\x01\x01");
            (pool.utf8(b"makeConcatWithConstants"), pool.utf8(b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;"), vec![pool.string(recipe)])
        } else {
            (pool.utf8(b"makeConcat"), pool.utf8(b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;"), vec![])
        };
        let nat = pool.name_and_type(method, descriptor);
        let factory_method = pool.method_ref(factory, nat);
        let handle = pool.method_handle(6, factory_method);
        let pair = "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/String;";
        let pair_descriptor = pool.utf8(pair.as_bytes());
        let nat = pool.name_and_type(method, pair_descriptor);
        let site = pool.invoke_dynamic(0, nat).to_be_bytes();
        let join = pool.utf8(b"join");
        for (descriptor, mut prefix, invocation, expected, recoverable) in [
            (
                "(Ljava/lang/Object;)Ljava/lang/String;",
                vec![0x2a, 0xb8, hit[0], hit[1]],
                "Order.join(Side.witness(\"W\"))",
                "WS/side;W;",
                false,
            ),
            (
                "(Ljava/lang/Object;[Ljava/lang/Object;)Ljava/lang/String;",
                vec![0x2a, 0x2b, 0x03, 0x32],
                "Order.join(Side.witness(\"W\"), new Object[]{\"S\"})",
                "WS/W;",
                false,
            ),
            (
                "([Ljava/lang/Object;)Ljava/lang/String;",
                vec![0x2a, 0x03, 0x32, 0xb8, hit[0], hit[1]],
                "Order.join(new Object[]{Side.witness(\"W\")})",
                "WS/side;W;",
                false,
            ),
            (
                pair,
                vec![0x2a, 0x2b],
                "Order.join(Side.witness(\"W\"), Side.witness(\"S\"))",
                "WS/W;S;",
                true,
            ),
            (
                "([I)Ljava/lang/String;",
                vec![0x2a, 0xb8, hit[0], hit[1]],
                "Order.join(new int[0]).replaceFirst(\"^\\\\[I@[0-9a-f]+\", \"array\")",
                "arrayS/side;",
                true,
            ),
        ] {
            prefix.extend([0xba, site[0], site[1], 0, 0, 0xb0]);
            let method_descriptor = pool.utf8(descriptor.as_bytes());
            let bytes = build_classfile(
                &pool,
                class,
                object,
                code,
                bootstrap,
                &[MethodDef {
                    name: join,
                    descriptor: method_descriptor,
                    max_stack: 3,
                    max_locals: 2,
                    code: prefix,
                }],
                &[(handle, args.clone())],
            );
            let dir = TempDir::new("order");
            fs::write(dir.path().join("Order.class"), &bytes).unwrap();
            compile_java(dir.path(), "Side.java", side, None);
            let runner = format!(
                "class Runner {{ public static void main(String[] args) {{ System.out.println({invocation} + \"/\" + Side.events); }} }}"
            );
            compile_java(dir.path(), "Runner.java", &runner, None);
            assert_eq!(run_java(dir.path(), "Runner").trim(), expected);
            let report =
                recover_class_with_release(&bytes, "Order", 11, RecoveryEvidenceRequest::all());
            let member = find_method(&report, "join", descriptor);
            let body = recovered_body(member);
            if recoverable {
                assert_eq!(body.quality, Quality::Structured, "{}", body.text);
                compile_java(dir.path(), "Order.java", &report.text, None);
                assert_eq!(run_java(dir.path(), "Runner").trim(), expected);
            } else {
                assert_ne!(body.quality, Quality::Structured, "{}", body.text);
                assert!(body.text.contains("string conversion"), "{}", body.text);
            }
            assert_full_source_map_coverage(&bytes, member);
        }
    }
}

#[test]
fn cached_unary_primitive_identity_depends_on_the_source_target() {
    let dir = TempDir::new("unary-primitives");
    let class = compile_java(
        dir.path(),
        "Unary.java",
        r#"public class Unary {
        static String z(boolean v) { return "" + v; }
        static String f(float v) { return "" + v; }
        static String d(double v) { return "" + v; }
        static String i(int v) { return "" + v; }
        static String c(char v) { return "" + v; }
        static String j(long v) { return "" + v; }
        static String suffix(boolean v) { return v + "!"; }
        static String pair(boolean v, String s) { return v + s; }
    }"#,
        Some("17"),
    );
    compile_java(
        dir.path(),
        "Runner.java",
        r#"class Runner {
        static void check(String a, String b, String literal) {
            System.out.println(a + "/" + (a == b) + "/" + (a == literal));
        }
        public static void main(String[] args) {
            for (boolean v : new boolean[]{true, false}) check(Unary.z(v), Unary.z(v), v ? "true" : "false");
            for (float v : new float[]{Float.NaN, Float.POSITIVE_INFINITY, 0.5f}) check(Unary.f(v), Unary.f(v), "NaN");
            for (double v : new double[]{Double.NaN, Double.NEGATIVE_INFINITY, 0.25}) check(Unary.d(v), Unary.d(v), "NaN");
            check(Unary.i(1), Unary.i(1), "1");
            check(Unary.c('Q'), Unary.c('Q'), "Q");
            check(Unary.j(9L), Unary.j(9L), "9");
            check(Unary.suffix(true), Unary.suffix(true), "true!");
            check(Unary.pair(true, ""), Unary.pair(true, ""), "true");
        }
    }"#,
        Some("17"),
    );
    let expected = run_java(dir.path(), "Runner");
    assert!(expected.contains("true/true/true\nfalse/true/true\n"));
    assert_eq!(expected.matches("NaN/true/true\n").count(), 2);
    let bytes = fs::read(class).unwrap();
    for target in [SourceTarget::JAVA_8, SourceTarget::JAVA_17] {
        let report = recover_at_target(&bytes, "Unary", 17, target, RecoveryEvidenceRequest::all());
        for (name, parameters) in [
            ("z", "Z"),
            ("f", "F"),
            ("d", "D"),
            ("i", "I"),
            ("c", "C"),
            ("j", "J"),
            ("suffix", "Z"),
            ("pair", "ZLjava/lang/String;"),
        ] {
            let member = find_method(&report, name, &format!("({parameters})Ljava/lang/String;"));
            let body = recovered_body(member);
            if target == SourceTarget::JAVA_8 && matches!(name, "z" | "f" | "d") {
                assert_cached_unary_refusal(&bytes, member);
            } else {
                assert_eq!(body.quality, Quality::Structured, "{}", body.text);
            }
            assert_full_source_map_coverage(&bytes, member);
        }
        if target == SourceTarget::JAVA_17 {
            compile_java(dir.path(), "Unary.java", &report.text, Some("17"));
            assert_eq!(run_java(dir.path(), "Runner"), expected);
        }
    }
}

#[test]
fn eliminated_empty_operand_could_introduce_cached_unary_identity() {
    let mut pool = PoolBuilder::new();
    let name = pool.utf8(b"WithEmpty");
    let class = pool.class(name);
    let name = pool.utf8(b"java/lang/Object");
    let object = pool.class(name);
    let code = pool.utf8(b"Code");
    let bootstrap = pool.utf8(b"BootstrapMethods");
    let name = pool.utf8(b"java/lang/invoke/StringConcatFactory");
    let factory = pool.class(name);
    let concat = pool.utf8(b"makeConcatWithConstants");
    let descriptor = pool.utf8(b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;");
    let nat = pool.name_and_type(concat, descriptor);
    let method = pool.method_ref(factory, nat);
    let handle = pool.method_handle(6, method);
    let descriptor = pool.utf8(b"(ZLjava/lang/String;)Ljava/lang/String;");
    let nat = pool.name_and_type(concat, descriptor);
    let site = pool.invoke_dynamic(0, nat).to_be_bytes();
    let recipe = pool.utf8(b"\x01\x01");
    let recipe = pool.string(recipe);
    let empty = pool.utf8(b"");
    let empty = u8::try_from(pool.string(empty)).unwrap();
    let name = pool.utf8(b"join");
    let unary = "(Z)Ljava/lang/String;";
    let descriptor = pool.utf8(unary.as_bytes());
    let bytes = build_classfile(
        &pool,
        class,
        object,
        code,
        bootstrap,
        &[MethodDef {
            name,
            descriptor,
            max_stack: 2,
            max_locals: 1,
            code: vec![0x1a, 0x12, empty, 0xba, site[0], site[1], 0, 0, 0xb0],
        }],
        &[(handle, vec![recipe])],
    );
    let dir = TempDir::new("eliminated-empty");
    fs::write(dir.path().join("WithEmpty.class"), &bytes).unwrap();
    compile_java(
        dir.path(),
        "Runner.java",
        r#"class Runner {
        public static void main(String[] args) {
            String s = WithEmpty.join(true);
            System.out.println(s + "/" + (s == WithEmpty.join(true)) + "/" + (s == "true"));
        }
    }"#,
        Some("8"),
    );
    let expected = run_java(dir.path(), "Runner");
    assert_eq!(expected.trim(), "true/false/false");
    for target in [SourceTarget::JAVA_8, SourceTarget::JAVA_17] {
        let report = recover_at_target(
            &bytes,
            "WithEmpty",
            17,
            target,
            RecoveryEvidenceRequest::all(),
        );
        let member = find_method(&report, "join", unary);
        let body = recovered_body(member);
        if target == SourceTarget::JAVA_8 {
            assert_eq!(body.quality, Quality::Structured, "{}", body.text);
            compile_java(dir.path(), "WithEmpty.java", &report.text, Some("8"));
            assert_eq!(run_java(dir.path(), "Runner"), expected);
        } else {
            assert_cached_unary_refusal(&bytes, member);
        }
        assert_full_source_map_coverage(&bytes, member);
    }
}

#[test]
fn literal_only_indy_results_keep_their_physical_sites_instead_of_interning() {
    let mut pool = PoolBuilder::new();
    let name = pool.utf8(b"FreshText");
    let class = pool.class(name);
    let object_name = pool.utf8(b"java/lang/Object");
    let object = pool.class(object_name);
    let code = pool.utf8(b"Code");
    let bootstrap = pool.utf8(b"BootstrapMethods");
    let factory_name = pool.utf8(b"java/lang/invoke/StringConcatFactory");
    let factory = pool.class(factory_name);
    let concat = pool.utf8(b"makeConcatWithConstants");
    let descriptor = pool.utf8(b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;");
    let nat = pool.name_and_type(concat, descriptor);
    let method = pool.method_ref(factory, nat);
    let handle = pool.method_handle(6, method);
    let text = pool.utf8(b"left");
    let left = pool.string(text);
    let placeholder = pool.utf8(b"\x01");
    let dynamic = pool.string(placeholder);
    let unary = pool.utf8(b"(Ljava/lang/String;)Ljava/lang/String;");
    let nullary = pool.utf8(b"()Ljava/lang/String;");
    let only_nat = pool.name_and_type(concat, unary);
    let zero_nat = pool.name_and_type(concat, nullary);
    let only_site = pool.invoke_dynamic(0, only_nat).to_be_bytes();
    let zero_site = pool.invoke_dynamic(1, zero_nat).to_be_bytes();
    let only = pool.utf8(b"only");
    let zero = pool.utf8(b"zero");
    let bytes = build_classfile(
        &pool,
        class,
        object,
        code,
        bootstrap,
        &[
            MethodDef {
                name: only,
                descriptor: nullary,
                max_stack: 1,
                max_locals: 0,
                code: vec![
                    0x12,
                    u8::try_from(left).unwrap(),
                    0xba,
                    only_site[0],
                    only_site[1],
                    0,
                    0,
                    0xb0,
                ],
            },
            MethodDef {
                name: zero,
                descriptor: nullary,
                max_stack: 1,
                max_locals: 0,
                code: vec![0xba, zero_site[0], zero_site[1], 0, 0, 0xb0],
            },
        ],
        &[(handle, vec![dynamic]), (handle, vec![left])],
    );
    let dir = TempDir::new("identity");
    fs::write(dir.path().join("FreshText.class"), &bytes).unwrap();
    compile_java(
        dir.path(),
        "Runner.java",
        r#"public class Runner {
        public static void main(String[] args) {
            String only = FreshText.only(), zero = FreshText.zero();
            System.out.println(only + "/" + zero);
            if (Runtime.version().feature() == 23 && (only == "left" || only == FreshText.only()
                    || zero == "left" || zero == FreshText.zero())) throw new AssertionError();
        }
    }"#,
        None,
    );
    assert_eq!(run_java(dir.path(), "Runner").trim(), "left/left");
    let report =
        recover_class_with_release(&bytes, "FreshText", 11, RecoveryEvidenceRequest::all());
    for name in ["only", "zero"] {
        let member = find_method(&report, name, "()Ljava/lang/String;");
        let body = recovered_body(member);
        assert_ne!(body.quality, Quality::Structured, "{}", body.text);
        assert!(body.text.contains("constant expression"), "{}", body.text);
        assert!(body.lambdas.is_empty());
        assert!(body.proof_obligations.iter().any(|proof| {
            proof
                .reason
                .contains("StringConcatFactory bootstrap shape and stack arity")
        }));
        assert_full_source_map_coverage(&bytes, member);
    }
}

#[test]
fn invalid_string_concat_factory_shapes_preserve_a04_refusal_and_respect_cancellation() {
    let mut pool = PoolBuilder::new();
    let this_name = pool.utf8(b"BadConcatBox");
    let this_class = pool.class(this_name);
    let obj_name = pool.utf8(b"java/lang/Object");
    let obj_class = pool.class(obj_name);
    let code_attr = pool.utf8(b"Code");
    let bsm_attr = pool.utf8(b"BootstrapMethods");

    let scf_name = pool.utf8(b"java/lang/invoke/StringConcatFactory");
    let scf_class = pool.class(scf_name);
    let mcwc_name = pool.utf8(b"makeConcatWithConstants");
    let mcwc_desc = pool.utf8(
        b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;",
    );
    let mcwc_nat = pool.name_and_type(mcwc_name, mcwc_desc);
    let mcwc_ref = pool.method_ref(scf_class, mcwc_nat);
    let mcwc_handle = pool.method_handle(6, mcwc_ref);

    let mc_name = pool.utf8(b"makeConcat");
    let mc_desc = pool.utf8(
        b"(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;",
    );
    let mc_nat = pool.name_and_type(mc_name, mc_desc);
    let mc_ref = pool.method_ref(scf_class, mc_nat);
    let mc_handle = pool.method_handle(6, mc_ref);

    let recipe_u0002_u = pool.utf8(b"\x01\x02");
    let recipe_u0002 = pool.string(recipe_u0002_u);
    let recipe_ok_u = pool.utf8(b"\x01/\x01");
    let recipe_ok = pool.string(recipe_ok_u);
    let extra_const_u = pool.utf8(b"extra");
    let extra_const = pool.string(extra_const_u);
    let recipe_mismatch_u = pool.utf8(b"\x01");
    let recipe_mismatch = pool.string(recipe_mismatch_u);

    let one_str_desc = pool.utf8(b"(Ljava/lang/String;)Ljava/lang/String;");
    let two_str_desc = pool.utf8(b"(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;");

    // BSM 0: recipe contains U+0002 (no extra arg)
    // BSM 1: extra BSM arg beyond recipe
    // BSM 2: placeholder count mismatch (1 placeholder for 2 stack operands)
    // BSM 3: makeConcat with non-empty BSM args
    let m0_name = pool.utf8(b"hasU0002");
    let m0_nat = pool.name_and_type(mcwc_name, one_str_desc);
    let m0_site = pool.invoke_dynamic(0, m0_nat);
    let m1_name = pool.utf8(b"extraBsmArg");
    let m1_nat = pool.name_and_type(mcwc_name, two_str_desc);
    let m1_site = pool.invoke_dynamic(1, m1_nat);
    let m2_name = pool.utf8(b"placeholderMismatch");
    let m2_nat = pool.name_and_type(mcwc_name, two_str_desc);
    let m2_site = pool.invoke_dynamic(2, m2_nat);
    let m3_name = pool.utf8(b"makeConcatWithArg");
    let m3_nat = pool.name_and_type(mc_name, one_str_desc);
    let m3_site = pool.invoke_dynamic(3, m3_nat);

    let indy_code = |prefix: &[u8], cp: u16| {
        let mut c = prefix.to_vec();
        c.push(0xba);
        c.extend_from_slice(&cp.to_be_bytes());
        c.extend_from_slice(&[0x00, 0x00, 0xb0]);
        c
    };

    let bytes = build_classfile(
        &pool,
        this_class,
        obj_class,
        code_attr,
        bsm_attr,
        &[
            MethodDef {
                name: m0_name,
                descriptor: one_str_desc,
                max_stack: 1,
                max_locals: 1,
                code: indy_code(&[0x2a], m0_site),
            },
            MethodDef {
                name: m1_name,
                descriptor: two_str_desc,
                max_stack: 2,
                max_locals: 2,
                code: indy_code(&[0x2a, 0x2b], m1_site),
            },
            MethodDef {
                name: m2_name,
                descriptor: two_str_desc,
                max_stack: 2,
                max_locals: 2,
                code: indy_code(&[0x2a, 0x2b], m2_site),
            },
            MethodDef {
                name: m3_name,
                descriptor: one_str_desc,
                max_stack: 1,
                max_locals: 1,
                code: indy_code(&[0x2a], m3_site),
            },
        ],
        &[
            (mcwc_handle, vec![recipe_u0002]),
            (mcwc_handle, vec![recipe_ok, extra_const]),
            (mcwc_handle, vec![recipe_mismatch]),
            (mc_handle, vec![extra_const]),
        ],
    );

    let report =
        recover_class_with_release(&bytes, "BadConcatBox", 11, RecoveryEvidenceRequest::all());
    for (name, desc) in [
        ("hasU0002", "(Ljava/lang/String;)Ljava/lang/String;"),
        (
            "extraBsmArg",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        ),
        (
            "placeholderMismatch",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
        ),
        (
            "makeConcatWithArg",
            "(Ljava/lang/String;)Ljava/lang/String;",
        ),
    ] {
        let body = recovered_body(find_method(&report, name, desc));
        assert_ne!(
            body.quality,
            Quality::Structured,
            "{name} must stay refused, got:\n{}",
            body.text
        );
        assert!(
            body.lambdas.len() == 1
                && !body.lambdas[0].presented()
                && body.lambdas[0]
                    .refusal
                    .as_ref()
                    .is_some_and(|r| r.code == "jre_lambda_bootstrap"),
            "{name} must record A04 jre_lambda_bootstrap refusal, got {:?}",
            body.lambdas
        );
        assert!(
            !body.text.contains("->") && !body.text.contains("::"),
            "{name} must never be written as lambda:\n{}",
            body.text
        );
    }

    // Pre-cancelled budget stops cleanly without claiming completion.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut cancelled_budget = Budget::with_cancellation_token(Limits::default(), cancel);
    let mut open_budget = task_budget(&[]).expect("open budget");
    let engine = Engine::new();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes), &mut open_budget)
        .expect("open");
    let req = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("BadConcatBox"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 11,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    let stopped = engine.class_source(slice::from_ref(&snapshot), &req, &mut cancelled_budget);
    assert!(
        matches!(
            stopped,
            Ok(OperationOutcome::Incomplete(ref c)) if matches!(c.execution, ExecutionReport::Cancelled { .. })
        ) || matches!(
            stopped,
            Ok(OperationOutcome::Performed(ref r)) if matches!(r.execution, ExecutionReport::Cancelled { .. })
        ) || matches!(stopped, Err(jarde_reader::error::Error::Cancelled { .. })),
        "expected Cancelled stop, got {stopped:?}"
    );
}
