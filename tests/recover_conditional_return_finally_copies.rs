//! A conditional return and fallthrough share the same physical cleanup copies.
//! Complete-source compilation and unchanged-driver execution are separate gates.
use jarde::*;
use std::slice;

const LEGS: &[(&str, &[u8])] = &[
    (
        "javac23 --release8",
        include_bytes!(
            "fixtures/recover-conditional-return-finally-copies/v8/LooplessFinally.class"
        ),
    ),
    (
        "javac8",
        include_bytes!(
            "fixtures/recover-conditional-return-finally-copies/v8-javac8/LooplessFinally.class"
        ),
    ),
];

fn source(bytes: &[u8]) -> ClassSourceReport {
    source_named(bytes, "LooplessFinally")
}

/// The whole public class-source path over one compiled class, as a caller drives it.
fn source_named(bytes: &[u8], class: &str) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    match engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("one frozen physical class must be selected: {other:?}"),
    }
}

fn body(source: &ClassSourceReport) -> (&ClassSourceMethod, &RecoveryReport) {
    method(source, "loopless", "([I)I")
}

/// The one recovered method a variant is about, with its own recovery report.
fn method<'a>(
    source: &'a ClassSourceReport,
    name: &str,
    descriptor: &str,
) -> (&'a ClassSourceMethod, &'a RecoveryReport) {
    let method = source
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("the physical method {name} is retained"));
    assert_eq!(method.item.descriptor.raw().0, descriptor.as_bytes());
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!(
            "the physical method must retain its report: {:?}",
            method.outcome
        )
    };
    (method, report)
}

#[test]
fn conditional_return_and_fallthrough_keep_one_structured_finally() {
    for (leg, bytes) in LEGS {
        let source = source(bytes);
        let (_, body) = body(&source);
        assert!(!body.text.contains("@bytecode"), "{leg}: {}", body.text);
        assert!(body.text.contains("try {"), "{leg}: {}", body.text);
        assert!(body.text.contains("finally {"), "{leg}: {}", body.text);
        assert_eq!(
            body.text.matches("println(\"f\")").count(),
            1,
            "{leg}: {}",
            body.text
        );
        assert!(body.text.contains("return -1;"), "{leg}: {}", body.text);
        let returned = body
            .text
            .find("return ")
            .expect("the conditional return is retained");
        let cleanup = body.text.find("finally {").unwrap();
        assert!(returned < cleanup, "{leg}: {}", body.text);
        assert_eq!(body.content, RecoveryContent::ContainsStatements);
        assert_eq!(source.methods.len(), 2, "all physical methods remain");
    }
}

#[test]
fn conditional_finally_keeps_all_three_copy_and_value_origins() {
    for (leg, bytes) in LEGS {
        let source = source(bytes);
        let (method, body) = body(&source);
        assert!(
            body.fields
                .iter()
                .any(|f| f.bci == 12 && f.access == "read" && f.presented),
            "{leg}: {}",
            body.text
        );
        for bci in [
            0, 1, 2, 5, 6, 7, 8, 9, 12, 15, 16, 19, 21, 24, 25, 26, 29, 31, 34, 37, 38, 41, 43, 46,
            47, 48, 49,
        ] {
            assert!(
                !body.source_map.direct_of_bci(bci).is_empty()
                    || !body.source_map.derived_of_bci(bci).is_empty(),
                "{leg}: missing physical {bci}: {:?}",
                body.source_map.segments()
            );
        }
        assert!(
            body.source_map
                .segments()
                .iter()
                .flat_map(|s| std::iter::once(s.origin().primary()).chain(s.origin().derived()))
                .all(|origin| origin.method() == Some(&method.item.identity))
        );
    }
}

const DRIVER: &str = include_str!(
    "fixtures/recover-conditional-return-finally-copies/LooplessFinallyContractProbe.java"
);
const EXPECTED: &str =
    include_str!("fixtures/recover-conditional-return-finally-copies/contract.stdout");

struct Scratch(std::path::PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        // Failed artifacts can be exported explicitly; routine scratch is always removed.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn command(command: &mut std::process::Command) -> std::process::Output {
    let output = command.output().expect("installed JDK command starts");
    assert!(
        output.status.success(),
        "{command:?}: status={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
#[ignore = "needs installed javac --release 8 and java; compiles whole untouched class"]
fn whole_loopless_finally_preserves_cleanup_completion_contract() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-cleanup-contract-{}-{stamp}",
        std::process::id()
    )));
    std::fs::create_dir(&scratch.0).unwrap();
    let export = std::env::var_os("JARDE_CLEANUP_CONTRACT_EVIDENCE").map(std::path::PathBuf::from);
    if let Some(path) = &export {
        // Never overwrite a prior evidence run.
        std::fs::create_dir(path)
            .expect("evidence destination must not already exist; parent must exist");
    }
    for (index, (leg, bytes)) in LEGS.iter().enumerate() {
        let report = source(bytes);
        assert_eq!(
            report.methods.len(),
            2,
            "{leg}: retain every physical method"
        );
        assert!(!report.text.contains("@bytecode"), "{leg}: {}", report.text);
        for (side, recovered) in [("original", false), ("recovered", true)] {
            let dir = export
                .as_ref()
                .unwrap_or(&scratch.0)
                .join(format!("leg{index}-{side}"));
            std::fs::create_dir(&dir).unwrap();
            let empty = dir.join("empty-sourcepath");
            std::fs::create_dir(&empty).unwrap();
            let driver = dir.join("LooplessFinallyContractProbe.java");
            std::fs::write(&driver, DRIVER).unwrap();
            let mut javac = std::process::Command::new("javac");
            javac
                .args(["--release", "8", "-g:none", "-proc:none"])
                .arg("-classpath")
                .arg(&dir)
                .arg("-sourcepath")
                .arg(&empty)
                .arg("-d")
                .arg(&dir);
            if recovered {
                let target = dir.join("LooplessFinally.java");
                std::fs::write(&target, &report.text).unwrap();
                javac.arg(target);
            } else {
                std::fs::write(dir.join("LooplessFinally.class"), bytes).unwrap();
            }
            javac.arg(&driver);
            // Preserve input and complete generated text before invoking javac, including on
            // failure when the caller chose an evidence directory.
            std::fs::write(dir.join("input.class"), bytes).unwrap();
            std::fs::write(dir.join("Engine.java.txt"), &report.text).unwrap();
            let compile = command(&mut javac);
            let run = command(
                std::process::Command::new("java")
                    .arg("-Xverify:all")
                    .arg("-cp")
                    .arg(&dir)
                    .arg("LooplessFinallyContractProbe"),
            );
            if let Some(path) = &export {
                let evidence = path.join(format!("leg{index}-{side}"));
                std::fs::write(evidence.join("input.class"), bytes).unwrap();
                std::fs::write(evidence.join("Engine.java"), &report.text).unwrap();
                std::fs::write(evidence.join("Probe.java"), DRIVER).unwrap();
                std::fs::write(evidence.join("compile.stdout"), &compile.stdout).unwrap();
                std::fs::write(evidence.join("compile.stderr"), &compile.stderr).unwrap();
                std::fs::write(evidence.join("run.stdout"), &run.stdout).unwrap();
                std::fs::write(evidence.join("run.stderr"), &run.stderr).unwrap();
            }
            assert!(run.stderr.is_empty(), "{leg}/{side}: unexpected stderr");
            assert_eq!(run.stdout, EXPECTED.as_bytes(), "{leg}/{side}");
        }
    }
}

/// One generated morph of the conditional-return shape. The proof under test reads no name,
/// constant, slot or BCI, so the same structure must survive a renamed class, field, method,
/// parameter and literal; other slots through an extra parameter; and a lead statement that moves
/// the protected range and every BCI after it — one axis at a time and all of them together. The
/// sources are compiled by the toolchain `javac` here; the bytes are this test's own provenance,
/// never a frozen sample.
struct Variant {
    label: &'static str,
    class: &'static str,
    field: &'static str,
    method: &'static str,
    /// The `Class` literals of the parameters after `int[]`, and the matching call arguments.
    extra_parameter_types: &'static str,
    extra_arguments: &'static str,
    descriptor: &'static str,
    /// What each of the three cleanup copies prints.
    cleanup_literal: &'static str,
    /// The slot the compiler keeps the pending return in, and the local the recovery names it.
    saved_slot: u8,
    /// The field the early return saves, as the recovery spells its owner.
    saved_value: &'static str,
    /// What the method returns when the condition is false and the body completes.
    fallthrough_result: &'static str,
    /// The lead statement that moves the protected range, when the variant has one.
    lead: Option<&'static str>,
    source: &'static str,
}

const RENAMED_SOURCE: &str = r#"public class RenamedGuard {
    static int state;
    static int pick(int[] items) {
        try {
            if (items.length > 0 && items[0] == 7) return state;
        } finally {
            System.out.println("released");
        }
        return -5;
    }
}"#;
const SLOTS_SOURCE: &str = r#"public class SlotsGuard {
    static int value;
    static int slots(int[] xs, int k) {
        try {
            if (xs.length > 0 && xs[0] == 3) return value;
        } finally {
            System.out.println("cleanup");
        }
        return -1;
    }
}"#;
const LEAD_SOURCE: &str = r#"public class LeadGuard {
    static int state;
    static int lead(int[] items) {
        state = 3000;
        try {
            if (items.length > 0 && items[0] == 7) return state;
        } finally {
            System.out.println("released");
        }
        return -5;
    }
}"#;
const COMBINED_SOURCE: &str = r#"public class CombinedGuard {
    static int state;
    static int combined(int[] items, int k) {
        state = 3000;
        try {
            if (items.length > 1 && items[1] == 7) return state;
        } finally {
            System.out.println("released");
        }
        return -5;
    }
}"#;
/// The store that keeps the pending return lands in a wide slot, and the table protects that
/// store with a second row: outside the one-row certificate, a documented fallback.
const WIDE_SLOT_SOURCE: &str = r#"public class WideGuard {
    static int value;
    static int wide(int[] xs, int k, long w) {
        try {
            if (xs.length > 0 && xs[0] == 3) return value;
        } finally {
            System.out.println("cleanup");
        }
        return -1;
    }
}"#;

const VARIANTS: &[Variant] = &[
    Variant {
        label: "renamed",
        class: "RenamedGuard",
        field: "state",
        method: "pick",
        extra_parameter_types: "",
        extra_arguments: "",
        descriptor: "([I)I",
        cleanup_literal: "released",
        saved_slot: 1,
        saved_value: "RenamedGuard.state",
        fallthrough_result: "-5",
        lead: None,
        source: RENAMED_SOURCE,
    },
    Variant {
        label: "slots",
        class: "SlotsGuard",
        field: "value",
        method: "slots",
        extra_parameter_types: ", int.class",
        extra_arguments: ", 5",
        descriptor: "([II)I",
        cleanup_literal: "cleanup",
        saved_slot: 2,
        saved_value: "SlotsGuard.value",
        fallthrough_result: "-1",
        lead: None,
        source: SLOTS_SOURCE,
    },
    Variant {
        label: "lead",
        class: "LeadGuard",
        field: "state",
        method: "lead",
        extra_parameter_types: "",
        extra_arguments: "",
        descriptor: "([I)I",
        cleanup_literal: "released",
        saved_slot: 1,
        saved_value: "LeadGuard.state",
        fallthrough_result: "-5",
        lead: Some("state = 3000;"),
        source: LEAD_SOURCE,
    },
    Variant {
        label: "combined",
        class: "CombinedGuard",
        field: "state",
        method: "combined",
        extra_parameter_types: ", int.class",
        extra_arguments: ", 5",
        descriptor: "([II)I",
        cleanup_literal: "released",
        saved_slot: 2,
        saved_value: "CombinedGuard.state",
        fallthrough_result: "-5",
        lead: Some("state = 3000;"),
        source: COMBINED_SOURCE,
    },
];

fn compile_variant(label: &str, source: &str) -> Vec<u8> {
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "jarde-conditional-morph-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    std::fs::create_dir(&scratch.0).unwrap();
    let name = source
        .split_once("class ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .expect("the source states its class");
    std::fs::write(scratch.0.join(format!("{name}.java")), source).unwrap();
    let compiled = command(
        std::process::Command::new("javac")
            .args(["--release", "8", "-g:none", "-Xlint:-options", "-proc:none"])
            .arg(scratch.0.join(format!("{name}.java"))),
    );
    assert!(
        compiled.stderr.is_empty(),
        "{label}: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    std::fs::read(scratch.0.join(format!("{name}.class"))).unwrap()
}

#[test]
fn generated_morphs_keep_one_structured_finally_through_the_public_engine() {
    // The lowest field read of a body: with a lead the whole protected range, and every
    // instruction after it, starts later than in the same shape without one.
    let lowest_read = |body: &RecoveryReport| {
        body.fields
            .iter()
            .filter(|field| field.access == "read" && field.presented)
            .map(|field| field.bci)
            .min()
            .unwrap_or_else(|| panic!("the body presents its field reads: {}", body.text))
    };
    let mut lowest_reads = Vec::new();
    for variant in VARIANTS {
        let label = variant.label;
        let report = source_named(&compile_variant(label, variant.source), variant.class);
        assert_eq!(
            report.methods.len(),
            2,
            "{label}: all physical methods remain"
        );
        assert!(
            !report.text.contains("@bytecode"),
            "{label}: {}",
            report.text
        );
        let (_, body) = method(&report, variant.method, variant.descriptor);
        assert_eq!(body.content, RecoveryContent::ContainsStatements, "{label}");
        assert!(body.text.contains("try {"), "{label}: {}", body.text);
        let statement = body.text.find("try {").unwrap();
        let cleanup = body
            .text
            .find("finally {")
            .unwrap_or_else(|| panic!("{label}: {}", body.text));
        let call = format!("println(\"{}\");", variant.cleanup_literal);
        assert_eq!(
            body.text.matches(&call).count(),
            1,
            "{label}: {}",
            body.text
        );
        // The early return keeps its value in a local of the saved slot and returns that local
        // inside the `try`, before the `finally`.
        let saved = body
            .text
            .find(&format!(
                "int local{} = {}",
                variant.saved_slot, variant.saved_value
            ))
            .unwrap_or_else(|| panic!("{label}: the saved value is retained: {}", body.text));
        let returned = body.text[saved..cleanup]
            .find(&format!("return local{};", variant.saved_slot))
            .map(|at| saved + at)
            .unwrap_or_else(|| panic!("{label}: the early return is retained: {}", body.text));
        assert!(
            statement < saved && saved < returned && returned < cleanup,
            "{label}: {}",
            body.text
        );
        if let Some(lead) = variant.lead {
            let lead = body
                .text
                .find(lead)
                .unwrap_or_else(|| panic!("{label}: {}", body.text));
            assert!(lead < statement, "{label}: {}", body.text);
        }
        lowest_reads.push((label, lowest_read(body)));
    }
    let read_of = |label: &str| {
        lowest_reads
            .iter()
            .find(|(name, _)| *name == label)
            .map(|(_, bci)| *bci)
            .unwrap()
    };
    assert!(
        read_of("lead") > read_of("renamed") && read_of("combined") > read_of("slots"),
        "a lead moves the protected range: {lowest_reads:?}"
    );
}

/// The one-row certificate does not reach a binding store the table protects with a second row.
/// The Engine then keeps the honest fallback for the method instead of presenting a `finally`.
#[test]
fn a_self_protected_binding_store_keeps_the_public_fallback() {
    let report = source_named(&compile_variant("wide-slot", WIDE_SLOT_SOURCE), "WideGuard");
    let (_, body) = method(&report, "wide", "([IIJ)I");
    assert!(!body.text.contains("finally {"), "{}", body.text);
    assert_ne!(
        body.content,
        RecoveryContent::ContainsStatements,
        "{}",
        body.text
    );
}

/// Appends one `String` constant to a class's pool and returns the grown class, the new index
/// and where the pool ends, so a cleanup copy can be retargeted to a different literal while the
/// class stays verifiable.
fn appended_string_constant(class: &[u8], text: u8) -> (Vec<u8>, u16, usize) {
    let count = u16::from_be_bytes([class[8], class[9]]);
    let mut at = 10;
    for _ in 1..count {
        match class[at] {
            1 => at += 3 + usize::from(u16::from_be_bytes([class[at + 1], class[at + 2]])),
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => at += 5,
            5 | 6 => at += 9,
            7 | 8 | 16 | 19 | 20 => at += 3,
            15 => at += 4,
            other => panic!("unsupported constant tag {other}"),
        }
    }
    let index = count + 1;
    assert!(index <= 255, "the retargeted ldc stays a one-byte index");
    let mut grown = class[..at].to_vec();
    grown.extend_from_slice(&[
        1,
        0,
        1,
        text,
        8,
        count.to_be_bytes()[0],
        count.to_be_bytes()[1],
    ]);
    grown.extend_from_slice(&class[at..]);
    grown[8..10].copy_from_slice(&(count + 2).to_be_bytes());
    (grown, index, at + 6)
}

/// Points the fallthrough copy's `ldc` at another string: the three cleanups no longer agree,
/// and no `finally` may be claimed over them.
fn divergent_fallthrough_copy(class: &[u8]) -> Vec<u8> {
    let (mut grown, index, pool_end) = appended_string_constant(class, b'x');
    let code = &grown[pool_end..];
    let copies: Vec<usize> = code
        .windows(8)
        .enumerate()
        .filter_map(|(at, window)| {
            (window[0] == 0xb2 && window[3] == 0x12 && window[5] == 0xb6).then_some(at)
        })
        .collect();
    let [_, fallthrough, _] = copies.as_slice() else {
        panic!("three `getstatic; ldc; invokevirtual` copies: {copies:?}");
    };
    grown[pool_end + fallthrough + 4] = u8::try_from(index).unwrap();
    grown
}

#[test]
fn a_fallthrough_copy_that_differs_from_the_other_copies_is_not_a_finally() {
    let variant = &VARIANTS[VARIANTS.len() - 1];
    let class = compile_variant(variant.label, variant.source);
    let report = source_named(&divergent_fallthrough_copy(&class), variant.class);
    let (_, body) = method(&report, variant.method, variant.descriptor);
    assert!(!body.text.contains("finally {"), "{}", body.text);
    assert_ne!(
        body.content,
        RecoveryContent::ContainsStatements,
        "{}",
        body.text
    );
}

const PROBE: &str = r#"import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.lang.reflect.*;

public final class MorphProbe {
    static final class ObservedOut extends PrintStream {
        final StringBuilder events;
        final RuntimeException failure;
        int calls;
        ObservedOut(StringBuilder events, RuntimeException failure) {
            super(new ByteArrayOutputStream());
            this.events = events;
            this.failure = failure;
        }
        @Override public void println(String text) {
            events.append("cleanup,");
            calls++;
            try {
                marker.setInt(null, 99);
            } catch (Exception e) {
                throw new AssertionError(e);
            }
            if (failure != null) throw failure;
        }
    }

    static Field marker;

    static void check(String name, int[] xs, boolean fail) throws Exception {
        StringBuilder events = new StringBuilder("before,");
        RuntimeException cause = new RuntimeException("existing-cause");
        RuntimeException previous = new RuntimeException("existing-suppressed");
        RuntimeException cleanup = new RuntimeException("cleanup", cause);
        cleanup.addSuppressed(previous);
        ObservedOut observed = new ObservedOut(events, fail ? cleanup : null);
        PrintStream saved = System.out;
        Throwable thrown = null;
        Object result = null;
        marker.setInt(null, 3000);
        Method method = Class.forName("__CLASS__").getDeclaredMethod(
            "__METHOD__", int[].class__TYPES__);
        method.setAccessible(true);
        try {
            System.setOut(observed);
            result = method.invoke(null, (Object) xs__ARGS__);
            events.append("returned,");
        } catch (InvocationTargetException failure) {
            thrown = failure.getCause();
            events.append("thrown,");
        } finally {
            System.setOut(saved);
            events.append("after");
        }
        String thrownText;
        if (thrown == null) {
            thrownText = "none";
        } else if (thrown == cleanup) {
            thrownText = "cleanup;suppressed="
                + (thrown.getSuppressed().length == 1 && thrown.getSuppressed()[0] == previous
                    ? "existing" : "changed")
                + ";cause=" + (thrown.getCause() == cause ? "existing" : "changed");
        } else {
            thrownText = thrown.getClass().getName() + ";suppressed=" + thrown.getSuppressed().length;
        }
        System.out.println(name + ":result=" + result + ";value=" + marker.getInt(null)
            + ";calls=" + observed.calls + ";events=" + events + ";throw=" + thrownText);
    }

    public static void main(String[] args) throws Exception {
        marker = Class.forName("__CLASS__").getDeclaredField("__FIELD__");
        marker.setAccessible(true);
        int[][] inputs = { {}, {3}, {7}, {0, 7}, {3, 7}, null };
        for (int i = 0; i < inputs.length; i++) {
            check("input" + i, inputs[i], false);
            check("input" + i + "-cleanup", inputs[i], true);
        }
    }
}"#;

/// Compiles one leg — the original class, or the Engine's whole-class source — with the same
/// driver and returns what the run printed.
fn run_leg(
    root: &std::path::Path,
    side: &str,
    variant: &Variant,
    class: Option<&[u8]>,
    recovered: Option<&str>,
) -> Vec<u8> {
    let dir = root.join(side);
    std::fs::create_dir(&dir).unwrap();
    let empty = dir.join("empty-sourcepath");
    std::fs::create_dir(&empty).unwrap();
    let driver = PROBE
        .replace("__CLASS__", variant.class)
        .replace("__METHOD__", variant.method)
        .replace("__FIELD__", variant.field)
        .replace("__TYPES__", variant.extra_parameter_types)
        .replace("__ARGS__", variant.extra_arguments);
    std::fs::write(dir.join("MorphProbe.java"), &driver).unwrap();
    let mut javac = std::process::Command::new("javac");
    javac
        .args(["--release", "8", "-g:none", "-proc:none", "-Xlint:-options"])
        .arg("-classpath")
        .arg(&dir)
        .arg("-sourcepath")
        .arg(&empty)
        .arg("-d")
        .arg(&dir);
    match (class, recovered) {
        (Some(bytes), _) => {
            std::fs::write(dir.join(format!("{}.class", variant.class)), bytes).unwrap()
        }
        (None, Some(text)) => {
            std::fs::write(dir.join(format!("{}.java", variant.class)), text).unwrap();
            javac.arg(dir.join(format!("{}.java", variant.class)));
        }
        _ => unreachable!("one leg names exactly one input"),
    }
    javac.arg(dir.join("MorphProbe.java"));
    command(&mut javac);
    let run = command(
        std::process::Command::new("java")
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(&dir)
            .arg("MorphProbe"),
    );
    assert!(
        run.stderr.is_empty(),
        "{}/{}: unexpected stderr",
        variant.label,
        side
    );
    run.stdout
}

#[test]
#[ignore = "needs installed javac --release 8 and java; recompiles whole generated classes"]
fn generated_morphs_recompile_and_run_like_their_originals() {
    for variant in VARIANTS {
        let class = compile_variant(variant.label, variant.source);
        let report = source_named(&class, variant.class);
        let root = std::env::temp_dir().join(format!(
            "jarde-conditional-morph-run-{}-{}-{}",
            variant.label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let scratch = Scratch(root.clone());
        std::fs::create_dir(&scratch.0).unwrap();
        let original = run_leg(&root, "original", variant, Some(&class), None);
        let recovered = run_leg(&root, "recovered", variant, None, Some(&report.text));
        let text = String::from_utf8(original.clone()).unwrap();
        // The run exercises the early return, the fallthrough and the body failure, each with a
        // completing and a throwing cleanup. The marker field is 3000 before every call and 99
        // after the cleanup ran, so an early return still hands back the 3000 it saved.
        for expected in [
            "result=3000;value=99;calls=1;events=before,cleanup,returned,after;throw=none".to_owned(),
            format!(
                "result={};value=99;calls=1;events=before,cleanup,returned,after;throw=none",
                variant.fallthrough_result
            ),
            "calls=1;events=before,cleanup,thrown,after;throw=cleanup;suppressed=existing;cause=existing".to_owned(),
            "calls=1;events=before,cleanup,thrown,after;throw=java.lang.NullPointerException;suppressed=0".to_owned(),
        ] {
            assert!(text.contains(&expected), "{}: {text}", variant.label);
        }
        assert_eq!(text.lines().count(), 12, "{}: {text}", variant.label);
        assert_eq!(
            original, recovered,
            "{}: original and recovered runs differ",
            variant.label
        );
    }
}
