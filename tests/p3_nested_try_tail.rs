//! P3 task 2.16b: a nested `try` whose outer body **runs on past** the inner statement —
//! `try { try { … } catch (…) { … } tail; } catch (…) { … }` — recovers with the tail inside the
//! outer `try`.
//!
//! `javac` writes the nesting as two protected ranges that begin at one instruction: the inner
//! one ends where the inner statement closes, the outer one where the tail closes. The outer
//! statement's `join` used to fall back to the inner one's, on the assumption that the outer body
//! *is* the inner statement, and the tail walk was gated on the fragmented-catch certificate. The
//! tail was then written outside the outer `try`, the outer handler ran on to swallow the code
//! after the statement, and the whole method was quoted for a block with two owners.
//!
//! Now the outer `join` is read off the outer range's own end (`guard::catches`: the transfer at
//! that end, or — when that end is handler code and the inner join is the glue `goto` *after* the
//! outer range, an outer body that is the inner statement — the inner join), and the walk
//! (`region.rs`'s `try_level_inner`) walks the tail from the inner join under the outer join as
//! boundary whenever the two joins differ — so the tail stays inside the outer `try` (its
//! exceptions are the outer clause's) and the outer clause body stops at the outer join. The
//! fixtures are committed under `tests/fixtures/p3-nested-try-tail/` (see its `README.md`).

use jarde::*;
use std::slice;
use std::sync::OnceLock;

const JOIN: &[u8] = include_bytes!("fixtures/p3-join-ownership/v8/Join.class");
const TAIL: &[u8] = include_bytes!("fixtures/p3-nested-try-tail/v8/Tail.class");
const TAIL_MAIN: &[u8] = include_bytes!("fixtures/p3-nested-try-tail/v8/TailMain.class");
const REFUSED: &[u8] = include_bytes!("fixtures/p3-nested-try-tail/v8/Refused.class");
const TAIL_MAIN_SOURCE: &str = include_str!("fixtures/p3-nested-try-tail/TailMain.java");

/// The three inputs of the driver, one per path: `4` raises nowhere, `0` raises inside the inner
/// `try` only, `3` raises in the tail only. Hand-computed: `tail` → `10`, `-2`, `-9`.
const ORIGINAL_RUN: &str = "tail 4 = 10\ntail 0 = -2\ntail 3 = -9\n\
     tailReturn 4 = 10\ntailReturn 0 = -2\ntailReturn 3 = -9\n\
     branchHandler 4 = 10\nbranchHandler 0 = -2\nbranchHandler 3 = -9\n";

fn recover(bytes: &[u8], class_name: &str) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("bounded default budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("fixture opens as a standalone class");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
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
        .class_source(slice::from_ref(&snapshot), &request, &mut budget)
        .expect("class-source request succeeds")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("one fixture class answers the request: {other:?}"),
    }
}

fn method<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("fixture does not contain `{name}`"))
}

/// The method's text without its comment lines, whitespace-normalised, from the body's `{`.
fn statements(text: &str) -> String {
    let body = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let opened = body.find('{').map_or(body.len(), |index| index + 1);
    body[opened..]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The member recovered executable statements, with nothing quoted beside them: its run's report.
fn structured<'a>(report: &'a ClassSourceReport, name: &str) -> (&'a RecoveryReport, String) {
    let method = method(report, name);
    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!(
            "`{name}` must recover executable statements: {:?}\n{}",
            method.outcome, method.text
        );
    };
    assert_eq!(
        body.content,
        RecoveryContent::ContainsStatements,
        "the nesting is stated as a `try` inside a `try`:\n{}",
        method.text
    );
    assert!(
        body.fallbacks.is_empty(),
        "`{name}` has nothing quoted:\n{}\n{:?}",
        method.text,
        body.fallbacks
    );
    let text = statements(&method.text);
    assert!(!text.contains("@bytecode"), "{text}");
    (body, text)
}

/// Where one substring sits in one text, stated as the panic a missing one deserves.
fn at(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("the text presents `{needle}`:\n{text}"))
}

#[test]
fn deep_catch_keeps_its_tail_inside_the_outer_try() {
    // `Join.deepCatch(I)I` states `[0, 4) → 7 RuntimeException` and `[0, 14) → 17 Exception`;
    // block 10 (`n = n * 3`) is the inner join and still protected by the outer row, and 21 is
    // the outer join. The outer clause body is its own block alone, and the tail is written
    // before **both** clauses.
    let report = recover(JOIN, "Join");
    let (_, text) = structured(&report, "deepCatch");
    assert_eq!(
        text,
        "try { try { arg0 = arg0 + 1; } catch (java.lang.RuntimeException local1) { \
         arg0 = -1; } arg0 = arg0 * 3; } catch (java.lang.Exception local1) { arg0 = -9; } \
         return arg0; }",
        "the tail sits inside the outer `try`, before the outer clause:\n{}",
        method(&report, "deepCatch").text
    );
    assert_eq!(text.matches("arg0 = arg0 * 3;").count(), 1, "{text}");
    assert_eq!(text.matches("return arg0;").count(), 1, "{text}");
}

#[test]
fn tail_after_the_inner_try_is_written_inside_the_outer_try() {
    let report = recover(TAIL, "Tail");
    let (_, text) = structured(&report, "tail");
    assert_eq!(
        text,
        "try { try { arg0 = arg0 + 1 / arg0; } catch (java.lang.RuntimeException local1) { \
         arg0 = -1; } arg0 = 10 / (arg0 - 3); } catch (java.lang.Exception local1) { \
         arg0 = -9; } return arg0; }",
        "{}",
        method(&report, "tail").text
    );
    let tail = at(&text, "arg0 = 10 / (arg0 - 3);");
    let inner_clause = at(&text, "} catch (java.lang.RuntimeException local1) {");
    let outer_clause = at(&text, "} catch (java.lang.Exception local1) {");
    let outer_body = at(&text, "arg0 = -9;");
    let ret = at(&text, "return arg0;");
    assert!(
        inner_clause < tail && tail < outer_clause,
        "the tail follows the inner clause and precedes the outer one:\n{text}"
    );
    assert!(
        outer_clause < outer_body && outer_body < ret,
        "the outer clause holds its own body alone, then the code after the statement:\n{text}"
    );
    // Exactly one brace — the outer clause's own — closes between its body and the `return`:
    // the outer `try` was still open when the tail was written.
    let between = &text[outer_body + "arg0 = -9;".len()..ret];
    assert_eq!(
        between, " } ",
        "the outer clause closes once before the return:\n{text}"
    );
}

#[test]
fn a_tail_that_returns_leaves_the_outer_clause_no_join() {
    // The outer body ends with the tail's `return`, so the instruction at the outer range's end
    // is the handler's own store: the outer statement has no join. The tail is still the outer
    // body's, and the outer clause runs on to the code after the statement, which only it reaches.
    let report = recover(TAIL, "Tail");
    let (_, text) = structured(&report, "tailReturn");
    assert_eq!(
        text,
        "try { try { arg0 = arg0 + 1 / arg0; } catch (java.lang.RuntimeException local1) { \
         arg0 = -1; } return 10 / (arg0 - 3); } catch (java.lang.Exception local1) { \
         arg0 = -9; return arg0; } }",
        "{}",
        method(&report, "tailReturn").text
    );
    assert_eq!(text.matches("return ").count(), 2, "{text}");
    assert_eq!(text.matches("arg0 = -9;").count(), 1, "{text}");
}

#[test]
fn a_branched_outer_clause_stops_at_the_outer_join() {
    let report = recover(TAIL, "Tail");
    let (_, text) = structured(&report, "branchHandler");
    assert_eq!(
        text,
        "try { try { arg0 = arg0 + 1 / arg0; } catch (java.lang.RuntimeException local1) { \
         arg0 = -1; } arg0 = 10 / (arg0 - 3); } catch (java.lang.Exception local1) { \
         if (arg0 > 0) { arg0 = -9; } else { arg0 = -8; } } return arg0; }",
        "{}",
        method(&report, "branchHandler").text
    );
    let tail = at(&text, "arg0 = 10 / (arg0 - 3);");
    let outer_clause = at(&text, "} catch (java.lang.Exception local1) {");
    let ret = at(&text, "return arg0;");
    assert!(tail < outer_clause && outer_clause < ret, "{text}");
    assert_eq!(text.matches("return arg0;").count(), 1, "{text}");
}

#[test]
fn three_ranges_from_one_instruction_are_still_no_statement() {
    // Three protected ranges begin at BCI 0; `clauses_of` reads at most two ends, so the block is
    // no statement this slice states and the member stays quoted whole.
    let report = recover(REFUSED, "Refused");
    let text = &method(&report, "threeLevel").text;
    assert!(
        text.contains("@bytecode") && !text.contains("try {"),
        "the three-level nesting is quoted, not written:\n{text}"
    );
    assert!(
        text.contains("a handler's shape is not part of the recoverable subset"),
        "{text}"
    );
}

#[test]
fn a_clause_body_that_proves_no_statement_is_quoted_in_place() {
    // The outer handler's ternary (`ifle` to a second store, both merging into the clause's own
    // `goto`) proves no statement — the same refusal the flat form gets (`catches()` is not
    // involved). The clause quotes its own bytecode where it stands: the tail is still inside
    // the outer `try`, before the clause, and the method is not presented as statement-only.
    let report = recover(REFUSED, "Refused");
    let method = method(&report, "ternaryHandler");
    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("the method is walked: {:?}", method.outcome);
    };
    assert!(
        !body.fallbacks.is_empty(),
        "the quoted clause is a fallback:\n{:?}",
        body.fallbacks
    );
    let text = statements(&method.text);
    let tail = at(&text, "arg0 = 10 / (arg0 - 3);");
    let outer_clause = at(&text, "} catch (java.lang.Exception local1) {");
    let quote = at(&method.text, "@bytecode 22 23 24 27 29 32");
    let ret = at(&method.text, "return arg0;");
    let clause_open = at(&method.text, "} catch (java.lang.Exception local1) {");
    let tail_raw = at(&method.text, "arg0 = 10 / (arg0 - 3);");
    assert!(
        tail < outer_clause && tail_raw < clause_open && clause_open < quote && quote < ret,
        "the clause quotes in place, after the tail it follows:\n{}",
        method.text
    );
    assert!(
        !text.contains("arg0 = -9;") && !text.contains("arg0 = -8;"),
        "no statement is written for the quoted handler:\n{text}"
    );
}

#[test]
fn analysis_budget_during_nested_tail_proof_does_not_publish_a_complete_class() {
    // 1,500 analysis steps carry the class part-way (two of its four members walked) under the
    // default profile: the run stops inside the nested-tail walk and reports a partial class.
    let engine = Engine::new();
    let mut budget =
        task_budget(&[BudgetOverride::new("analysis_steps", 1_500).expect("valid analysis bound")])
            .expect("bounded budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(TAIL.to_vec()), &mut budget)
        .expect("fixture opens");
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("Tail"),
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
    let outcome = engine
        .class_source(slice::from_ref(&snapshot), &request, &mut budget)
        .expect("budget exhaustion is reported as an outcome");
    assert!(
        matches!(outcome, OperationOutcome::Incomplete(_))
            || matches!(outcome, OperationOutcome::Performed(ref report) if matches!(report.execution, ExecutionReport::Partial { .. })),
        "the tail proof stops before publishing a complete report: {outcome:?}"
    );
}

// --- The JDK leg: the recovered class recompiles and runs the original's three paths. --------

fn scratch_dir(tag: &str) -> std::path::PathBuf {
    static COUNTER: OnceLock<std::sync::atomic::AtomicUsize> = OnceLock::new();
    let serial = COUNTER
        .get_or_init(|| std::sync::atomic::AtomicUsize::new(0))
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "jarde-nested-try-tail-{tag}-{}-{serial}",
        std::process::id()
    ))
}

/// Compiles the given sources with `javac --release 8` into `dir`, which is also the classpath.
fn javac(dir: &std::path::Path, files: &[std::path::PathBuf]) {
    let compile = std::process::Command::new("javac")
        .arg("--release")
        .arg("8")
        .arg("-cp")
        .arg(dir)
        .arg("-d")
        .arg(dir)
        .args(files)
        .output()
        .expect("the installed JDK provides javac");
    assert!(
        compile.status.success(),
        "javac accepted the source:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
}

/// `java -Xverify:all -cp dir main`: the run's stdout.
fn java(dir: &std::path::Path, main: &str) -> String {
    let run = std::process::Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(dir)
        .arg(main)
        .output()
        .expect("the installed JDK provides java");
    assert!(
        run.status.success(),
        "`java -Xverify:all {main}` ran clean:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("the run's output is text")
}

#[test]
#[ignore = "needs a JDK: the recovered class is recompiled and run against its original"]
fn the_recovered_class_runs_the_original_three_paths() {
    // The original leg: the committed classes, run as they are, against the hand-computed paths.
    let original_dir = scratch_dir("original");
    std::fs::create_dir_all(&original_dir).expect("the scratch directory creates");
    for (name, bytes) in [("Tail.class", TAIL), ("TailMain.class", TAIL_MAIN)] {
        std::fs::write(original_dir.join(name), bytes).expect("the committed class writes");
    }
    let original = java(&original_dir, "TailMain");
    assert_eq!(
        original, ORIGINAL_RUN,
        "the original prints the three hand-computed paths of each member"
    );

    // The recovered leg: the whole `Tail` class as the Engine presents it, recompiled with the
    // driver's own source, run under the verifier.
    let recovered_dir = scratch_dir("recovered");
    std::fs::create_dir_all(&recovered_dir).expect("the scratch directory creates");
    let mut files = Vec::new();
    for (name, text) in [
        ("Tail.java", recover(TAIL, "Tail").text),
        ("TailMain.java", TAIL_MAIN_SOURCE.to_owned()),
    ] {
        let path = recovered_dir.join(name);
        std::fs::write(&path, text).expect("the scratch source writes");
        files.push(path);
    }
    javac(&recovered_dir, &files);
    let recovered = java(&recovered_dir, "TailMain");
    assert_eq!(
        recovered.lines().collect::<Vec<_>>(),
        original.lines().collect::<Vec<_>>(),
        "the recovered `Tail` runs the original paths under `-Xverify:all`, line for line"
    );
    std::fs::remove_dir_all(original_dir).ok();
    std::fs::remove_dir_all(recovered_dir).ok();
}
