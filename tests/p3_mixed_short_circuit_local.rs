//! Complete-class Java 8 replay for a mixed short-circuit Boolean local.

use jarde::*;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

const CLASS: &[u8] = include_bytes!(
    "fixtures/p3-conditional-values/mixed-short-circuit-local/MixedBooleanLocal.class"
);
const SOURCE: &str =
    include_str!("fixtures/p3-conditional-values/mixed-short-circuit-local/MixedBooleanLocal.java");
const RUNNER: &str =
    include_str!("fixtures/p3-conditional-values/mixed-short-circuit-local/Runner.java");
const EXPECTED: &str = include_str!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/mixed-short-circuit-local/original-run.txt"
);
const CONTROLS: &[u8] = include_bytes!(
    "fixtures/p3-conditional-values/mixed-short-circuit-local-controls/MixedLocalControls.class"
);
const CONTROL_SOURCE: &str = include_str!(
    "fixtures/p3-conditional-values/mixed-short-circuit-local-controls/MixedLocalControls.java"
);
const CONTROL_RUNNER: &str = include_str!(
    "fixtures/p3-conditional-values/mixed-short-circuit-local-controls/ControlRunner.java"
);
/// `ControlRunner` against the frozen control class: the numeric local answers an int, the
/// rewritten and duplicated locals answer the stored test, and the guarded local survives.
const CONTROL_EXPECTED: &str = "2\nfalse\ntrue\ntrue\n";

/// Every BCI a quoted body names on its `@bytecode` lines, as whole integer tokens, repeated
/// as often as the body names them.
fn quoted_bcis(text: &str) -> Vec<u32> {
    let mut bcis = text
        .lines()
        .filter_map(|line| line.split("@bytecode").nth(1))
        .flat_map(|rest| rest.split_whitespace())
        .map(|token| token.parse::<u32>().expect("a quoted BCI is an integer"))
        .collect::<Vec<_>>();
    bcis.sort_unstable();
    bcis
}

/// A refused candidate: its complete current region is quoted, exactly over the instruction
/// starts `candidate` (each origin once), every candidate instruction keeps a visible source,
/// nothing declares the local, and the refusal is stated by rule `code` (when one owns the
/// boundary) and by `diagnostic` in the quoted region.
fn assert_refused_candidate(
    source: &ClassSourceReport,
    name: &str,
    candidate: &[u32],
    code: Option<&str>,
    diagnostic: &str,
) {
    let report = recovered_report(source, name);
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Fallback,
        "{name}: {}",
        report.text
    );
    assert_eq!(
        report.representation,
        Representation::Mixed,
        "{name}: {}",
        report.text
    );
    assert_eq!(
        quoted_bcis(&report.text),
        candidate,
        "{name}: {}",
        report.text
    );
    // The refusal carries a rule code when one owns the boundary, and otherwise only the quoted
    // region's own reason: no rule claims a diagnosis the run did not make.
    match code {
        Some(code) => assert!(
            report.fallbacks.contains(&code),
            "{name}: expected rule `{code}`, got {:?}:\n{}",
            report.fallbacks,
            report.text
        ),
        None => assert!(
            report.fallbacks.is_empty(),
            "{name}: unexpected rules {:?}:\n{}",
            report.fallbacks,
            report.text
        ),
    }
    assert!(
        report.text.contains(diagnostic),
        "{name}: expected `{diagnostic}`:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("boolean local"),
        "{name} declares a local from an unproved graph: {}",
        report.text
    );
    for bci in candidate {
        assert!(
            !report.source_map.of_bci(*bci).is_empty() && !report.text_of_bci(*bci).is_empty(),
            "{name}: BCI {bci} has no visible source: {}",
            report.text
        );
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("jarde-mixed-local-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).expect("scratch directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn opened_with(class: &[u8], name: &str) -> (ArtifactSnapshot, ClassSourceRequest) {
    let mut budget = task_budget(&[]).expect("bounded default budget");
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(class.to_vec()), &mut budget)
        .expect("frozen Java 8 class opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(name),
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
    (snapshot, request)
}

fn opened() -> (ArtifactSnapshot, ClassSourceRequest) {
    opened_with(CLASS, "MixedBooleanLocal")
}

fn recovered_source_with(
    class: &[u8],
    name: &str,
    evidence: &RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let (snapshot, request) = opened_with(class, name);
    let mut budget = task_budget(&[]).expect("bounded default budget");
    let OperationOutcome::Performed(source) = Engine::new()
        .class_source_with_evidence(slice::from_ref(&snapshot), &request, evidence, &mut budget)
        .expect("class source request succeeds")
    else {
        panic!("one standalone class must bind uniquely");
    };
    source
}

fn recovered_source() -> ClassSourceReport {
    recovered_source_with(CLASS, "MixedBooleanLocal", &RecoveryEvidenceRequest::all())
}

#[test]
fn mixed_local_stores_once_and_reads_the_same_boolean_name_twice() {
    let source = recovered_source();
    let method = source
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"one")
        .expect("one method exists");
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!("one did not recover: {:?}", method.outcome);
    };
    assert_eq!(report.quality, jarde_jvm::ir::Quality::Structured);
    assert_eq!(report.representation, Representation::Java);
    assert!(report.fallbacks.is_empty(), "{}", report.text);
    assert!(report.text.contains("&&"), "{}", report.text);
    assert!(report.text.contains("||"), "{}", report.text);
    assert!(!report.text.contains("% 2 != 0"), "{}", report.text);
    assert_eq!(
        report.text.matches("boolean local1 =").count(),
        1,
        "{}",
        report.text
    );
    assert!(
        report.text.contains("MixedBooleanLocal.result = local1;"),
        "{}",
        report.text
    );
    assert!(report.text.contains("return local1;"), "{}", report.text);
    assert_eq!(report.text.matches("return ").count(), 1, "{}", report.text);
    assert!(!report.text.contains("@bytecode"), "{}", report.text);
    for bci in [0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22, 23, 26, 27] {
        assert!(
            !report.source_map.of_bci(bci).is_empty(),
            "BCI {bci} is unmapped: {}",
            report.text
        );
    }
}

#[test]
fn numeric_use_second_write_duplicated_phi_and_crossing_scope_refuse_the_local_graph() {
    let scratch = Scratch::new();
    fs::write(scratch.0.join("MixedLocalControls.java"), CONTROL_SOURCE).expect("control source");
    fs::write(scratch.0.join("ControlRunner.java"), CONTROL_RUNNER).expect("control runner");
    let compiled = Command::new("javac")
        .args([
            "--release",
            "8",
            "-g:none",
            "-Xlint:-options",
            "MixedLocalControls.java",
            "ControlRunner.java",
        ])
        .current_dir(&scratch.0)
        .output()
        .expect("javac is installed");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    assert_eq!(
        fs::read(scratch.0.join("MixedLocalControls.class")).expect("rebuilt control"),
        CONTROLS
    );
    let verified = Command::new("java")
        .args(["-Xverify:all", "-cp", ".", "ControlRunner"])
        .current_dir(&scratch.0)
        .output()
        .expect("java is installed");
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    assert_eq!(
        String::from_utf8(verified.stdout).expect("control trace"),
        CONTROL_EXPECTED
    );
    let source = recovered_source_with(
        CONTROLS,
        "MixedLocalControls",
        &RecoveryEvidenceRequest::all(),
    );
    // The `candidate` sets are the instruction starts the Region owns under `javap -c`: the
    // short-circuit chain through its store, plus the continuation it claimed, if any.
    // Each of the first three is refused by the same rule: the chain's shared value consumer
    // (the `istore_1` at 21, or the `dup` at 22) has no SSA value proof, so no local type,
    // identity or scope is ever judged for it.
    // `numeric`: the Phi consumer is the `istore_1` of an int local read by `iadd`.
    assert_refused_candidate(
        &source,
        "numeric",
        &[0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22, 23, 24, 25],
        None,
        "reaches a shared value consumer at BCI 21, but this slice has no SSA proof for that value",
    );
    // `rewritten`: the local is overwritten by a second store after the Phi's store. The Region
    // claims that store and everything after it as its continuation, and the full refusal quotes
    // the whole method; the refusal itself is the same missing SSA value proof.
    assert_refused_candidate(
        &source,
        "rewritten",
        &[
            0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22, 23, 26, 27, 30, 31, 32, 33, 36, 37,
        ],
        None,
        "reaches a shared value consumer at BCI 21, but this slice has no SSA proof for that value",
    );
    // `duplicated`: the Phi value is duplicated for `putstatic result` before the `istore_1`.
    assert_refused_candidate(
        &source,
        "duplicated",
        &[0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22, 25, 26, 27],
        None,
        "reaches a shared value consumer at BCI 22, but this slice has no SSA proof for that value",
    );
    // `crossing`: the store sits in a `try` block and a handler writes the same local. The
    // exception edge from the protected block is refused at region ownership before any local
    // type, identity or scope check runs. The handler store (25) and the merged read (28) lie
    // outside the quote and keep their own structured sources.
    assert_refused_candidate(
        &source,
        "crossing",
        &[0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22],
        Some("jre_region_exception_edge"),
        "block at BCI 4 leaves through exception handler 0",
    );
    let crossing = recovered_report(&source, "crossing");
    for (bci, declared) in [(25, "local2"), (28, "local1")] {
        assert!(
            crossing
                .text_of_bci(bci)
                .iter()
                .any(|text| text.contains(declared)),
            "crossing: BCI {bci} is not sourced to `{declared}`: {:?}",
            crossing.text_of_bci(bci)
        );
    }
}

/// The body report of the method `name`, which must have been recovered.
fn recovered_report<'a>(source: &'a ClassSourceReport, name: &str) -> &'a RecoveryReport {
    source
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .map(|method| match &method.outcome {
            ClassSourceOutcome::Recovered { report, .. } => report,
            other => panic!("{name} did not recover: {other:?}"),
        })
        .unwrap_or_else(|| panic!("{name} method exists"))
}

/// `one` with every local instruction moved to parameter slot 0: `21: istore_0; 22: iload_0;
/// 26: iload_0`. The class file is assembled in the test; slot 0 is the parameter, not a new
/// local, so there is no declaration the store could belong to.
fn parameter_slot_class() -> Vec<u8> {
    let original = [0x03, 0x3c, 0x1b, 0xb3, 0x00, 0x1e, 0x1b, 0xac];
    let rewritten = [0x03, 0x3b, 0x1a, 0xb3, 0x00, 0x1e, 0x1a, 0xac];
    let hits = CLASS
        .windows(original.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == original).then_some(index))
        .collect::<Vec<_>>();
    let [at] = hits.as_slice() else {
        panic!("the frozen local instructions must be unique: {hits:?}")
    };
    let mut class = CLASS.to_vec();
    class[*at..*at + rewritten.len()].copy_from_slice(&rewritten);
    class
}

#[test]
fn a_parameter_slot_store_is_refused_as_a_local_candidate() {
    let class = parameter_slot_class();
    let scratch = Scratch::new();
    let original = scratch.0.join("original");
    fs::create_dir(&original).expect("original directory");
    fs::write(original.join("MixedBooleanLocal.class"), &class).expect("rewritten class");
    fs::write(original.join("Runner.java"), RUNNER).expect("original runner");
    let compile = Command::new("javac")
        .args([
            "--release",
            "8",
            "-g:none",
            "-Xlint:-options",
            "Runner.java",
        ])
        .current_dir(&original)
        .output()
        .expect("javac is installed");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp", ".", "Runner"])
        .current_dir(&original)
        .output()
        .expect("java is installed");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout).expect("rewritten trace"),
        EXPECTED
    );

    let source =
        recovered_source_with(&class, "MixedBooleanLocal", &RecoveryEvidenceRequest::all());
    assert_refused_candidate(
        &source,
        "one",
        &[0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22, 23, 26, 27],
        None,
        "reaches a shared value consumer at BCI 21, but this slice has no SSA proof for that value",
    );
    assert!(
        !recovered_report(&source, "one").text.contains("arg0 ="),
        "the parameter is not rewritten by recovery: {}",
        recovered_report(&source, "one").text
    );
}

#[test]
fn exhausted_source_budget_cannot_publish_a_partial_local() {
    let complete = recovered_source();
    let (snapshot, request) = opened();
    let mut limits = complete.limits.clone();
    limits.analysis_steps = complete.usage.analysis_steps - 1;
    let mut budget = Budget::new(limits);
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .expect("bounded class-source request is answered");
    match outcome {
        OperationOutcome::Incomplete(candidates) => assert!(matches!(
            candidates.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::AnalysisSteps
                },
                ..
            }
        )),
        OperationOutcome::Performed(report) => assert!(matches!(
            report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::AnalysisSteps
                },
                ..
            }
        )),
        other => panic!("unexpected bounded result: {other:?}"),
    }
}

#[test]
fn cancellation_cannot_publish_a_partial_local() {
    let (snapshot, request) = opened();
    let mut budget = task_budget(&[]).expect("bounded default budget");
    budget.cancellation_token().cancel();
    let outcome = Engine::new()
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .expect("cancelled class-source request is answered");
    assert!(
        matches!(outcome, OperationOutcome::Incomplete(candidates)
        if matches!(candidates.execution, ExecutionReport::Cancelled { .. })),
        "a cancelled request cannot publish a class"
    );
}

#[test]
fn mixed_local_complete_class_matches_all_eight_jvm_paths() {
    let source = recovered_source();
    let scratch = Scratch::new();
    let original = scratch.0.join("original");
    let recovered = scratch.0.join("recovered");
    fs::create_dir(&original).expect("original directory");
    fs::create_dir(&recovered).expect("recovered directory");
    fs::write(original.join("MixedBooleanLocal.java"), SOURCE).expect("original source");
    fs::write(original.join("Runner.java"), RUNNER).expect("original runner");
    fs::write(recovered.join("MixedBooleanLocal.java"), source.text).expect("recovered source");
    fs::write(recovered.join("Runner.java"), RUNNER).expect("recovered runner");
    for directory in [&original, &recovered] {
        let compile = Command::new("javac")
            .args([
                "--release",
                "8",
                "-g:none",
                "MixedBooleanLocal.java",
                "Runner.java",
            ])
            .current_dir(directory)
            .output()
            .expect("javac is installed");
        assert!(
            compile.status.success(),
            "{}",
            String::from_utf8_lossy(&compile.stderr)
        );
    }
    assert_eq!(
        fs::read(original.join("MixedBooleanLocal.class")).expect("rebuilt original"),
        CLASS
    );
    for directory in [&original, &recovered] {
        let run = Command::new("java")
            .args(["-Xverify:all", "-cp", ".", "Runner"])
            .current_dir(directory)
            .output()
            .expect("java is installed");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            String::from_utf8(run.stdout).expect("UTF-8 trace"),
            EXPECTED
        );
    }
    assert_eq!(EXPECTED.lines().count(), 8);
}

/// A short-circuit local whose store is followed by an `if` that publishes it: the Region claims
/// the `if` as its continuation and, when no short-circuit statement can be committed, must quote
/// that continuation too. The frozen shape misses exactly BCIs 26, 27, 30 and 31 without it.
const TAIL_SOURCE: &str = r#"
public final class Inspect {
    static boolean leftValue;
    static boolean rightValue;
    static boolean out;
    static int leftCalls;
    static int rightCalls;

    static boolean left() {
        leftCalls++;
        return leftValue;
    }

    static boolean right() {
        rightCalls++;
        return rightValue;
    }

    static boolean inspect(boolean input, boolean publish) {
        boolean value = (input && left()) || right();
        if (publish) out = value;
        return value;
    }
}
"#;
const TAIL_RUNNER: &str = r#"
public final class TailRunner {
    public static void main(String[] args) {
        for (int mask = 0; mask < 16; mask++) {
            boolean input = (mask & 8) != 0;
            boolean publish = (mask & 4) != 0;
            Inspect.leftValue = (mask & 2) != 0;
            Inspect.rightValue = (mask & 1) != 0;
            Inspect.out = false;
            Inspect.leftCalls = 0;
            Inspect.rightCalls = 0;
            boolean value = Inspect.inspect(input, publish);
            System.out.printf("%d:%s:%s:%d:%d%n", mask, value, Inspect.out,
                    Inspect.leftCalls, Inspect.rightCalls);
        }
    }
}
"#;
const TAIL_TRACE: &str = concat!(
    "0:false:false:0:1\n",
    "1:true:false:0:1\n",
    "2:false:false:0:1\n",
    "3:true:false:0:1\n",
    "4:false:false:0:1\n",
    "5:true:true:0:1\n",
    "6:false:false:0:1\n",
    "7:true:true:0:1\n",
    "8:false:false:1:1\n",
    "9:true:false:1:1\n",
    "10:true:false:1:0\n",
    "11:true:false:1:0\n",
    "12:false:false:1:1\n",
    "13:true:true:1:1\n",
    "14:true:true:1:0\n",
    "15:true:true:1:0\n",
);

/// Compiles the class with its runner in an isolated directory, runs it under `-Xverify:all`
/// against `trace`, and returns the class bytes.
fn compiled_and_verified(
    dir: &PathBuf,
    name: &str,
    source: &str,
    runner: &str,
    trace: &str,
) -> Vec<u8> {
    fs::write(dir.join(format!("{name}.java")), source).expect("class source");
    fs::write(dir.join("TailRunner.java"), runner).expect("runner");
    let compiled = Command::new("javac")
        .args([
            "--release",
            "8",
            "-g:none",
            "-Xlint:-options",
            &format!("{name}.java"),
            "TailRunner.java",
        ])
        .current_dir(dir)
        .output()
        .expect("javac is installed");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let class = fs::read(dir.join(format!("{name}.class"))).expect("compiled class");
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp", ".", "TailRunner"])
        .current_dir(dir)
        .output()
        .expect("java is installed");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8(run.stdout).expect("trace"), trace);
    class
}

/// The instruction starts of `inspect` under `javap -c`: the chain, its single store, the `if`
/// that publishes the value, and the return.
const INSPECT_BCIS: [u32; 16] = [0, 1, 4, 7, 10, 13, 16, 17, 20, 21, 22, 23, 26, 27, 30, 31];

/// The candidate is refused whole: each instruction is quoted exactly once with a visible source,
/// and nothing of the local or the `if` is presented as Java.
fn assert_continuation_is_quoted(class: &[u8], name: &str, method: &str, bcis: &[u32]) {
    let source = recovered_source_with(class, name, &RecoveryEvidenceRequest::all());
    let report = recovered_report(&source, method);
    assert_eq!(
        report.representation,
        Representation::Mixed,
        "{}",
        report.text
    );
    assert_eq!(
        report.quality,
        jarde_jvm::ir::Quality::Fallback,
        "{}",
        report.text
    );
    assert_eq!(quoted_bcis(&report.text), bcis, "{}", report.text);
    for bci in bcis {
        assert!(
            !report.source_map.of_bci(*bci).is_empty() && !report.text_of_bci(*bci).is_empty(),
            "BCI {bci} has no visible source: {}",
            report.text
        );
    }
    assert!(
        !report.text.contains("boolean local") && !report.text.contains("if ("),
        "a refused candidate presented Java: {}",
        report.text
    );
}

#[test]
fn a_refused_short_circuit_local_quotes_its_composed_continuation() {
    let scratch = Scratch::new();
    let original = scratch.0.join("original");
    fs::create_dir(&original).expect("original directory");
    let class = compiled_and_verified(&original, "Inspect", TAIL_SOURCE, TAIL_RUNNER, TAIL_TRACE);
    assert_continuation_is_quoted(&class, "Inspect", "inspect", &INSPECT_BCIS);
    // The refusal does not depend on the evidence selection: only the sources are extra under all.
    let essential = recovered_source_with(&class, "Inspect", &RecoveryEvidenceRequest::essential());
    assert_eq!(
        recovered_report(&essential, "inspect").text,
        recovered_report(
            &recovered_source_with(&class, "Inspect", &RecoveryEvidenceRequest::all()),
            "inspect"
        )
        .text
    );

    // A same-shape variant, not an independent hold-out: other names and a leading local that
    // shifts every later BCI by two. The 0/1 arms cannot change value without leaving the shape.
    // The leading local's two instructions join the candidate's prefix.
    let mut shifted: Vec<u32> = INSPECT_BCIS.iter().map(|bci| bci + 2).collect();
    shifted.extend([0, 1]);
    shifted.sort_unstable();
    let variant = TAIL_SOURCE
        .replace("Inspect", "Probe")
        .replace("leftValue", "firstFlag")
        .replace("rightValue", "secondFlag")
        .replace("leftCalls", "firstCalls")
        .replace("rightCalls", "secondCalls")
        .replace("left()", "first()")
        .replace("right()", "second()")
        .replace("boolean inspect(", "boolean probe(")
        .replace(
            "        boolean value = (input",
            "        int pad = 0;\n        boolean value = (input",
        );
    let runner = TAIL_RUNNER
        .replace("Inspect", "Probe")
        .replace("leftValue", "firstFlag")
        .replace("rightValue", "secondFlag")
        .replace("leftCalls", "firstCalls")
        .replace("rightCalls", "secondCalls")
        .replace(".inspect(", ".probe(");
    let variant_dir = scratch.0.join("variant");
    fs::create_dir(&variant_dir).expect("variant directory");
    let variant = compiled_and_verified(&variant_dir, "Probe", &variant, &runner, TAIL_TRACE);
    assert_continuation_is_quoted(&variant, "Probe", "probe", &shifted);
}
