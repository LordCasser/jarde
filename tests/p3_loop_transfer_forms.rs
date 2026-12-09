//! P3 3.1: the six loop-transfer shapes whose control flow crosses a loop's own edge.
//!
//! `break` is presented only where a physical branch leaves the loop, `continue` only where one
//! returns to the loop's head or latch, an exit out of an outer loop keeps its label, and a
//! `switch` written in a loop body is never the loop's own end. The frozen class holds one shape
//! per transfer:
//!
//! * `inside` — the `switch` is in the body and the latch (`arg0 = arg0 - 1`) stays *after* it,
//!   still inside the loop, with one `return` at the end.
//! * `caught` — a `try`/`catch` in the body, the latch written after the handler and still in the
//!   loop. The divisor `arg0 - 3` is what makes the handler reachable: at `arg0 == 3` the division
//!   throws and the catch arm runs.
//! * `out` — `case 1` leaves the loop by its label (`break loop`) and the `default` arm rejoins the
//!   head (`continue`), so the `switch` is not where the iteration ends.
//! * `stop` — a plain `break` of this loop only, in the `then` arm of a test that stays a test; the
//!   latch is written in the `else` arm and never folded into an `&&` condition.
//! * `skip` — `if (a[i] > 0) continue;` is presented as the empty `then` plus `else` the bytecode
//!   really is: javac's `continue` is the branch back to the head, so the text states the empty arm
//!   rather than a `continue` statement or a negated condition.
//! * `nestedBreak` — the inner loop's own `break`; the outer counted `for` is untouched.
//!
//! One property of the frozen `skip` matters to the run below: the `continue` is taken *before* the
//! only `i++`, so an array whose first element is positive never terminates. The presentation is
//! right to keep that shape, and the run therefore drives `skip` only on the inputs the source
//! finishes (zero, negative, empty and `null`); the positive arm is pinned structurally instead.

use jarde::*;
use jarde_jvm::ir::{Quality, Representation};
use jarde_reader::classfile::{class_facts, method_code_facts};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};

const FROZEN: &[u8] = include_bytes!("fixtures/p3-loop-transfer-forms/v8/LoopTransfers.class");
const FUSED_PREFIX: &[u8] = include_bytes!("fixtures/p3-loop-transfer-forms/AlignedLedger.class");

/// Every line `main` prints, in order: `inside`, `caught`, `out`, `stop`, `skip`, `nestedBreak` on
/// the inputs the frozen class is run with. `caught(3)` is the division-by-zero line.
const TABLE: &[i32] = &[
    14, 11, 2, 0, // inside(7), inside(5), inside(1), inside(0)
    13, -1, -37, -12, 0, // caught(7), caught(5), caught(3), caught(1), caught(0)
    27, 14, 0, 0, // out(7), out(5), out(1), out(0)
    13, 0, 1, 0, // stop(7), stop(5), stop(1), stop(0)
    0, -3, 0, 0, // skip({0}), skip({-1,-2}), skip({0,0}), skip({})
    6, 0, // nestedBreak(3), nestedBreak(0)
];

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn report(bytes: &[u8], class: &str) -> ClassSourceReport {
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("the committed class fixture opens");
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
    match Engine::new()
        .class_source(slice::from_ref(&snapshot), &request, &mut budget())
        .expect("the legal class-source request is answered")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("one committed class has one class-source result, got {other:?}"),
    }
}

fn member<'a>(source: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    source
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("no member `{name}`"))
}

fn recovered(member: &ClassSourceMethod) -> &RecoveryReport {
    match &member.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!(
            "`{}` must have a recovered body: {other:?}",
            String::from_utf8_lossy(&member.item.name.raw().0)
        ),
    }
}

/// The body of one named member, asserted whole: produced, structured, with no fallback and no
/// quoted region.
fn whole_body<'a>(source: &'a ClassSourceReport, name: &str) -> &'a RecoveryReport {
    let body = recovered(member(source, name));
    assert!(body.produced(), "{name}: {:?}", body.outcome);
    assert_eq!(body.representation, Representation::Java, "{name}");
    assert_eq!(body.quality, Quality::Structured, "{name}: {}", body.text);
    assert!(body.fallbacks.is_empty(), "{name}: {:?}", body.fallbacks);
    assert!(
        !body.text.contains("@bytecode") && !body.text.contains("// jarde:"),
        "{name} keeps a refused region:\n{}",
        body.text
    );
    body
}

/// A member's own statements: the block the presentation wraps the recovered body in, with the
/// member's header lines in front of it removed.
fn statements(text: &str) -> &str {
    let at = text
        .find("\n{")
        .unwrap_or_else(|| panic!("no recovered block in:\n{text}"))
        + 1;
    block_after(&text[at..], "")
}

/// The text between the brace that opens the block after `header` and the brace that closes it.
///
/// The presentation writes every recovered block with balanced braces, so this is the block's own
/// text and nothing else: what a shape keeps inside a loop body is asserted on it rather than on
/// the member's text as a whole.
fn block_after<'a>(text: &'a str, header: &str) -> &'a str {
    let at = text
        .find(header)
        .unwrap_or_else(|| panic!("no `{header}` in:\n{text}"))
        + header.len();
    let rest = text[at..]
        .strip_prefix('{')
        .unwrap_or_else(|| panic!("`{header}` is not followed by an opening brace:\n{text}"));
    let mut depth = 1usize;
    for (offset, character) in rest.char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[..offset];
                }
            }
            _ => {}
        }
    }
    panic!("`{header}` has no matching closing brace:\n{text}")
}

/// The statements of one `case`/`default` arm: from its label to the next label or the switch's
/// closing brace.
fn arm_after<'a>(switch: &'a str, label: &str) -> &'a str {
    let at = switch
        .find(label)
        .unwrap_or_else(|| panic!("no `{label}` in:\n{switch}"))
        + label.len();
    let rest = &switch[at..];
    let end = ["case ", "default:", "}"]
        .iter()
        .filter_map(|next| rest.find(next))
        .min();
    match end {
        Some(end) => &rest[..end],
        None => rest,
    }
}

fn method_code(
    bytes: &[u8],
    member: &ClassSourceMethod,
) -> jarde_reader::classfile::MethodCodeFacts {
    let mut budget = budget();
    let facts = class_facts(bytes, &mut budget).expect("class facts");
    let header = &facts.methods[member.item.index as usize];
    method_code_facts(bytes, header, &mut budget).expect("method code facts")
}

fn assert_fully_mapped(bytes: &[u8], member: &ClassSourceMethod) {
    let name = String::from_utf8_lossy(&member.item.name.raw().0);
    let descriptor = String::from_utf8_lossy(&member.item.descriptor.raw().0);
    let body = recovered(member);
    let code = method_code(bytes, member);
    assert!(
        code.stopped_at.is_none(),
        "{name}{descriptor} is read whole"
    );

    let mut mapped = BTreeSet::new();
    for segment in body.source_map.segments() {
        assert!(segment.start() <= segment.end());
        assert!(body.text.get(segment.start()..segment.end()).is_some());
        for anchor in std::iter::once(segment.origin().primary()).chain(segment.origin().derived())
        {
            mapped.insert(anchor.bci());
        }
    }

    let unexplained: Vec<u32> = code
        .instructions
        .iter()
        .map(|instruction| instruction.bci)
        .filter(|bci| !mapped.contains(bci))
        .collect();
    assert!(
        unexplained.is_empty(),
        "source map gap for {name}{descriptor}: missing BCIs {unexplained:?}\ntext:\n{}",
        body.text
    );
}

/// Locate the goto from the physical row and the source segment from the emitted try statement.
fn assert_try_exit_origin(bytes: &[u8], member: &ClassSourceMethod, handler_returns: bool) {
    let code = method_code(bytes, member);
    let [row] = code.exception_handlers.as_slice() else {
        panic!("expected one catch row")
    };
    let (index, exit) = code
        .instructions
        .iter()
        .enumerate()
        .find(|(_, i)| i.bci == row.end_bci)
        .unwrap();
    assert!(matches!(exit.opcode, 0xa7 | 0xc8));
    let target = exit
        .bci
        .checked_add_signed(code.operands()[index].branch_offset.unwrap())
        .unwrap();
    let last = code
        .instructions
        .iter()
        .find(|i| i.bci >= row.handler_bci && i.bci + i.width == target)
        .unwrap();
    assert_eq!(
        last.opcode == 0xac,
        handler_returns,
        "handler terminator {last:?}"
    );

    let body = recovered(member);
    let mut try_segments = body.source_map.segments().iter().filter(|segment| {
        body.text[segment.start()..segment.end()]
            .trim_start()
            .starts_with("try {")
    });
    let segment = try_segments.next().expect("mapped try statement");
    assert!(try_segments.next().is_none());
    assert_eq!(
        segment.origin().primary().method(),
        Some(&member.item.identity)
    );
    assert_ne!(segment.origin().primary().bci(), exit.bci);
    let derived = segment
        .origin()
        .derived()
        .iter()
        .find(|anchor| anchor.bci() == exit.bci);
    if handler_returns {
        assert!(derived.is_none(), "returning handler gave its try the goto");
    } else {
        assert_eq!(
            derived.expect("range-end goto on try").method(),
            Some(&member.item.identity)
        );
    }
}

#[test]
fn a_straight_lead_sharing_the_raw_try_block_maps_its_range_end_goto() {
    let source = report(FUSED_PREFIX, "AlignedLedger");
    let member = member(&source, "reachUpdate");
    let body = whole_body(&source, "reachUpdate");
    assert_fully_mapped(FUSED_PREFIX, member);
    assert_try_exit_origin(FUSED_PREFIX, member, false);
    let code = method_code(FUSED_PREFIX, member);
    let [row] = code.exception_handlers.as_slice() else {
        panic!("expected one catch row")
    };
    let prefix_store = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci + instruction.width == row.start_bci)
        .expect("one physical lead instruction immediately precedes the protected range");
    let try_segment = body
        .source_map
        .segments()
        .iter()
        .find(|segment| {
            body.text[segment.start()..segment.end()]
                .trim_start()
                .starts_with("try {")
        })
        .expect("the try statement has a source span");
    let prefix_segment = body
        .source_map
        .segments()
        .iter()
        .find(|segment| {
            std::iter::once(segment.origin().primary())
                .chain(segment.origin().derived())
                .any(|anchor| anchor.bci() == prefix_store.bci)
        })
        .expect("the physical prefix store has a source span");
    assert!(
        prefix_segment.end() <= try_segment.start(),
        "the prefix statement ends before the try span:\n{}",
        body.text
    );
    assert!(
        body.text[prefix_segment.start()..prefix_segment.end()]
            .trim_end()
            .ends_with(';'),
        "the mapped prefix span is a statement:\n{}",
        body.text
    );
}

#[test]
fn every_member_of_the_frozen_class_is_structured_and_fully_mapped() {
    let source = report(FROZEN, "LoopTransfers");
    for name in [
        "<init>",
        "main",
        "inside",
        "caught",
        "out",
        "stop",
        "skip",
        "nestedBreak",
    ] {
        whole_body(&source, name);
        assert_fully_mapped(FROZEN, member(&source, name));
    }
    assert!(
        !source.text.contains("// jarde: not recovered"),
        "no member of the class is refused:\n{}",
        source.text
    );
}

#[test]
fn a_switch_inside_the_body_leaves_the_latch_in_the_loop() {
    let source = report(FROZEN, "LoopTransfers");
    let inside = whole_body(&source, "inside");
    let body = block_after(&inside.text, "while (arg0 > 0) ");
    let switch_at = body
        .find("switch (arg0 % 3) ")
        .unwrap_or_else(|| panic!("the switch is not in the loop body:\n{}", inside.text));
    let latch_at = body
        .find("arg0 = arg0 - 1;")
        .unwrap_or_else(|| panic!("the latch is not in the loop body:\n{}", inside.text));
    assert!(
        switch_at < latch_at,
        "the latch must stay after the switch:\n{}",
        inside.text
    );
    assert_eq!(
        body[latch_at..].trim_end(),
        "arg0 = arg0 - 1;",
        "the latch is the body's own last statement:\n{}",
        inside.text
    );
    assert!(
        body[..switch_at].trim().is_empty(),
        "nothing but the switch precedes the latch in the body:\n{}",
        inside.text
    );
    assert_eq!(
        inside.text.matches("return").count(),
        1,
        "the method has one return, after the loop:\n{}",
        inside.text
    );
    assert!(
        statements(&inside.text)
            .trim_end()
            .ends_with("return local1;"),
        "the one return is written after the loop:\n{}",
        inside.text
    );
}

#[test]
fn a_handler_in_the_body_keeps_the_latch_in_the_loop() {
    let source = report(FROZEN, "LoopTransfers");
    assert_try_exit_origin(FROZEN, member(&source, "caught"), false);
    let caught = whole_body(&source, "caught");
    let body = block_after(&caught.text, "while (arg0 > 0) ");
    let try_at = body
        .find("try ")
        .unwrap_or_else(|| panic!("no try in the loop body:\n{}", caught.text));
    let catch_at = body
        .find("catch (java.lang.RuntimeException local2) ")
        .unwrap_or_else(|| panic!("the handler is not in the loop body:\n{}", caught.text));
    let latch_at = body
        .find("arg0 = arg0 - 1;")
        .unwrap_or_else(|| panic!("the latch is not in the loop body:\n{}", caught.text));
    assert!(
        try_at < catch_at && catch_at < latch_at,
        "the latch is written after the handler, still in the loop:\n{}",
        caught.text
    );
    assert_eq!(
        body[latch_at..].trim_end(),
        "arg0 = arg0 - 1;",
        "the latch is the body's own last statement:\n{}",
        caught.text
    );
    assert_eq!(
        caught.text.matches("return").count(),
        1,
        "the method has one return, after the loop:\n{}",
        caught.text
    );
    let protected = block_after(&body[try_at..], "try ");
    assert!(
        protected.contains("24 / (arg0 - 3)"),
        "the throwing expression is the protected region:\n{}",
        caught.text
    );
}

#[test]
fn a_labeled_break_leaves_the_loop_and_the_arm_rejoins_its_head() {
    let source = report(FROZEN, "LoopTransfers");
    let out = whole_body(&source, "out");
    let body = block_after(&out.text, "loop: while (arg0 > 0) ");
    assert!(
        out.text.contains("loop: while (arg0 > 0) "),
        "the exit keeps the loop's label:\n{}",
        out.text
    );
    assert_eq!(
        out.text.matches("break loop;").count(),
        1,
        "the exit out of the loop is written once, with its label:\n{}",
        out.text
    );
    assert!(
        !out.text.contains("break;"),
        "no bare break stands for the labeled exit:\n{}",
        out.text
    );
    let switch_body = block_after(body, "switch (arg0) ");
    let case = arm_after(switch_body, "case 1:");
    assert!(
        case.trim() == "break loop;",
        "`case 1` leaves the loop:\n{}",
        out.text
    );
    let default = arm_after(switch_body, "default:");
    assert!(
        default.trim_end().ends_with("continue;"),
        "the `default` arm rejoins the head, so the switch is not the loop's end:\n{}",
        out.text
    );
    assert!(
        default.contains("arg0 = arg0 - 1;"),
        "the latch is written in the arm that rejoins the head:\n{}",
        out.text
    );
}

#[test]
fn a_plain_break_leaves_this_loop_and_its_test_stays_a_test() {
    let source = report(FROZEN, "LoopTransfers");
    let stop = whole_body(&source, "stop");
    let body = block_after(&stop.text, "while (arg0 > 0) ");
    let then = block_after(body, "if (arg0 == 5) ");
    assert!(
        then.trim() == "break;",
        "the test's own arm holds the one break:\n{}",
        stop.text
    );
    let other = block_after(body, "else ");
    assert!(
        other.contains("arg0 = arg0 - 1;"),
        "the latch is the other arm:\n{}",
        stop.text
    );
    assert!(
        !stop.text.contains("&&") && !stop.text.contains("||"),
        "the test is not folded into a compound condition:\n{}",
        stop.text
    );
    assert!(
        !stop.text.contains("break loop"),
        "a break of this loop needs no label:\n{}",
        stop.text
    );
    assert_eq!(
        body.matches("break").count(),
        1,
        "the loop is left at one point only:\n{}",
        stop.text
    );
}

#[test]
fn a_continue_of_the_head_is_the_empty_then_arm_the_branch_is() {
    let source = report(FROZEN, "LoopTransfers");
    let skip = whole_body(&source, "skip");
    let body = block_after(&skip.text, "while (local2 < arg0.length) ");
    let then = block_after(body, "if (arg0[local2] > 0) ");
    assert!(
        then.trim().is_empty(),
        "the continue's own arm is empty:\n{}",
        skip.text
    );
    let other = block_after(body, "else ");
    assert!(
        other.contains("local1 = local1 + arg0[local2];") && other.contains("local2 = local2 + 1;"),
        "the else arm holds the accumulation and the increment:\n{}",
        skip.text
    );
    assert!(
        !skip.text.contains("continue"),
        "the branch to the head is not rewritten as a continue statement:\n{}",
        skip.text
    );
}

#[test]
fn an_inner_break_leaves_the_inner_loop_only() {
    let source = report(FROZEN, "LoopTransfers");
    let nested = whole_body(&source, "nestedBreak");
    let outer = block_after(
        &nested.text,
        "for (local2 = 0; local2 < arg0; local2 = local2 + 1) ",
    );
    let inner = block_after(outer, "while (local3 < arg0) ");
    let then = block_after(inner, "if (local3 > local2) ");
    assert!(
        then.trim() == "break;",
        "the inner loop's own break is in its own body:\n{}",
        nested.text
    );
    assert_eq!(
        inner.matches("break").count(),
        1,
        "the inner loop is left at one point:\n{}",
        nested.text
    );
    assert!(
        !nested.text.contains("break loop"),
        "the outer counted loop is not crossed by a label:\n{}",
        nested.text
    );
    assert!(
        outer.contains("local3 = 0;"),
        "the inner loop's own initialisation stays in the outer body:\n{}",
        nested.text
    );
    assert_eq!(
        nested.text.matches("return").count(),
        1,
        "the method has one return, after both loops:\n{}",
        nested.text
    );
}

// ---------------------------------------------------------------------------------------------
// Whole-class round trip. The frozen class is written to a directory, the recovered text is
// compiled from the same whole-class presentation, and both runs answer the same on every input
// the frozen source finishes — including the one array that throws.
// ---------------------------------------------------------------------------------------------

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-loop-transfer-forms-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a private compilation directory is created");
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

fn compile_source(dir: &Path, file: &str, text: &str) -> std::result::Result<(), String> {
    fs::write(dir.join(file), text).expect("the source is written");
    let output = Command::new("javac")
        .args(["--release", "8", "-nowarn", "-Xlint:-options"])
        .arg("-d")
        .arg(dir)
        .arg(dir.join(file))
        .output()
        .expect("javac runs");
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

/// One run of a class's own `main`; `args` selects the arm it runs.
fn run_main(dir: &Path, class: &str, args: &[&str]) -> std::process::Output {
    Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(dir)
        .arg(class)
        .args(args)
        .output()
        .expect("java runs")
}

#[test]
#[ignore = "compiles and executes the early-return handler control; needs the installed JDK"]
fn a_returning_handler_does_not_give_the_try_a_shared_exit() {
    let dir = TempDir::new("returning-handler");
    let control = r#"public class EarlyCatch {
        static int divide(int n) {
            int result;
            try { result = 18 / n; } catch (ArithmeticException e) { return -1; }
            return result + 2;
        }
        public static void main(String[] args) {
            System.out.println(divide(3));
            System.out.println(divide(0));
        }
    }"#;
    compile_source(dir.path(), "EarlyCatch.java", control).unwrap();
    let run = run_main(dir.path(), "EarlyCatch", &[]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"8\n-1\n");
    let bytes = fs::read(dir.path().join("EarlyCatch.class")).unwrap();
    let source = report(&bytes, "EarlyCatch");
    whole_body(&source, "divide");
    assert_try_exit_origin(&bytes, member(&source, "divide"), true);
}

fn table_text() -> String {
    TABLE.iter().map(|value| format!("{value}\n")).collect()
}

#[test]
#[ignore = "compiles and runs the recovered class beside the original; needs the installed JDK"]
fn the_recovered_class_answers_as_the_original_class() {
    let source = report(FROZEN, "LoopTransfers");
    for member in &source.methods {
        whole_body(&source, &String::from_utf8_lossy(&member.item.name.raw().0));
        assert_fully_mapped(FROZEN, member);
    }
    assert!(
        !source.text.contains("// jarde: not recovered"),
        "no member is refused:\n{}",
        source.text
    );

    let want = TempDir::new("want");
    fs::write(want.path().join("LoopTransfers.class"), FROZEN)
        .expect("the frozen class is written");

    let got = TempDir::new("got");
    if let Err(stderr) = compile_source(got.path(), "LoopTransfers.java", &source.text) {
        panic!(
            "the recovered class does not compile:\n{stderr}\n{}",
            source.text
        );
    }

    let original = run_main(want.path(), "LoopTransfers", &[]);
    assert!(
        original.status.success(),
        "the frozen class runs:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&original.stdout),
        String::from_utf8_lossy(&original.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&original.stdout),
        table_text(),
        "the frozen class answers the table this test pins"
    );

    let recovered = run_main(got.path(), "LoopTransfers", &[]);
    assert!(
        recovered.status.success(),
        "the recovered class verifies and runs:\nstdout: {}\nstderr: {}\n{}",
        String::from_utf8_lossy(&recovered.stdout),
        String::from_utf8_lossy(&recovered.stderr),
        source.text
    );
    assert_eq!(
        String::from_utf8_lossy(&recovered.stdout),
        String::from_utf8_lossy(&original.stdout),
        "the recovered class answers line by line as the original does:\n{}",
        source.text
    );

    // The one input that throws: a null array. Both sides fail in `skip`, and both fail at the
    // first read of `a.length` — the helpful message the JVM prints names that read.
    let original_null = run_main(want.path(), "LoopTransfers", &["null"]);
    let recovered_null = run_main(got.path(), "LoopTransfers", &["null"]);
    assert!(
        !original_null.status.success() && !recovered_null.status.success(),
        "a null array cannot enter the loop:\noriginal: {:?}\nrecovered: {:?}",
        original_null.status,
        recovered_null.status
    );
    assert_eq!(
        original_null.status.code(),
        recovered_null.status.code(),
        "both runs fail the same way"
    );
    assert_eq!(
        String::from_utf8_lossy(&original_null.stdout),
        String::from_utf8_lossy(&recovered_null.stdout),
        "neither side prints a line before the throw"
    );
    assert!(
        original_null.stdout.is_empty() && recovered_null.stdout.is_empty(),
        "the throw precedes every read: {:?} {:?}",
        String::from_utf8_lossy(&original_null.stdout),
        String::from_utf8_lossy(&recovered_null.stdout)
    );
    for (side, output) in [("original", &original_null), ("recovered", &recovered_null)] {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("java.lang.NullPointerException"),
            "{side} throws the null read: {stderr}"
        );
        assert!(
            stderr.contains("at LoopTransfers.skip("),
            "{side} throws inside `skip`: {stderr}"
        );
        assert!(
            stderr.contains("array length"),
            "{side} throws at the first read of `a.length`: {stderr}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The same six shapes under another class and member names, other constants and statements that
// shift every offset: what the assertions above pin has to be the structure, not this fixture's
// own names and numbers.
// ---------------------------------------------------------------------------------------------

const SHIFTED: &str = r#"public class ShiftedForms {
    public static int within(int arg0) {
        int r = 0;
        int pad = 3;
        pad = pad + 1;
        while (arg0 > 0) {
            switch (arg0 % 4) {
                case 0: r += 1; break;
                case 1: r += 2; break;
                default: r += pad;
            }
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int handled(int arg0) {
        int r = 0;
        int pad = 3;
        pad = pad + 1;
        while (arg0 > 0) {
            try { r += 30 / (arg0 - 2); } catch (RuntimeException e) { r -= pad; }
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int depart(int arg0) {
        int r = 0;
        int pad = 3;
        pad = pad + 1;
        loop:
        while (arg0 > 0) {
            switch (arg0) {
                case 1: break loop;
                default: r += arg0 + pad;
            }
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int halt(int arg0) {
        int r = 0;
        int pad = 3;
        pad = pad + 1;
        while (arg0 > 0) {
            if (arg0 == 4) break;
            r += arg0 + pad;
            arg0 = arg0 - 1;
        }
        return r;
    }
    public static int hop(int[] a) {
        int r = 0;
        int i = 0;
        int pad = 3;
        pad = pad + 1;
        while (i < a.length) {
            if (a[i] > 2) continue;
            r += a[i] + pad;
            i++;
        }
        return r;
    }
    public static int innerExit(int n) {
        int c = 0;
        int pad = 3;
        pad = pad + 1;
        for (int i = 0; i < n; i++) {
            for (int j = 0; j < n; j++) {
                if (j >= i) break;
                c += pad;
            }
        }
        return c;
    }
    public static void main(String[] args) {
        System.out.println(within(7));
        System.out.println(within(1));
        System.out.println(handled(5));
        System.out.println(handled(2));
        System.out.println(handled(0));
        System.out.println(depart(9));
        System.out.println(depart(1));
        System.out.println(halt(9));
        System.out.println(halt(4));
        int[] values = new int[] {2, -1, 0};
        System.out.println(hop(values));
        System.out.println(hop(new int[0]));
        System.out.println(innerExit(4));
    }
}
"#;

#[test]
#[ignore = "compiles a renamed, re-valued and shifted copy of the six shapes and runs the recovery against it; needs the installed JDK"]
fn renamed_revalued_and_shifted_forms_recover_and_run_alike() {
    let dir = TempDir::new("shifted");
    if let Err(stderr) = compile_source(dir.path(), "ShiftedForms.java", SHIFTED) {
        panic!("the shifted fixture compiles:\n{stderr}");
    }
    let bytes = fs::read(dir.path().join("ShiftedForms.class")).expect("the shifted class reads");
    let source = report(&bytes, "ShiftedForms");
    assert_try_exit_origin(&bytes, member(&source, "handled"), false);
    for member in &source.methods {
        whole_body(&source, &String::from_utf8_lossy(&member.item.name.raw().0));
        assert_fully_mapped(&bytes, member);
    }
    assert!(
        !source.text.contains("// jarde: not recovered"),
        "no member of the shifted class is refused:\n{}",
        source.text
    );

    let within = whole_body(&source, "within");
    let body = block_after(statements(&within.text), "while (arg0 > 0) ");
    assert!(
        body.contains("switch (arg0 % 4) "),
        "the switch is in the body:\n{}",
        within.text
    );
    assert!(
        body.trim_end().ends_with("arg0 = arg0 - 1;"),
        "the latch stays the body's last statement:\n{}",
        within.text
    );

    let depart = whole_body(&source, "depart");
    assert!(
        depart.text.contains("loop: while (arg0 > 0) "),
        "the exit keeps the loop's label:\n{}",
        depart.text
    );
    assert_eq!(
        depart.text.matches("break loop;").count(),
        1,
        "one labeled exit:\n{}",
        depart.text
    );
    assert!(
        depart.text.contains("continue;"),
        "the other arm rejoins the head:\n{}",
        depart.text
    );

    let halt = whole_body(&source, "halt");
    assert!(
        !halt.text.contains("&&"),
        "the test is not folded into a compound condition:\n{}",
        halt.text
    );
    let then = block_after(
        block_after(statements(&halt.text), "while (arg0 > 0) "),
        "if (arg0 == 4) ",
    );
    assert_eq!(
        then.trim(),
        "break;",
        "the test's own arm holds the break:\n{}",
        halt.text
    );

    let hop = whole_body(&source, "hop");
    let hop_body = block_after(statements(&hop.text), "while (local2 < arg0.length) ");
    let then = block_after(hop_body, "if (arg0[local2] > 2) ");
    assert!(
        then.trim().is_empty(),
        "the branch to the head is still the empty arm:\n{}",
        hop.text
    );

    let inner = whole_body(&source, "innerExit");
    assert!(
        inner.text.contains("break;") && !inner.text.contains("break loop"),
        "the inner break stays unlabelled:\n{}",
        inner.text
    );

    let got = TempDir::new("shifted-got");
    if let Err(stderr) = compile_source(got.path(), "ShiftedForms.java", &source.text) {
        panic!(
            "the recovered shifted class does not compile:\n{stderr}\n{}",
            source.text
        );
    }
    let original = run_main(dir.path(), "ShiftedForms", &[]);
    let recovered = run_main(got.path(), "ShiftedForms", &[]);
    assert!(
        original.status.success() && recovered.status.success(),
        "both sides run:\noriginal: {}\nrecovered: {}\n{}",
        String::from_utf8_lossy(&original.stderr),
        String::from_utf8_lossy(&recovered.stderr),
        source.text
    );
    assert_eq!(
        String::from_utf8_lossy(&recovered.stdout),
        String::from_utf8_lossy(&original.stdout),
        "the recovered shifted class answers line by line as the original does:\n{}",
        source.text
    );
}
