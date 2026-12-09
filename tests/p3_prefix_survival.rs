//! P3 1.1/1.2: a proved prefix survives a local gap — the walk's own failure paths keep the
//! statements they already proved, and every live block stays named exactly once.
//!
//! # What the defect is
//!
//! `region.rs`'s `region_at_inner` builds one `Fallback` out of `prefix + current block` at every
//! `FallbackReason` return site and answers `next = None`. Two things follow:
//!
//! * the prefix — blocks the walk *proved* on its way to the gap — is quoted instead of written, so
//!   its statements leave the artifact even though nothing about them was in doubt;
//! * the method-level loop stops at the gap, and the walk's own `covers` check can drop a body it
//!   had claimed without anyone naming those blocks: a live block then belongs to **no** region,
//!   which is the one state the design's exactly-once invariant ("every live block is either a
//!   structured region or a fallback quote, never both and never neither") forbids.
//!
//! The class bytes committed in `tests/fixtures/p3-prefix-survival/` (see its `README.md` for the
//! command, the version, the 336 bytes and the SHA-256) state one method per half of that:
//!
//! * `guarded` is the case the entry point of this task named. `javac --release 8 -g:none` fuses
//!   `int x = 5;` with the branch that follows it into **one** canonical block (`[0, 6)`: the
//!   `iconst_5; istore_1` is the block's lead and `aload_0; instanceof; ifeq 13` its terminal), so
//!   the walk's `prefix` is empty here and the store is *already* written as a statement today —
//!   by `build.rs`'s `test_effects`, before the branch's condition is read. What this member's gap
//!   actually is is **build-side**: `instanceof` is `Operation::Other` (2c.9's work), so
//!   `Region::If`'s `test_expr` cannot render the condition and the whole region is quoted, which
//!   is why the quote it writes names the failing block's own start (BCI 0) beside the arms. This
//!   member therefore pins what is true of it — the store statement is in the text, the artifact
//!   is `contains_statements` and `fallback`, and the quote names the branch and both arms — and
//!   not the `Straight` + `Fallback` pair that only a walk-level failure produces (`loopThenBreak`
//!   below is that case).
//! * `loopThenBreak` is the walk-level case and the failing half of 1.1: the loop's shape is not
//!   one this subset proves (`break` leaves through a block outside the loop's own set), so
//!   `header_tested_loop`'s post-condition fails and the body it walked — block `[6, 15)`, which
//!   holds `x = x + n` and the `if (n == 5)` test — is dropped from the region list while its
//!   blocks stay claimed. Before 1.2 the text names the header, the break's `goto` block and the
//!   latch, and never names the body at all.
//!
//! A probe of every committed fixture in every test target (`region_at`'s failure paths printing
//! when a fallback is built from a non-empty prefix, and the walk's claimed set compared against
//! the blocks the released regions hold) found **no** method that hits either half today. Both
//! facts are why `loopThenBreak`, not `guarded`, is the red run this file pins.
//!
//! The third case was to be 1.1's other half: the graph-does-not-cover case must keep its
//! whole-method quote. `HistoricalControlFlow.finallyPath` (ECJ 4.6.1, v52) is not that body — the
//! `jsr`/`ret` subroutine is v45's, and this member's decode is inside two nodes of its graph, so
//! P3-R7's `jre_region_unaccounted_instruction` quote never fired for it. What kept it quoted was
//! P3 2.9's range-stated exception edge over a record no `may_throw` instruction of the body covers,
//! and P3 2.15 stops reading such an edge as a way out of its block: the body's statements are
//! written and the dead copy is named by the uncovered-blocks quote. The guard rail itself still
//! needs a body that really has the graph-hole shape (the v45 `finallyPath`, whose three dead nodes
//! `unaccounted_instructions` accounts for); re-pointing this case at one is the P3 1.1 owner's
//! follow-up, and the case below pins the measured 2.15 presentation until then.
//!
//! # 2026-09-26 supersession
//!
//! Both members above now present **whole**, and their pins were updated to that: `guarded`'s
//! condition renders since `recover-instanceof-expressions` (2c.9) made `instanceof` a value
//! expression, and `loopThenBreak`'s body walk succeeds since the loop-transfer work
//! (`present-proved-java-structure` 3.1's committed subset, pinned by `p3_loop_transfers`) reads a
//! `goto` leaving the loop's block set as the `break` it states. The walk-level half of 1.1/1.2
//! this file was created to pin — a proved prefix surviving a *walk* gap — has no committed fixture
//! left that exercises it; the exactly-once guard that stays green here is the dead-copy naming of
//! the third case, and re-pointing the walk-level pin at a real failure is the same owner
//! follow-up.
//!
//! # The walk-level pin, re-pointed
//!
//! The test at the end of this file closes that follow-up without a committed fixture: the class
//! is compiled by the test (`javac --release 8 -g:none`), a real `jre_region_loop_shape` gap is
//! produced behind a proved `invokestatic` prefix, and the prefix, the gap's quote and the
//! return's quote are checked against the instruction starts the public inspect of the same
//! snapshot reads — once for the original and once for a same-shape variant whose call, and with
//! it the gap, sits at a later BCI.

use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

/// The committed sample: javac 23.0.1, `--release 8 -g:none` (see the fixture's README for the
/// command, the 336 bytes and the SHA-256).
const SAMPLE: &[u8] = include_bytes!("fixtures/p3-prefix-survival/v8/Before.class");

/// The committed ECJ 4.6.1 v52 sample: its `finallyPath(I)I` holds the `jsr`/`ret` era's
/// subroutine, which the region pass refuses whole.
const HISTORICAL: &[u8] =
    include_bytes!("fixtures/historical/ecj-4.6.1/v52/HistoricalControlFlow.class");

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("the class opens as a standalone CLASS")
}

/// One class-source presentation of one class, under the request the CLI builds. `None` keeps
/// `class_source`'s own default evidence; `Some` asks `class_source_with_evidence` for it.
fn class_source_of(
    snapshot: &ArtifactSnapshot,
    name: &str,
    evidence: Option<&RecoveryEvidenceRequest>,
) -> ClassSourceReport {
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
    let mut budget = budget();
    let answered = match evidence {
        None => Engine::new().class_source(slice::from_ref(snapshot), &request, &mut budget),
        Some(evidence) => Engine::new().class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            evidence,
            &mut budget,
        ),
    }
    .expect("a legal class-source request is answered");
    match answered {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => panic!(
            "one committed sample answers one definition, got {} candidate(s)",
            candidates.candidates.len()
        ),
        OperationOutcome::Incomplete(candidates) => panic!(
            "one committed sample answers one definition, got an unfinished selection with {} candidate(s)",
            candidates.candidates.len()
        ),
    }
}

/// The member of one class, by the raw name its class file declares.
fn member<'a>(report: &'a ClassSourceReport, name: &str) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("no member `{name}` in the sample's method table"))
}

/// One member's own text in the assembled source.
fn text_of<'a>(report: &'a ClassSourceReport, name: &str) -> &'a str {
    &member(report, name).text
}

/// The recovery report of one member's own run.
fn run_of<'a>(report: &'a ClassSourceReport, name: &str) -> &'a RecoveryReport {
    match &member(report, name).outcome {
        ClassSourceOutcome::Recovered { report, .. } => report,
        other => panic!("`{name}` was read by its own run, got {other:?}"),
    }
}

/// Where one substring sits in one member's text, stated as the panic a missing one deserves.
fn at(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("the text presents `{needle}`:\n{text}"))
}

#[test]
fn a_store_inside_the_failing_block_is_still_a_statement() {
    // `guarded(Ljava/lang/Object;)I` is
    //
    // ```text
    // 0: iconst_5      6: ifeq 13
    // 1: istore_1      9: iload_1  10: iconst_1  11: iadd  12: ireturn
    // 2: aload_0      13: iload_1  14: ireturn
    // 3: instanceof
    // ```
    //
    // so the canonical graph is three blocks — `[0, 6)` (the store's lead **and** the branch),
    // `[9, 13)` (`return x + 1`) and `[13, 15)` (`return x`) — and the region walk presents the
    // branch as `if@1`. The member was pinned when `instanceof` (BCI 3) was still
    // `Operation::Other`: the condition could not render, the region was quoted, and this test
    // held the store statement beside that quote. Since `recover-instanceof-expressions` (2c.9)
    // made `instanceof` a value expression the condition renders, so the whole member presents:
    // the fused block's lead is still written as the statement in front of the branch (by
    // `test_effects`, the block's own lead — the fusion the module comment above describes), and
    // nothing is quoted any more.
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "Before", None);
    let text = text_of(&report, "guarded");
    at(text, "int local1 = 5;");
    at(text, "arg0 instanceof java.lang.String");
    at(text, "return local1 + 1;");
    at(text, "return local1;");
    assert!(
        !text.contains("@bytecode"),
        "the member presents whole, with no refused region left to quote:\n{text}"
    );
    assert_eq!(
        run_of(&report, "guarded").content,
        RecoveryContent::ContainsStatements,
        "{text}"
    );
    assert_eq!(
        run_of(&report, "guarded").quality,
        Quality::Structured,
        "{text}"
    );
}

#[test]
fn a_loop_whose_body_leaves_early_presents_its_break_and_exit() {
    // `loopThenBreak(I)I` is
    //
    // ```text
    //  0: iconst_0   6: iload_1   7: iload_0   8: iadd   9: istore_1
    //  1: istore_1  10: iload_0  11: iconst_5  12: if_icmpne 18
    //  2: iload_0   15: goto 25
    //  3: ifle 25   18: iload_0  19: iconst_1  20: isub  21: istore_0  22: goto 2
    //               25: iload_1  26: ireturn
    // ```
    //
    // and the canonical graph is `[0, 2)`, `[2, 6)` (the header), `[6, 15)` (the body: the store
    // `x = x + n` and the `if (n == 5)` test), `[15, 18)` (the `break`'s `goto`) and `[18, 25)`
    // (the latch). This member was the walk-level red run of 1.1/1.2: the body's walk dropped the
    // successor outside the loop's own block set (`15`), the loop's post-condition failed and the
    // body it had claimed was named nowhere. The loop-transfer work
    // (`present-proved-java-structure` 3.1's committed subset, pinned by `p3_loop_transfers`) now
    // reads that `goto` as the `break` it states, so the member presents whole: the store, the
    // loop, the `break` arm and the latch's decrement are all statements, and every live block is
    // claimed by the structure rather than named by a quote — the exactly-once invariant this file
    // exists for, satisfied with no refusal at all.
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "Before", None);
    let text = text_of(&report, "loopThenBreak");
    at(text, "int local1;");
    at(text, "local1 = 0;");
    at(text, "while (arg0 > 0)");
    at(text, "local1 = local1 + arg0;");
    at(text, "if (arg0 == 5)");
    at(text, "break;");
    at(text, "arg0 = arg0 - 1;");
    at(text, "return local1;");
    assert!(
        !text.contains("@bytecode"),
        "the member presents whole, with no refused region left to quote:\n{text}"
    );
    assert_eq!(
        run_of(&report, "loopThenBreak").content,
        RecoveryContent::ContainsStatements,
        "{text}"
    );
    assert_eq!(
        run_of(&report, "loopThenBreak").quality,
        Quality::Structured,
        "{text}"
    );
}
#[test]
fn a_dead_exception_edge_does_not_quote_the_block_the_bytes_state() {
    // This case was named "a body the graph does not cover stays a whole method quote", and its
    // premise no longer holds — for either half of it.
    //
    // `HistoricalControlFlow.finallyPath(I)I` (ECJ 4.6.1, class-file version **52**) does not hold
    // the `jsr`/`ret` subroutine the old comment named: that is the v45 body of the same fixture.
    // Its one row is `[0, 4) → 9 any`, a `finally` copy's catch-all over `iload_1; iconst_1; iadd;
    // istore_3`, and the graph holds nodes for both the body (`[0, 9)`) and the copy (`[9, …)`) —
    // every instruction the decode reads is inside one of them, so P3-R7's
    // `jre_region_unaccounted_instruction` whole-body quote never fired for this member. What kept
    // it quoted was P3 2.9's range-stated exception edge: a row **no** `may_throw` instruction of
    // the body covers is stated by its protected range, the walk read that edge as a way out of
    // block `[0, 9)`, and the whole method became quotes.
    //
    // P3 2.15 reads the same edge honestly: nothing in `[0, 4)` can raise, so no run of the block
    // enters the copy at BCI 9 and the edge is not a way out of it. The three statements the bytes
    // hold are the method's normal flow and are written — `int local3 = arg1 + 1;` is `[0, 4)`'s
    // own `iload_1; iconst_1; iadd; istore_3` — and the copy is named by the uncovered-blocks quote
    // like any other live block no statement reached.
    //
    // The guard rail 1.1/1.2 stated here — a body with instructions the graph does not account for
    // must stay a whole-method quote — is **not** exercised by this member any more (the graph does
    // account for it). Re-pointing it at a body that really has the graph-hole shape (the v45
    // `finallyPath`, whose three dead nodes `unaccounted_instructions` names) is a follow-up of the
    // P3 1.1 owner's.
    let sample = open(HISTORICAL);
    let report = class_source_of(&sample, "HistoricalControlFlow", None);
    let text = text_of(&report, "finallyPath");
    let added = text
        .find("int local3 = arg1 + 1;")
        .unwrap_or_else(|| panic!("the row's own statement is written:\n{text}"));
    let incremented = text.find("arg1 = arg1 + 2;").unwrap_or_else(|| {
        panic!("the copy the compiler inlined after the range is written:\n{text}")
    });
    let returned = text
        .find("return local3;")
        .unwrap_or_else(|| panic!("the method's own return is written:\n{text}"));
    assert!(
        added < incremented && incremented < returned,
        "the statements keep the order the blocks run them in:\n{text}"
    );
    assert!(
        text.contains("// @bytecode 9"),
        "the copy the row reaches is named by the run's own quote:\n{text}"
    );
    let run = run_of(&report, "finallyPath");
    assert!(
        run.fallbacks.contains(&"jre_region_uncovered_blocks"),
        "the block the record reaches is a live block no statement reached: {:?}\n{text}",
        run.fallbacks
    );
    assert!(
        !run.fallbacks
            .contains(&"jre_region_unaccounted_instruction"),
        "every instruction this member's decode reads is inside a node of the graph: {:?}\n{text}",
        run.fallbacks
    );
    assert_eq!(
        run.content,
        RecoveryContent::ContainsStatements,
        "the body's own statements are written, and the copy is quoted beside them:\n{text}"
    );
    assert_eq!(run.quality, Quality::Fallback, "{text}");
    assert_eq!(
        run.representation,
        Representation::Mixed,
        "the artifact still carries the reasons and the bytecode it quotes:\n{text}"
    );
}

/// The source of the walk-level case. `mixed`'s loop header reads `(a > 0 && b > 0) || count < 2`,
/// a test this subset does not prove, so the loop region is a real `jre_region_loop_shape` gap
/// behind the `first();` call the walk proved on its way to it. The runner runs the **original**
/// class under `-Xverify:all` to state its behaviour; the quoted presentation is never compiled.
const MIXED_SOURCE: &str = r#"public class Prefix {
    static int count;
    static void first() { count = 1; }
    static int mixed(int a, int b) {
        first();
        while ((a > 0 && b > 0) || count < 2) {
            count++;
            a--;
            b--;
        }
        return count;
    }
}
"#;
/// `first()` sets `count` to 1 and the loop stops at 2, so the right side of the `||` is true
/// once for `(0, 5)` and for `(1, 0)` — the left side is false for both — and `(3, 3)` runs
/// three turns on the left side alone: 4, then 2, then 2.
const MIXED_TRACE: &str = "4\n2\n2\n";

/// The variant of the same shape: every name, the stored value and the loop's bound change, and a
/// leading local moves the call — and with it the gap — three bytes later. The local joins the
/// proved prefix. `seed()` sets `total` to 2 and the loop stops at 4, so the right side of the
/// `||` runs two turns for `(0, 5)` and `(1, 0)`: 5, then 4, then 4.
const BLEND_SOURCE: &str = r#"public class PrefixProbe {
    static int total;
    static void seed() { total = 2; }
    static int blend(int left, int right) {
        int pad = 11;
        seed();
        while ((left > 0 && right > 0) || total < 4) {
            total++;
            left--;
            right--;
        }
        return total;
    }
}
"#;
const BLEND_TRACE: &str = "5\n4\n4\n";

const INVOKESTATIC: u8 = 0xb8;

/// A private directory under the system temp dir, removed with the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-prefix-survival-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("scratch directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The runner of one leg: three calls that state the loop's paths — the left side of the `||`
/// true, then the right side true through `a`, then through `b`.
fn runner_of(class: &str, method: &str) -> String {
    let calls = ["(3, 3)", "(0, 5)", "(1, 0)"]
        .map(|args| format!("        System.out.println({class}.{method}{args});\n"));
    format!(
        "class Runner {{\n    public static void main(String[] args) {{\n{}\n    }}\n}}\n",
        calls.concat()
    )
}

/// Compiles `source` with the runner of `class`.`method` in `dir` (`--release 8 -g:none`, the
/// flags the architect's run used), runs the runner against the **original** class under
/// `-Xverify:all` and requires `trace`; answers the class bytes.
fn compiled_and_verified(
    dir: &Path,
    class: &str,
    method: &str,
    source: &str,
    trace: &str,
) -> Vec<u8> {
    fs::create_dir_all(dir).expect("leg directory");
    fs::write(dir.join(format!("{class}.java")), source).expect("class source");
    fs::write(dir.join("Runner.java"), runner_of(class, method)).expect("runner source");
    let compiled = Command::new("javac")
        .args([
            "--release",
            "8",
            "-g:none",
            "-Xlint:-options",
            &format!("{class}.java"),
            "Runner.java",
        ])
        .current_dir(dir)
        .output()
        .expect("javac is installed");
    assert!(
        compiled.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp", ".", "Runner"])
        .current_dir(dir)
        .output()
        .expect("java is installed");
    assert!(
        run.status.success(),
        "the verifier refused or the runner failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8(run.stdout).expect("trace"), trace);
    fs::read(dir.join(format!("{class}.class"))).expect("compiled class")
}

/// One `(II)I` member's instructions, read by the public inspect of the same snapshot the
/// presentation reads: the instruction starts every assertion below is stated against.
fn instructions_of(snapshot: &ArtifactSnapshot, method: &str) -> Vec<InstructionFact> {
    let code = Engine::new()
        .inspect_method_bytecode(
            snapshot,
            ClassTarget::Root,
            MethodSelector {
                name: JvmBytes(method.as_bytes().to_vec()),
                descriptor: JvmBytes(b"(II)I".to_vec()),
            },
            &mut budget(),
        )
        .expect("the member's body is inspected")
        .inspection;
    assert!(code.stopped_at.is_none(), "{:?}", code.stopped_at);
    code.instructions
}

/// The one `invokestatic` of the member: the call the proved prefix ends with.
fn the_call(instructions: &[InstructionFact]) -> &InstructionFact {
    let [call] = instructions
        .iter()
        .filter(|instruction| instruction.opcode == INVOKESTATIC)
        .collect::<Vec<_>>()[..]
    else {
        panic!("exactly one invokestatic: {instructions:?}")
    };
    call
}

/// Every BCI a quoted body names on its `@bytecode` lines, in the order the body names them.
fn quoted_bcis(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|line| line.split("@bytecode").nth(1))
        .flat_map(|rest| rest.split_whitespace())
        .map(|token| token.parse::<u32>().expect("a quoted BCI is an integer"))
        .collect()
}

/// The walk-level pin: a proved prefix survives a real local gap.
///
/// `prefix_statements` are the statements the walk proved before the gap, in the order the text
/// writes them; the last is the `invokestatic` call. Everything the bytes state after that call is
/// either quoted exactly once under the two refusals or kept as a statement in front of them, and
/// the call's own statement is anchored at the call's own instruction. Answers the call's BCI, so
/// a variant whose call is displaced can be compared against the original.
fn assert_prefix_survives_the_gap(
    snapshot: &ArtifactSnapshot,
    class_name: &str,
    method: &str,
    prefix_statements: &[&str],
) -> u32 {
    let instructions = instructions_of(snapshot, method);
    let call = the_call(&instructions);
    let gap_bci = call.bci + call.width;
    let quoted = instructions
        .iter()
        .map(|instruction| instruction.bci)
        .filter(|bci| *bci >= gap_bci)
        .collect::<Vec<_>>();

    let report = class_source_of(snapshot, class_name, Some(&RecoveryEvidenceRequest::all()));
    let run = run_of(&report, method);
    assert_eq!(
        run.content,
        RecoveryContent::ContainsStatements,
        "{}",
        run.text
    );
    assert_eq!(run.quality, Quality::Fallback, "{}", run.text);
    assert_eq!(run.representation, Representation::Mixed, "{}", run.text);
    assert_eq!(
        run.fallbacks,
        ["jre_region_loop_shape", "jre_region_uncovered_blocks"],
        "{}",
        run.text
    );

    // The prefix is one structured region starting at the method's first instruction; the gap
    // begins at the first instruction after the call; the return is the other gap.
    let [prefix, gap, tail] = run.regions.as_slice() else {
        panic!(
            "a prefix, the loop's gap and the return's gap: {:?}",
            run.regions
        )
    };
    assert_eq!(prefix.bci, instructions[0].bci, "{:?}", run.regions);
    assert!(prefix.structured, "{:?}", run.regions);
    assert_eq!(gap.bci, gap_bci, "{:?}", run.regions);
    assert_eq!(gap.code, Some("jre_region_loop_shape"), "{:?}", run.regions);
    // The return's gap is the block after the loop's last block, and it holds the method's last
    // instruction — the return the bytes end with.
    let last = instructions[instructions.len() - 1].bci;
    assert!(
        gap.blocks.last().is_some_and(|block| block < &tail.bci),
        "{:?}",
        run.regions
    );
    assert!(
        instructions
            .iter()
            .any(|instruction| instruction.bci == tail.bci)
            && tail.bci <= last,
        "{:?}",
        run.regions
    );
    assert_eq!(
        tail.code,
        Some("jre_region_uncovered_blocks"),
        "{:?}",
        run.regions
    );

    // The prefix is written once, in order, in front of the quotes; nothing of the loop is.
    let call_statement = prefix_statements[prefix_statements.len() - 1];
    let first_quote = run
        .text
        .find("@bytecode")
        .unwrap_or_else(|| panic!("the gap is quoted:\n{}", run.text));
    let mut last = 0;
    for statement in prefix_statements {
        let at = run
            .text
            .find(statement)
            .unwrap_or_else(|| panic!("the prefix writes `{statement}`:\n{}", run.text));
        assert!(
            at >= last && at < first_quote,
            "`{statement}` is written once, before the quotes:\n{}",
            run.text
        );
        last = at;
    }
    assert_eq!(run.text.matches(call_statement).count(), 1, "{}", run.text);
    assert!(
        !run.text.contains("while") && !run.text.contains("if (") && !run.text.contains("{}"),
        "the refused loop emits no empty structure:\n{}",
        run.text
    );

    // Exactly once: every instruction after the call is named by the quotes, in BCI order; the
    // call and what precedes it are not quoted; and every instruction has visible source.
    assert_eq!(quoted_bcis(&run.text), quoted, "{}", run.text);
    for bci in instructions.iter().map(|instruction| instruction.bci) {
        assert!(
            !run.text_of_bci(bci).is_empty(),
            "BCI {bci} has no visible source:\n{}",
            run.text
        );
    }

    // The call's statement is anchored at the call's own instruction, directly (the expression
    // and the statement line it sits in), and no quote swallows it: nothing anchored at the gap
    // or after presents the call.
    let anchored = run
        .source_map
        .direct_of_bci(call.bci)
        .into_iter()
        .map(|segment| segment.text(&run.text).trim())
        .collect::<Vec<_>>();
    assert!(
        anchored.iter().any(|text| text.contains(call_statement)),
        "BCI {} anchors {anchored:?}:\n{}",
        call.bci,
        run.text
    );
    for bci in quoted {
        assert!(
            !run.text_of_bci(bci)
                .iter()
                .any(|text| text.contains(call_statement)),
            "BCI {bci} swallows the prefix:\n{}",
            run.text
        );
    }
    call.bci
}

#[test]
fn a_proved_call_prefix_survives_a_real_loop_shape_gap_in_both_legs() {
    // The original leg, then a same-shape variant — not an independent hold-out: other names and
    // values, and a leading local that moves the call — and with it the gap — to a later BCI. The
    // local is proved with the call, so the variant's prefix keeps it too.
    let scratch = Scratch::new();
    let original = compiled_and_verified(
        &scratch.0.join("original"),
        "Prefix",
        "mixed",
        MIXED_SOURCE,
        MIXED_TRACE,
    );
    let variant = compiled_and_verified(
        &scratch.0.join("variant"),
        "PrefixProbe",
        "blend",
        BLEND_SOURCE,
        BLEND_TRACE,
    );
    let call = assert_prefix_survives_the_gap(&open(&original), "Prefix", "mixed", &["first();"]);
    let shifted = assert_prefix_survives_the_gap(
        &open(&variant),
        "PrefixProbe",
        "blend",
        &["int local2 = 11;", "seed();"],
    );
    assert!(
        shifted > call,
        "the variant's call sits at BCI {shifted}, not later than the original's {call}"
    );
}
