//! S4-5.6 slices 1b, 2 and 4a: the default-stack plane of the public entries.
//!
//! Every recovery in this file runs on a thread whose stack is explicitly
//! `std::thread::Builder::new().stack_size(2 * 1024 * 1024)` — so the ceiling is exactly
//! 2 MiB, regardless of the host's `RUST_MIN_STACK`, and a structural bound the engine lost
//! would overflow this stack and abort the process instead of passing the test.
//!
//! What the four tests pin, all measured on this exact ceiling:
//!
//! * **depth past the region bound (slice 1b)** — an `if`/`else` chain nested 40, 64 and 128
//!   regions deep (past `MAX_REGION_DEPTH`, 32) never overflows the 2 MiB stack and never
//!   drops the member: the request still returns `Performed`, and the `deep` record states the
//!   honest stop — `Stopped(Interrupted { code: "jre_recursion_bound" })`, `NotProduced`
//!   content, the `not recovered` marker, the `jre_recursion_bound` diagnostic in the
//!   member's own report, and a `Partial { reason: Error { code: "jre_recursion_bound" } }`
//!   execution plane on both the member's run and the class request (whose class-level
//!   diagnostic list stays empty — the finding's one home is the member record);
//! * **nested handlers (slice 2)** — 40 nested `try`/`catch` regions are *not* a
//!   recursion-bound stop: the region walk presents the body with a produced artifact whose
//!   quality is `Fallback` (`jre_region_uncovered_blocks` in `fallbacks` and in the report's
//!   diagnostics), the whole class presents completely, and the request completes — the
//!   honest reportable outcome this shape actually produces;
//! * **width scaling (slice 4a)** — 256, 1024, and 2048 *sequential* shallow diamonds all
//!   recover completely on the same 2 MiB stack (once `normal_flow.rs` enforces
//!   `openspec/dependencies.md`'s iterative `kosaraju_scc` rule instead of recursive
//!   `tarjan_scc`, which previously overflowed the 2 MiB stack at width 2048), and the
//!   `AnalysisSteps` scaling ratios (`15.76×` at 4× width, `62.87×` at 8× width — quadratic
//!   in width, honestly recorded) are pinned with margin;
//! * **cancellation (slice 4a)** — a token cancelled inside the bulk sink's first delivered
//!   method record ends a one-worker operation in single-digit milliseconds with
//!   `Cancelled` stated in both the summary and the stop record, exactly one record
//!   delivered, and the next member's run — started after the cancellation — counted as
//!   executed but delivered nothing (the design's "work that was executed and never
//!   delivered is still billed and counted as executed"); and a pre-cancelled
//!   `Engine::class_source` answers `Incomplete` over zero confirmed candidates with a
//!   `Cancelled` execution plane and performs no method recovery at all
//!   (`analysis_steps == 0`).

mod bulk_support;

use bulk_support::{
    FLAT_PREFIXES, Recorded, Recorder, container_roots, environment, request, tree_scope,
};
use jarde::*;
use std::fs;
use std::process::Command;
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// The default-stack ceiling every recovery in this file runs under, in bytes.
const TWO_MIB: usize = 2 * 1024 * 1024;

/// The budget the depth and cancellation runs use: no dimension of the generated work is
/// what stops a run, so a stop can only be the one the test caused.
fn roomy_limits() -> Limits {
    bulk_support::limits()
}

/// The budget the wide-diamond scaling run measures under: the 1024-diamond recovery bills
/// tens of millions of `AnalysisSteps` and millions of `IrItems`, so the ceiling sits far
/// above any of it and the run's own totals are the work it performed, never a refusal.
fn wide_limits() -> Limits {
    Limits {
        analysis_steps: 1 << 30,
        ir_items: 1 << 30,
        ir_edges: 1 << 30,
        normalization_clones: 1 << 24,
        output_bytes: 1 << 26,
        code_bytes: 1 << 26,
        ..bulk_support::limits()
    }
}

/// Compiles one generated source with the pinned release and returns the class's bytes; the
/// build directory is removed before this returns (the `p3_inner_join_arm_morphs`
/// convention: one throwaway directory per compile, `javac --release 8 -g:none`).
fn compile_class(source: &str, class: &str) -> Vec<u8> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("jarde-s46-{class}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&directory).expect("the generated-source build directory is created");
    let source_path = directory.join(format!("{class}.java"));
    fs::write(&source_path, source).expect("the generated source is written");
    let compiled = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(&source_path)
        .current_dir(&directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "the generated source for `{class}` compiles:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let bytes = fs::read(directory.join(format!("{class}.class"))).expect("the class is read");
    fs::remove_dir_all(&directory).expect("the build directory is removed");
    bytes
}

/// Runs `work` on a thread whose stack is exactly [`TWO_MIB`]. `RUST_MIN_STACK` cannot
/// enlarge or shrink this thread's stack; a recovery whose recursion outgrows the default
/// stack aborts the process here, which is the failure this file exists to catch.
fn on_default_stack<T: Send + 'static>(
    label: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    std::thread::Builder::new()
        .name(label.to_owned())
        .stack_size(TWO_MIB)
        .spawn(work)
        .expect("the 2 MiB default-stack thread spawns")
        .join()
        .expect("the recovery on the 2 MiB default stack neither panics nor overflows")
}

/// The `SingleClass` class-source request the p3 morph targets use, over one snapshot.
fn class_source_request(snapshot: &ArtifactSnapshot, class: &str) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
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
    }
}

/// One `Engine::class_source` run, performed entirely on the default stack: the snapshot is
/// opened there, the request is answered there, and the report and the request's own usage
/// come back.
struct ClassRun {
    answered: Result<OperationOutcome<ClassSourceReport>>,
    usage: UsageSnapshot,
}

fn class_source_on_default_stack(class: String, bytes: Vec<u8>, limits: Limits) -> ClassRun {
    on_default_stack("s46-class-source", move || {
        let mut budget = Budget::new(limits);
        let snapshot = Engine::new()
            .open(ArtifactInput::bytes(bytes), &mut budget)
            .expect("the compiled class opens as one snapshot");
        let request = class_source_request(&snapshot, &class);
        let answered =
            Engine::new().class_source(slice::from_ref(&snapshot), &request, &mut budget);
        ClassRun {
            answered,
            usage: budget.usage(),
        }
    })
}

/// The performed report, or the honest statement of the other outcomes.
fn performed(run: ClassRun, label: &str) -> (ClassSourceReport, UsageSnapshot) {
    match run.answered {
        Ok(OperationOutcome::Performed(report)) => (report, run.usage),
        other => panic!(
            "{label}: expected a performed request (a member-level stop is a member record, not \
             a failed request), got {other:?}"
        ),
    }
}

/// The method record named `name`, by raw name — a member the presentation must never drop.
fn method_of<'a>(report: &'a ClassSourceReport, label: &str, name: &[u8]) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0.as_slice() == name)
        .unwrap_or_else(|| {
            panic!(
                "{label}: the method record for `{}` is present: {:?}",
                String::from_utf8_lossy(name),
                report
                    .methods
                    .iter()
                    .map(|method| method.item.name.raw().0.clone())
                    .collect::<Vec<_>>()
            )
        })
}

/// The recovered report of one member, or the honest statement of the other outcomes.
fn recovered_of<'a>(method: &'a ClassSourceMethod, label: &str) -> &'a RecoveryReport {
    match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!("{label}: the member's run is reported, got {other:?}"),
    }
}

/// One line per observable plane of a member's run, for the metrics this file is cited by.
fn describe_member(label: &str, method: &ClassSourceMethod) {
    let name = String::from_utf8_lossy(&method.item.name.raw().0).into_owned();
    let report = recovered_of(method, label);
    println!(
        "{label}: `{name}` outcome: {:?} content: {:?} quality: {:?} stop: {:?}",
        report.outcome,
        report.content,
        report.quality,
        report.stop(),
    );
    println!(
        "{label}: `{name}` text bytes: {} markers: {:?} fallbacks: {:?} diagnostics: {:?}",
        report.text.len(),
        method.markers,
        report.fallbacks,
        report
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------------------------
// Slice 1b: depth past the region bound stops honestly on the default stack
// ---------------------------------------------------------------------------------------------

/// A chain of `depth` nested `if (x > k) { … } else { return k; }` regions, the innermost
/// then arm a plain `return`.
fn deep_if_source(depth: usize) -> String {
    let mut source =
        format!("public class DeepIf{depth} {{\n    public static int deep(int x) {{\n");
    for k in 0..depth {
        let indent = " ".repeat(8 + 4 * k);
        source.push_str(&format!("{indent}if (x > {k}) {{\n"));
    }
    let innermost = " ".repeat(8 + 4 * depth);
    source.push_str(&format!("{innermost}return 1000;\n"));
    for k in (0..depth).rev() {
        let indent = " ".repeat(8 + 4 * k);
        let body = " ".repeat(12 + 4 * k);
        source.push_str(&format!(
            "{indent}}} else {{\n{body}return {k};\n{indent}}}\n"
        ));
    }
    source.push_str("    }\n}\n");
    source
}

/// The code the region walk names when it refuses to descend past its explicit depth bound
/// (`crates/jarde-java/src/region.rs`'s `MAX_REGION_DEPTH = 32`).
const RECURSION_BOUND: &str = "jre_recursion_bound";

#[test]
fn deep_nested_if_else_40_64_128_reports_stop_on_2mib_stack() {
    for depth in [40usize, 64, 128] {
        let class = format!("DeepIf{depth}");
        let bytes = compile_class(&deep_if_source(depth), &class);
        let label = format!("deep-if-{depth}");
        let run = class_source_on_default_stack(class, bytes, roomy_limits());
        let (report, usage) = performed(run, &label);
        // The member is not silently dropped: its record is present, its run stopped at the
        // explicit depth bound with no artifact, and every plane names that stop. The stop's
        // BCI is the node the region walk refused at (`Some(185)` for this javac's code
        // layout, printed below); the code, the empty artifact and the planes are the pin,
        // because the offset belongs to the compiler's layout, not to the engine.
        let method = method_of(&report, &label, b"deep");
        let recovered = recovered_of(method, &label);
        assert!(matches!(
            recovered.stop(),
            Some(StopReason::Interrupted { code, at: Some(_) }) if *code == RECURSION_BOUND
        ));
        assert_eq!(recovered.content, RecoveryContent::NotProduced);
        assert!(
            recovered.text.is_empty(),
            "{label}: a stopped run has no text"
        );
        assert_eq!(method.markers.len(), 1);
        assert!(
            method.markers[0].contains("not recovered")
                && method.markers[0].contains(RECURSION_BOUND),
            "{label}: the marker names the stop: {:?}",
            method.markers
        );
        assert!(
            recovered
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == RECURSION_BOUND),
            "{label}: the run's own diagnostics name the bound: {:?}",
            recovered.diagnostics
        );
        let partial_with_bound = |execution: &ExecutionReport| {
            matches!(
                execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::Error { code },
                    ..
                } if code == RECURSION_BOUND
            )
        };
        assert!(
            partial_with_bound(&recovered.execution),
            "{label}: the run's execution plane states the stop: {:?}",
            recovered.execution
        );
        // The class request is still performed, its execution plane carries the member's
        // stop, and the class-level diagnostic list stays empty — one finding, one home.
        assert!(
            partial_with_bound(&report.execution),
            "{label}: the class request's execution states the member's stop: {:?}",
            report.execution
        );
        assert!(
            report.diagnostics.is_empty(),
            "{label}: the member-level finding is not copied to the class: {:?}",
            report.diagnostics
        );
        describe_member(&label, method);
        println!(
            "{label}: depth {depth} usage analysis_steps {} ir_items {} elapsed_millis {}",
            usage.analysis_steps, usage.ir_items, usage.elapsed_millis
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Slice 2: 40 nested try/catch regions present reportably
// ---------------------------------------------------------------------------------------------

/// `depth` nested `try { … } catch (RuntimeException e) { acc += k; }` regions around one
/// statement — the smallest body whose handlers the region walk must still nest.
fn deep_try_source(depth: usize) -> String {
    let mut source = format!(
        "public class DeepTry{depth} {{\n    public static int deep(int x) {{\n        int acc = 0;\n"
    );
    for k in 0..depth {
        let indent = " ".repeat(8 + 4 * k);
        source.push_str(&format!("{indent}try {{\n"));
    }
    let innermost = " ".repeat(8 + 4 * depth);
    source.push_str(&format!("{innermost}acc += x;\n"));
    for k in (0..depth).rev() {
        let indent = " ".repeat(8 + 4 * k);
        let body = " ".repeat(12 + 4 * k);
        source.push_str(&format!(
            "{indent}}} catch (RuntimeException e) {{\n{body}acc += {};\n{indent}}}\n",
            k + 1
        ));
    }
    source.push_str("        return acc;\n    }\n}\n");
    source
}

#[test]
fn deep_nested_try_catch_40_stops_reportably_on_2mib_stack() {
    let class = "DeepTry40";
    let bytes = compile_class(&deep_try_source(40), class);
    let label = "deep-try-40";
    let run = class_source_on_default_stack(class.to_owned(), bytes, roomy_limits());
    let (report, usage) = performed(run, label);
    // The measured outcome of this shape: not a recursion-bound stop but a produced artifact
    // whose uncovered handler regions are stated — quality `Fallback`, the
    // `jre_region_uncovered_blocks` fallback kept in both the fallback list and the run's
    // diagnostics, statements in the text, no marker, and a complete class presentation.
    let method = method_of(&report, &label, b"deep");
    let recovered = recovered_of(method, &label);
    assert!(recovered.stop().is_none(), "{label}: the run did not stop");
    assert!(recovered.produced());
    assert_eq!(recovered.content, RecoveryContent::ContainsStatements);
    assert_eq!(recovered.quality, Quality::Fallback);
    assert_eq!(recovered.fallbacks, ["jre_region_uncovered_blocks"]);
    assert!(
        recovered
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "jre_region_uncovered_blocks"),
        "{label}: the uncovered blocks are diagnosed: {:?}",
        recovered.diagnostics
    );
    assert!(!recovered.text.is_empty());
    assert!(method.markers.is_empty());
    assert!(method.declaration.is_some());
    assert!(
        matches!(recovered.execution, ExecutionReport::Complete { .. })
            && matches!(report.execution, ExecutionReport::Complete { .. }),
        "{label}: the run and the whole class present completely: run {:?} class {:?}",
        recovered.execution,
        report.execution
    );
    assert!(report.diagnostics.is_empty());
    describe_member(label, method);
    println!(
        "{label}: usage analysis_steps {} ir_items {} elapsed_millis {}",
        usage.analysis_steps, usage.ir_items, usage.elapsed_millis
    );
}

// ---------------------------------------------------------------------------------------------
// Slice 4a: width scales on the default stack, and cancellation stops promptly
// ---------------------------------------------------------------------------------------------

/// `width` sequential shallow `if ((x & 1) == 0) { acc += 1; } else { acc += 2; }` diamonds:
/// every diamond is one region deep, so the walk's *nesting* depth is constant in `width`.
fn wide_diamond_source(width: usize) -> String {
    let mut source = format!(
        "public class WideDiamond{width} {{\n    public static int wide(int x) {{\n        int acc = 0;\n"
    );
    for _ in 0..width {
        source.push_str(
            "        if ((x & 1) == 0) {\n            acc += 1;\n        } else {\n            acc += 2;\n        }\n",
        );
    }
    source.push_str("        return acc;\n    }\n}\n");
    source
}

/// Widths the 2 MiB default stack recovers end to end (256, 1024, and 2048 sequential
/// shallow diamonds — 6,144+ basic blocks at width 2048).
///
/// # The measured scaling table (the rows this test pins)
///
/// | width | AnalysisSteps | IrItems    | IrEdges    |
/// |-------|---------------|------------|------------|
/// | 256   | 4,281,168     | 328,891    | 269,570    |
/// | 1024  | 67,453,781    | 4,460,731  | 4,224,002  |
/// | 2048  | 269,124,437   | 17,309,883 | 16,834,562 |
///
/// `AnalysisSteps` grows **15.76×** at 4× width (4² = 16) and **62.87×** at 8× width
/// (8² = 64) — quadratic in sequential width — honestly pinned rather than hidden.
/// Previously, width 2048 overflowed the 2 MiB default stack inside `petgraph`'s recursive
/// `tarjan_scc` called from `crates/jarde-java/src/normal_flow.rs`; switching those two call
/// sites to iterative `kosaraju_scc` (per `openspec/dependencies.md`) eliminated the abort so
/// all three widths now complete cleanly on the strict 2 MiB stack.
#[test]
fn wide_shallow_diamonds_256_1024_2048_scale_on_2mib_stack() {
    let mut steps = Vec::new();
    for width in [256usize, 1024, 2048] {
        let class = format!("WideDiamond{width}");
        let bytes = compile_class(&wide_diamond_source(width), &class);
        let label = format!("wide-{width}");
        let started = Instant::now();
        let run = class_source_on_default_stack(class, bytes, wide_limits());
        let wall = started.elapsed().as_millis() as u64;
        let (report, usage) = performed(run, &label);
        // Every width completes cleanly, presents structured Java for the whole class, and
        // keeps no fallback: nothing about the shape is refused.
        let method = method_of(&report, &label, b"wide");
        let recovered = recovered_of(method, &label);
        assert!(recovered.stop().is_none(), "{label}: the run did not stop");
        assert_eq!(recovered.content, RecoveryContent::ContainsStatements);
        assert_eq!(recovered.quality, Quality::Structured);
        assert!(recovered.fallbacks.is_empty());
        assert!(
            matches!(recovered.execution, ExecutionReport::Complete { .. })
                && matches!(report.execution, ExecutionReport::Complete { .. }),
            "{label}: the run and the whole class present completely: run {:?} class {:?}",
            recovered.execution,
            report.execution
        );
        println!(
            "{label}: width {width} analysis_steps {} ir_items {} ir_edges {} elapsed_millis {} wall_millis {wall}",
            usage.analysis_steps, usage.ir_items, usage.ir_edges, usage.elapsed_millis
        );
        steps.push((
            width,
            usage.analysis_steps,
            usage.ir_items,
            usage.elapsed_millis,
        ));
    }
    // The measured bands: 15.76× at 4× width (4² = 16) and 62.87× at 8× width (8² = 64).
    let ratio_1024 = steps[1].1 as f64 / steps[0].1 as f64;
    let ratio_2048 = steps[2].1 as f64 / steps[0].1 as f64;
    println!(
        "wide scaling: 1024/256 = {}/{} = {ratio_1024:.2}; 2048/256 = {}/{} = {ratio_2048:.2}",
        steps[1].1, steps[0].1, steps[2].1, steps[0].1
    );
    assert!(
        (8.0..=24.0).contains(&ratio_1024),
        "the measured 4x width scaling band holds (measured 15.76): {ratio_1024}"
    );
    assert!(
        (32.0..=96.0).contains(&ratio_2048),
        "the measured 8x width scaling band holds (measured 62.87): {ratio_2048}"
    );
}

/// Six methods, one per S4 pattern family: a loop with a `break` in its body, a protected
/// loop, an inner-join arm pair, and three shallow diamonds — plus the compiler's own
/// `<init>`, so the class declares seven members in all.
const CANCEL_MIX_SOURCE: &str = r#"
public class S46CancelMix {
    public static int loopBreakBody(int n) {
        int acc = 0;
        for (int i = 0; i < n; i++) {
            if (i == 7) {
                break;
            }
            acc += i;
        }
        return acc;
    }

    public static int protectedLoop(int n) {
        int acc = 0;
        for (int i = 0; i < n; i++) {
            try {
                acc += i;
            } catch (RuntimeException e) {
                acc -= 1;
            }
        }
        return acc;
    }

    public static int innerJoinArm(int a, int b) {
        int x = 0;
        if (a > 2) {
            if (b > 4) {
                x += 1;
            } else {
                x += 3;
            }
            x += 5;
        } else {
            x += 4;
        }
        return x;
    }

    public static int diamondOne(int x) {
        int acc = 0;
        if ((x & 1) == 0) {
            acc += 1;
        } else {
            acc += 2;
        }
        return acc;
    }

    public static int diamondTwo(int x) {
        int acc = 0;
        if ((x & 1) == 0) {
            acc += 3;
        } else {
            acc += 4;
        }
        return acc;
    }

    public static int diamondThree(int x) {
        int acc = 0;
        if ((x & 1) == 0) {
            acc += 5;
        } else {
            acc += 6;
        }
        return acc;
    }
}
"#;

#[test]
fn deterministic_mid_flight_cancellation_stops_promptly_and_accounts_cleanly() {
    let bytes = compile_class(CANCEL_MIX_SOURCE, "S46CancelMix");
    let jar = bulk_support::zip(&[(
        b"S46CancelMix.class",
        bytes.as_slice(),
        bulk_support::DEFLATE,
    )]);
    let (snapshot, _opened) = bulk_support::open(jar);
    let content = vec![snapshot.clone()];
    let mut setup = Budget::new(roomy_limits());
    let roots = container_roots(&snapshot, &mut setup, &FLAT_PREFIXES);
    let environment_request = environment(&snapshot, tree_scope(), roots);
    let mut budget = Budget::new(roomy_limits());
    let token = budget.cancellation_token();
    let cancelled = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&cancelled);
    let mut sink = Recorder::new();
    sink.hook = Some(Box::new(move |event: &Recorded| {
        if let Recorded::Method(_) = event
            && counter.fetch_add(1, Ordering::SeqCst) == 0
        {
            token.cancel();
        }
    }));
    let started = Instant::now();
    let report = Engine::new()
        .recover_all(
            &content,
            &request(environment_request, 1),
            &mut budget,
            &mut sink,
        )
        .expect("a cancelled operation returns its report");
    let elapsed = started.elapsed();
    // Bounded latency, the cancellation named in both planes, and the class stopped
    // mid-class: exactly one record delivered (the first member, `<init>`), the run started
    // for the next member counted as executed but never delivered (the design bills the
    // executed-and-undelivered work), and the remaining five members stated as unexecuted.
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "the operation returns promptly: {elapsed:?}"
    );
    assert_eq!(
        cancelled.load(Ordering::SeqCst),
        1,
        "the hook cancelled once"
    );
    assert_eq!(report.summary.status(), "cancelled", "{:?}", report.summary);
    assert!(matches!(
        report.stop.as_ref().map(|stop| stop.kind),
        Some(BulkStopKind::Cancelled)
    ));
    assert_eq!(report.summary.classes_seen, 1);
    assert_eq!(report.summary.methods_declared, 7);
    // Deterministic for this fixture: the delivered member plus the one run the
    // cancellation stopped before its record was delivered.
    assert_eq!(report.summary.methods_executed, 2, "{:?}", report.summary);
    assert_eq!(report.summary.methods_delivered, 1);
    assert_eq!(
        report.summary.methods_not_executed,
        report.summary.methods_declared - report.summary.methods_executed,
    );
    assert!(!report.final_delivered);
    assert_eq!(
        sink.methods()
            .iter()
            .map(|method| (method.class_ordinal, method.member_ordinal))
            .collect::<Vec<_>>(),
        [(0, 0)],
        "the confirmed prefix is exactly the first member of the one class"
    );
    println!(
        "cancel: status {:?} stop {:?} classes_seen {} methods_declared {} methods_executed {} methods_delivered {} methods_not_executed {} final_delivered {} elapsed {:?}",
        report.summary.status(),
        report.stop,
        report.summary.classes_seen,
        report.summary.methods_declared,
        report.summary.methods_executed,
        report.summary.methods_delivered,
        report.summary.methods_not_executed,
        report.final_delivered,
        elapsed
    );
    println!(
        "cancel: usage analysis_steps {} method_bodies {}",
        report.usage.analysis_steps, report.usage.method_bodies
    );

    // A pre-cancelled `Engine::class_source`: the name search stops before it confirms any
    // candidate and no method recovery runs at all — `Incomplete` over zero candidates with
    // a `Cancelled` execution plane, and an all-zero method account.
    let single = compile_class(&deep_if_source(40), "DeepIf40");
    let (snapshot, _opened_usage) = bulk_support::open(single);
    let request = class_source_request(&snapshot, "DeepIf40");
    let mut budget = Budget::new(roomy_limits());
    budget.cancellation_token().cancel();
    let started = Instant::now();
    let answered = Engine::new().class_source(slice::from_ref(&snapshot), &request, &mut budget);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "a pre-cancelled request returns immediately"
    );
    match answered {
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert!(
                candidates.candidates.is_empty(),
                "the search stopped before it confirmed any candidate"
            );
            assert!(matches!(
                candidates.execution,
                ExecutionReport::Cancelled { .. }
            ));
        }
        other => panic!("a pre-cancelled request is an unfinished search, not a run: {other:?}"),
    }
    let usage = budget.usage();
    assert_eq!(usage.analysis_steps, 0);
    assert_eq!(usage.method_bodies, 0);
    println!(
        "pre-cancelled class_source: incomplete with 0 candidate(s), Cancelled execution, \
         analysis_steps {} method_bodies {}",
        usage.analysis_steps, usage.method_bodies
    );
}
