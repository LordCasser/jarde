//! P3: a row of the exception table that names a `catch` type is a `catch`, not a resource header.
//!
//! `javac --release 8 -g:none` writes a plain `try`/`catch` as a protected range plus one row per
//! clause. When that range begins at the **first instruction of the method** there is no instruction
//! before it, so nothing the range's start could be the end of — it is no `try (…)` header, and the
//! `twr@1` rule's `resources()` refused the shape as `jre_guard_resource_init` instead: the arm was
//! quoted under that code and the handler was quoted as an uncovered block. The classification is
//! what this pins: a row no instruction precedes is not a resource header, the walk states its own
//! reason for the exception edge, and the named rows become the clauses of a `try` whose protected
//! range and handler bodies are recovered as ordinary regions.
//!
//! The other half of the same classification is the instruction that *does* precede the range: an
//! ordinary local assignment (`int x = 1;`) fills no resource either, and `initialisedBeforeTry` is
//! that shape — the statement before `x = 1` is what keeps the row's own reading to the store's own
//! statement, and the assignments are written before the `try` while the clause holds the handler's
//! `return x`. A store filled by `new Res()` or by a call keeps its verdict: a `try`-with-resources
//! whose close order cannot be proved stays a refusal and is never spelled as a user `catch`
//! (`tests/p3_guard.rs`'s swallowed-initialisation case and the guard suite pin that side).
//!
//! The texts below pin every member over the class bytes committed in
//! `tests/fixtures/p3-typed-catch/` (see its `README.md` for the command, the version and the
//! digest): one named clause (`namedCatch`), a range preceded by an ordinary assignment
//! (`initialisedBeforeTry`), two rows with one range and two handler entries, which are two clauses
//! in table order (`twoCatches`), one clause for two rows that share a handler (`multiCatch`), and
//! the control that must not change — an `any` row, which is neither a `catch` nor a `finally`
//! (`finallyIncrements`).
//!
//! `throw new` inside the `try` is still quoted ([`init.rs`]'s `new@1` is another change's work), so
//! nothing here requires the `throw` to be spelled. What is required is the structure around it: the
//! `if` and the `return` of the `try` block are inside the `try`, every clause names the row's own
//! class, and the clause bodies hold the statements their handlers run.
//!
//! The clause's own terminal `return` is the other half: when a named handler's two arms feed one
//! `ireturn` that nothing else enters, that return is the clause's last statement (its origin the
//! physical `ireturn`), not an uncovered block left outside the statement. The frozen
//! `Patrol2.multiCatch` and a real javac flat single named handler state it; a join the code after
//! the `try` reads is the control that keeps the refusal.

mod common;

use common::{ScratchDir, java_tool};
use jarde::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

/// The committed sample: javac 23.0.1, `--release 8 -g:none` (see the fixture's README for the
/// command, the 540 bytes and the SHA-256).
const SAMPLE: &[u8] = include_bytes!("fixtures/p3-typed-catch/v8/TypedCatch.class");

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("a committed fixture opens as a standalone CLASS")
}

/// One class-source presentation of one committed sample, under the entry point the CLI calls.
fn class_source_of(snapshot: &ArtifactSnapshot, name: &str) -> ClassSourceReport {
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
    match Engine::new()
        .class_source(slice::from_ref(snapshot), &request, &mut budget())
        .expect("a legal class-source request is answered")
    {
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
fn a_named_row_with_nothing_before_it_is_a_catch_not_a_resource_header() {
    // `namedCatch(I)I`'s row is `[0, 13) → 14 IllegalArgumentException`, and BCI 0 is the method's
    // own first instruction: there is no instruction before the protected range, so the row is no
    // resource header. Before this change the member was quoted under `jre_guard_resource_init`
    // ("the resource's own initialisation is not one statement …") with BCI 14 as an uncovered block;
    // the `try` header was never the shape.
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "TypedCatch");
    let text = text_of(&report, "namedCatch");
    let opened = at(text, "try {");
    let branch = at(text, "if (arg0 < 0) {");
    // The `return n` of the source's `try` block, inside the `try` and not only after it.
    let returned = at(text, "return arg0;");
    let clause = at(
        text,
        "} catch (java.lang.IllegalArgumentException local1) {",
    );
    let caught = at(text, "return -1;");
    assert!(
        opened < branch && branch < returned && returned < clause && clause < caught,
        "the `try` holds the branch and the return, and the clause follows it with the handler's \
         own return:\n{text}"
    );
    assert!(
        !text.contains("jre_guard_resource_init"),
        "a row nothing precedes is not a resource header:\n{text}"
    );
    assert!(
        !text.contains("try ("),
        "the statement has no resource header to write:\n{text}"
    );
    assert!(
        !text.contains("Throwable"),
        "the clause names the row's own class, never a superclass:\n{text}"
    );
    assert!(
        !text.contains("jarde: not recovered"),
        "the member is presented, not explained:\n{text}"
    );
    // A text with statements in it is `contains_statements`, and the explanation-only answer this
    // shape used to get is not.
    assert_eq!(
        run_of(&report, "namedCatch").content,
        RecoveryContent::ContainsStatements,
        "{text}"
    );
}

#[test]
fn a_store_before_the_protected_range_is_not_a_resource_header() {
    // `initialisedBeforeTry(I)I` runs `int y = 2; int x = 1;` before its protected range, so the
    // range begins at BCI 4 and the instruction immediately before it is `istore_2` — the store of
    // `x`, whose own statement stops where `y`'s begins. What the store writes is no resource's
    // value (`1` is pushed by a constant and nothing in that statement is a `new` or an invocation),
    // so the row is no header: the assignment is written **before** the `try` and the clause holds
    // the handler's `return x`.
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "TypedCatch");
    let text = text_of(&report, "initialisedBeforeTry");
    let assigned = at(text, "local2 = 1;");
    let opened = at(text, "try {");
    let clause = at(
        text,
        "} catch (java.lang.IllegalArgumentException local3) {",
    );
    let caught = at(text, "return local2;");
    assert!(
        assigned < opened && opened < clause && clause < caught,
        "the assignment is written before the `try`, and the clause holds the handler's own return \
         of the local that holds `1`:\n{text}"
    );
    assert!(
        !text.contains("jre_guard_resource_init"),
        "a store no `new` and no invocation produced is not a resource header:\n{text}"
    );
    assert_eq!(
        run_of(&report, "initialisedBeforeTry").content,
        RecoveryContent::ContainsStatements,
        "{text}"
    );
}

#[test]
fn two_rows_with_two_handlers_are_two_clauses_in_table_order() {
    // `twoCatches(I)I` declares `[0, 27) → 28 IllegalArgumentException` and
    // `[0, 27) → 31 IllegalStateException`: one protected range, two handler entries, and the table's
    // **order** is the priority the JVM dispatches in — so the clauses are written in that order,
    // each with its own body.
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "TypedCatch");
    let text = text_of(&report, "twoCatches");
    let opened = at(text, "try {");
    let first = at(
        text,
        "} catch (java.lang.IllegalArgumentException local1) {",
    );
    let first_body = at(text, "return -1;");
    let second = at(text, "} catch (java.lang.IllegalStateException local1) {");
    let second_body = at(text, "return -2;");
    assert!(
        opened < first && first < first_body && first_body < second && second < second_body,
        "both clauses are written, in exception-table order, each with its handler's body:\n{text}"
    );
    assert_eq!(
        text.matches("catch (").count(),
        2,
        "one clause per handler entry, and no more:\n{text}"
    );
    assert_eq!(
        run_of(&report, "twoCatches").content,
        RecoveryContent::ContainsStatements,
        "{text}"
    );
}

#[test]
fn two_rows_that_share_one_handler_are_one_multi_catch_clause() {
    // `multiCatch(I)I` declares `[0, 27) → 28 IllegalArgumentException` and
    // `[0, 27) → 28 IllegalStateException`: one protected range, **one handler entry**, two classes.
    // That is the multi-catch the compiler writes `catch (A | B n)`: one clause, in table order, and
    // the handler's body runs once — reading the rows as two clauses would walk and write that body
    // twice, which is a count the bytecode does not have.
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "TypedCatch");
    let text = text_of(&report, "multiCatch");
    let opened = at(text, "try {");
    let clause = at(
        text,
        "} catch (java.lang.IllegalArgumentException | java.lang.IllegalStateException local1) {",
    );
    let body = at(text, "return -3;");
    assert!(
        opened < clause && clause < body,
        "the one clause follows the protected range and holds the handler's body:\n{text}"
    );
    assert_eq!(
        text.matches("catch (").count(),
        1,
        "the two rows reach one handler entry, so they are one clause:\n{text}"
    );
    assert_eq!(
        text.matches("return -3;").count(),
        1,
        "and its body is walked, and written, once:\n{text}"
    );
    assert_eq!(
        run_of(&report, "multiCatch").content,
        RecoveryContent::ContainsStatements,
        "{text}"
    );
}

#[test]
fn a_catch_type_of_zero_becomes_neither_a_catch_nor_a_finally() {
    // `finallyIncrements(I)I`'s row is `[2, 4) → 11 any`: `catch_type == 0` is the catch-all a
    // `finally` copy is written under, and this build does not distinguish the two — it writes
    // neither clause for it, whatever the graph says about the row.
    //
    // P3 2.9, on the same member: the range holds `iload_0; istore_1` and covers no throwing
    // instruction, and the table states the row anyway — so the graph builds the record's edge from
    // the block its range intersects, and the copy at BCI 11 is a node the run **accounts for**
    // instead of four instructions that no block covered and no dead-node list named. The walk has no
    // clause to write around that edge (a catch-all row names no `catch` type), and 2.9 read that as
    // a region leaving through it: the whole body was quoted under `jre_region_exception_edge` and
    // the block the edge reaches was quoted beside it. What the change does **not** do is invent a
    // clause: neither `catch` nor `finally` appears, and the unaccounted-instruction quote the old
    // graph produced for a body like this one is gone.
    //
    // P3 2.15, on the same member: an edge **no instruction of the block can take** is not a way out
    // of it. Nothing in `[2, 4)` can raise, so no run enters the copy at BCI 11, and the four
    // statements the bytes hold are this method's normal flow: they are written again — the body the
    // run presented before 2.9 — and the copy the row reaches is named by the uncovered-blocks quote
    // like any other live block no statement reached. The pin below is the pre-2.9 presentation
    // restored, with 2.9's account of the handler kept as the `// @bytecode 11` quote.
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "TypedCatch");
    let text = text_of(&report, "finallyIncrements");
    // The body's own statements, in the order the block runs them. Before 2.15 the whole member was
    // quoted, so not one of these four was written.
    let declared = text
        .find("int local1 = 0;")
        .unwrap_or_else(|| panic!("the body's first statement is written:\n{text}"));
    let assigned = text
        .find("local1 = arg0;")
        .unwrap_or_else(|| panic!("the `try` body's own statement is written:\n{text}"));
    let incremented = text.find("local1 = local1 + 1;").unwrap_or_else(|| {
        panic!("the copy the compiler inlined after the range is written:\n{text}")
    });
    let returned = text
        .find("return local1;")
        .unwrap_or_else(|| panic!("the method's own return is written:\n{text}"));
    assert!(
        declared < assigned && assigned < incremented && incremented < returned,
        "the statements keep the order the block runs them in:\n{text}"
    );
    assert!(
        !text.contains("catch"),
        "an `any` row is not a clause:\n{text}"
    );
    // No `finally` clause: the member's own name contains the word, so what is checked is that no
    // `finally` *keyword* is written (`finally` is spelled in Java only as the clause that follows a
    // `try`, and the envelope's own comment lines are not statements), and then that the statements
    // themselves hold neither word.
    assert!(
        !text.contains("finally {"),
        "and it is not written as a `finally` clause either:\n{text}"
    );
    let run = run_of(&report, "finallyIncrements");
    assert!(
        !run.fallbacks
            .contains(&"jre_region_unaccounted_instruction"),
        "every instruction of this body is inside a block the graph holds: {:?}\n{text}",
        run.fallbacks
    );
    assert!(
        !run.fallbacks.contains(&"jre_region_exception_edge"),
        "the edge the catch-all row states is one no instruction of the block can take, so nothing \
         here leaves through it: {:?}\n{text}",
        run.fallbacks
    );
    assert!(
        run.fallbacks.contains(&"jre_region_uncovered_blocks"),
        "the copy the row reaches is a live block no statement of this body reaches: {:?}\n{text}",
        run.fallbacks
    );
    let quoted = |bci: u32| {
        text.lines()
            .filter_map(|line| line.trim().strip_prefix("// @bytecode "))
            .flat_map(|bcis| bcis.split_whitespace())
            .filter_map(|bci| bci.parse::<u32>().ok())
            .any(|cited| cited == bci)
    };
    assert!(
        quoted(11),
        "the block at BCI 11 — the copy nothing can enter — is named by the run's own quote: {text}"
    );
    for bci in [0, 18] {
        assert!(
            !quoted(bci),
            "the block at BCI {bci} is written as a statement, not quoted: {text}"
        );
    }
    assert_eq!(
        run.content,
        RecoveryContent::ContainsStatements,
        "no clause of this member is written, and the body's own statements are:\n{text}"
    );
}

/// The frozen patrol sample the third 2.2 negative was measured on: javac 23.0.1,
/// `--release 8 -g:none`, class bytes SHA-256
/// `4438f33df86d0359bf65531e47b137f9528bb1029a095c5280cef97c287b294f`, committed beside the
/// three-way analysis in `openspec/evidence/java-syntax-2026-09-26/`.
const PATROL2: &[u8] = include_bytes!(
    "../tests/fixtures/recovered-inputs/evidence/java-syntax-2026-09-26/Patrol2.class"
);

#[test]
fn a_multi_catch_handler_presents_its_terminal_return_and_covers_every_block() {
    // `Patrol2.multiCatch(I)I` catches `NumberFormatException | FileSystemException` in one
    // clause whose handler is `astore_1; aload_1; getMessage; ifnonnull 43` over
    // `iconst_1; goto 44` and `iconst_2`, meeting at the shared `ireturn` at BCI 44. The
    // conditional value that handler computes folds, and the `ireturn` the two arms feed is
    // entered by exactly those two arms and leaves by nothing, so the clause owns it: the
    // `return` is written inside the `catch`, its origin is that physical `ireturn`, and no
    // block of the method is left to the uncovered-blocks quote. Before the join was owned the
    // clause wrote an empty body and quoted BCI 44 outside the statement.
    let sample = open(PATROL2);
    let report = class_source_of(&sample, "Patrol2");
    let text = text_of(&report, "multiCatch");
    let header = at(
        text,
        "catch (java.lang.NumberFormatException | java.nio.file.FileSystemException e)",
    );
    let body = at(text, "return e.getMessage() == null ? 1 : 2;");
    let end = text[header..]
        .find("\n    }")
        .map(|at| header + at)
        .expect("the clause closes");
    assert!(
        header < body && body < end,
        "the terminal return is written inside the clause, under its header:\n{text}"
    );
    assert!(
        !text.contains("@bytecode"),
        "every block of the method is owned by a presented statement:\n{text}"
    );
    let run = run_of(&report, "multiCatch");
    assert_eq!(run.content, RecoveryContent::ContainsStatements, "{text}");
    assert_eq!(run.quality, Quality::Structured, "{text}");
    assert!(run.fallbacks.is_empty(), "{:?}", run.fallbacks);
    // The physical `ireturn` at BCI 44 is the return statement's own origin. The map indexes
    // the run's own text, which states the clause exactly as the assembled class does.
    let body = at(&run.text, "return e.getMessage() == null ? 1 : 2;");
    assert!(
        run.source_map
            .direct_of_bci(44)
            .iter()
            .any(|segment| segment.start() <= body && body < segment.end()),
        "BCI 44 publishes the clause's return:\n{}",
        run.text
    );
}

/// One real javac flat single named handler whose two arms feed one private terminal return.
/// `inlineReturn` has pure arms; `observe`'s arms each make one call, so a correct `return`
/// runs exactly the selected arm's effect. The runner exercises the normal path and both arms.
const CAUGHT_CHOICE: &str = r#"
public class CaughtChoice {
    public static int inlineReturn(int input, boolean alternate) {
        try {
            return 93 / input;
        } catch (ArithmeticException fault) {
            return alternate ? 19 : 31;
        }
    }

    public static int observe(int input, boolean alternate) {
        try {
            return 123 / input;
        } catch (ArithmeticException fault) {
            return alternate ? arm(13) : arm(46);
        }
    }

    static int arm(int value) {
        System.out.println("arm=" + value);
        return value * 2;
    }
}
"#;

const CAUGHT_CHOICE_RUNNER: &str = r#"
public class CallChoices {
    public static void main(String[] args) {
        for (int input : new int[] {0, -3, 6}) {
            for (boolean alternate : new boolean[] {false, true}) {
                System.out.println(input + "=" + CaughtChoice.inlineReturn(input, alternate)
                    + "," + CaughtChoice.observe(input, alternate));
            }
        }
    }
}
"#;

/// The same shape with the join shared: the `try` assigns a local, the handler's ternary
/// stores into it, and the `return` after the statement reads it. The store at the arms' join
/// is the code after the `try`, not a return the clause owns, so the clause keeps its refusal.
const CAUGHT_SHARED: &str = r#"
public class CaughtShared {
    public static int choose(int input, boolean alternate) {
        int total;
        try {
            total = 82 / input;
        } catch (ArithmeticException fault) {
            total = alternate ? 23 : 61;
        }
        return total + 5;
    }
}
"#;

/// The one named handler row of `(IZ)I` member `name` in a compiled class, from the public
/// bytecode inspection: its range and its handler entry.
fn named_handler_of(bytes: &[u8], name: &str) -> ExceptionHandlerFact {
    let code = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: model::JvmBytes(name.as_bytes().to_vec()),
            descriptor: model::JvmBytes(b"(IZ)I".to_vec()),
        },
        &mut budget(),
    )
    .unwrap_or_else(|_| panic!("{name}'s bytecode is inspected"));
    assert!(code.stopped_at.is_none(), "{:?}", code.diagnostics);
    let mut rows = code
        .exception_handlers
        .into_iter()
        .filter(|row| row.catch_type_index.is_some());
    let row = rows.next().expect("one named handler");
    assert!(rows.next().is_none(), "exactly one named handler");
    row
}

/// The `ireturn` BCIs of one `(IZ)I` member, in BCI order, read from the same inspection.
fn return_bcis_of(bytes: &[u8], name: &str) -> Vec<u32> {
    let code = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: model::JvmBytes(name.as_bytes().to_vec()),
            descriptor: model::JvmBytes(b"(IZ)I".to_vec()),
        },
        &mut budget(),
    )
    .unwrap_or_else(|_| panic!("{name}'s bytecode is inspected"));
    assert!(code.stopped_at.is_none(), "{:?}", code.diagnostics);
    code.instructions
        .iter()
        .filter(|instruction| (0xac..=0xaf).contains(&instruction.opcode))
        .map(|instruction| instruction.bci)
        .collect()
}

/// Where the `catch` clause of one member's text starts and ends, through its closing brace's
/// newline: a return statement's source-map segment ends with that newline.
fn catch_span(text: &str) -> std::ops::Range<usize> {
    let start = at(text, "catch (");
    let end =
        start + text[start..].find("\n    }\n").expect("the clause closes") + "\n    }\n".len();
    start..end
}

#[test]
fn a_named_handlers_two_arms_own_their_terminal_return_inside_the_catch() {
    let mut legs = vec![Jdk8::modern()];
    legs.extend(Jdk8::native());
    assert_eq!(legs[0].label, "modern", "modern --release 8 is mandatory");
    for jdk in &legs {
        let original = ScratchDir::new(&format!("caught-choice-{}-source", jdk.label));
        let choice = original.path().join("CaughtChoice.java");
        let runner = original.path().join("CallChoices.java");
        std::fs::write(&choice, CAUGHT_CHOICE).expect("the source is written");
        std::fs::write(&runner, CAUGHT_CHOICE_RUNNER).expect("the runner is written");
        jdk.compile_with(original.path(), &choice, std::slice::from_ref(&runner));
        let bytes = std::fs::read(original.path().join("CaughtChoice.class"))
            .expect("the class file is readable");
        let opened = open(&bytes);
        let report = class_source_of(&opened, "CaughtChoice");
        for name in ["inlineReturn", "observe"] {
            let row = named_handler_of(&bytes, name);
            let returns = return_bcis_of(&bytes, name);
            assert_eq!(
                returns.len(),
                2,
                "{name}: the body's and the handler's return"
            );
            let handler_return = returns[1];
            assert!(
                row.handler_bci < handler_return,
                "{name}: the second return is the handler's own"
            );
            let run = run_of(&report, name);
            let text = &run.text;
            let clause = catch_span(text);
            let body = &text[clause.clone()];
            assert!(
                body.contains("return ") && body.contains('?') && body.contains(':'),
                "{}: the clause presents the ternary return:\n{text}",
                jdk.label
            );
            assert!(
                !text.contains("@bytecode"),
                "{}: no block is left quoted:\n{text}",
                jdk.label
            );
            assert_eq!(run.quality, Quality::Structured, "{}:\n{text}", jdk.label);
            assert!(
                run.fallbacks.is_empty(),
                "{}: {:?}\n{text}",
                jdk.label,
                run.fallbacks
            );
            // The raw return source: the statement's primary origin is the physical `ireturn`.
            let statement = run
                .source_map
                .segments()
                .iter()
                .find(|segment| {
                    let slice = &text[segment.start()..segment.end()];
                    clause.start <= segment.start()
                        && segment.end() <= clause.end
                        && slice.trim_start().starts_with("return ")
                })
                .unwrap_or_else(|| {
                    panic!("{name}: the clause publishes a return statement:\n{text}")
                });
            let primary = statement.origin().primary().bci();
            assert_eq!(
                primary, handler_return,
                "{} {name}: the return's origin is the handler's own `ireturn`:\n{text}",
                jdk.label
            );
            assert_eq!(
                statement
                    .origin()
                    .primary()
                    .method()
                    .map(|method| method.descriptor.0.as_slice()),
                Some(b"(IZ)I".as_slice()),
                "{name}: the origin names the member its `ireturn` is in"
            );
            // The conditional value's segment is anchored on the `ireturn` it feeds (its primary)
            // and carries the test and both arms as derived sources — all the handler's own.
            let expression = run
                .source_map
                .segments()
                .iter()
                .find(|segment| text[segment.start()..segment.end()].contains('?'))
                .unwrap_or_else(|| {
                    panic!("{name}: the clause publishes the conditional value:\n{text}")
                });
            assert_eq!(
                expression.origin().primary().bci(),
                handler_return,
                "{} {name}: the value's consumer is the handler's `ireturn`:\n{text}",
                jdk.label
            );
            let row = named_handler_of(&bytes, name);
            let arms: Vec<u32> = expression
                .origin()
                .derived()
                .iter()
                .map(|origin| origin.bci())
                .collect();
            assert!(
                arms.iter().any(|bci| *bci == row.handler_bci + 1)
                    && arms.len() >= 3
                    && arms
                        .iter()
                        .all(|bci| *bci > row.handler_bci && *bci < handler_return),
                "{} {name}: the test and both arms map to the handler's own instructions, after \
                 {} and before {handler_return}: {arms:?}\n{text}",
                jdk.label,
                row.handler_bci
            );
        }
        // Both arms, the normal path, and the one-effect-per-arm contract: the unchanged class
        // text, recompiled in isolation, runs as the original does.
        let recovered = ScratchDir::new(&format!("caught-choice-{}-recovered", jdk.label));
        let recovered_source = recovered.path().join("CaughtChoice.java");
        let recovered_runner = recovered.path().join("CallChoices.java");
        std::fs::write(&recovered_source, &report.text).expect("the class text is written");
        std::fs::copy(&runner, &recovered_runner).expect("the runner is copied");
        jdk.compile_with(recovered.path(), &recovered_source, &[recovered_runner]);
        let expected = jdk.run(original.path(), "CallChoices");
        assert_eq!(
            jdk.run(recovered.path(), "CallChoices"),
            expected,
            "{}: the recompiled class runs as the original:\n{}",
            jdk.label,
            report.text
        );
        // Six summary lines (three inputs × two flags), then the two `arm=` effect lines the
        // `observe` failures print, each exactly once: only the selected arm runs.
        assert_eq!(expected.lines().count(), 8, "{expected}");
        assert_eq!(expected.matches("arm=13").count(), 1, "{expected}");
        assert_eq!(expected.matches("arm=46").count(), 1, "{expected}");
        assert!(
            expected.contains("6=15,20\n"),
            "the normal path returns both dividends and runs no arm:\n{expected}"
        );
        assert!(
            expected.contains("-3=-31,-41\n"),
            "a negative divisor returns both dividends and runs no arm:\n{expected}"
        );
        assert!(
            expected.contains("0=19,26\n") && expected.contains("0=31,92\n"),
            "the catch arms return their values with the selected effect once:\n{expected}"
        );
    }
}

#[test]
fn a_join_the_code_after_the_try_reads_is_not_the_handlers_terminal_return() {
    // The arms' join at BCI 20 is the `istore_2` the `return` after the statement reads; it
    // is not a terminal block, so the clause does not own it and the run keeps its refusal —
    // the same text and quote as before the terminal-return ownership existed.
    let jdk = Jdk8::modern();
    let original = ScratchDir::new("caught-shared-source");
    let source = original.path().join("CaughtShared.java");
    std::fs::write(&source, CAUGHT_SHARED).expect("the source is written");
    jdk.compile(original.path(), &source);
    let bytes = std::fs::read(original.path().join("CaughtShared.class")).expect("readable");
    let opened = open(&bytes);
    let report = class_source_of(&opened, "CaughtShared");
    let run = run_of(&report, "choose");
    assert_eq!(run.quality, Quality::Fallback, "{}", run.text);
    assert!(
        run.fallbacks.contains(&"jre_region_uncovered_blocks"),
        "the shared join stays the stated refusal: {:?}\n{}",
        run.fallbacks,
        run.text
    );
    assert!(
        run.text.contains("@bytecode 0 8 13 18 20 21"),
        "the handler's conditional store is still quoted, not presented as a return:\n{}",
        run.text
    );
}

/// One renamed, revalued and shifted `try` prefix. The lead call can throw the same exception the
/// clause catches; that throw is before the protected range, so it must escape the clause.
const SHIFTED_PREFIX_GUARD: &str = r#"
public final class ShiftedPrefixGuard {
    static int tally;

    static String mark(String token, int... parts) {
        System.out.println("mark=" + (++tally));
        if (token == null) {
            throw new IllegalStateException("mark");
        }
        return token + parts[0];
    }

    static void burst(boolean boom) {
        tally += 4;
        if (boom) {
            throw new IllegalStateException("burst");
        }
    }

    static int walk(String token, boolean boom) {
        int pad = 11;
        pad += 2;
        System.out.println("head=" + mark(token, 8, 5) + pad);
        try {
            System.out.println("core=" + mark("stay", 6, 1));
            burst(boom);
        } catch (IllegalStateException caught) {
            System.out.println(caught.getMessage());
        }
        return tally + pad;
    }

    public static void main(String[] args) {
        System.out.println(walk("alpha", false));
        System.out.println(walk("alpha", true));
        try {
            System.out.println(walk(null, false));
        } catch (IllegalStateException escaped) {
            System.out.println("escaped=" + escaped.getMessage());
        }
    }
}
"#;

/// Modern `javac --release 8` through [`java_tool`], or a JDK 8 named by `JAVA8_HOME` /
/// `java_home -v 1.8` when that discovery succeeds. A machine without JDK 8 keeps the modern leg.
struct Jdk8 {
    label: &'static str,
    home: Option<PathBuf>,
}

impl Jdk8 {
    fn modern() -> Self {
        Self {
            label: "modern",
            home: None,
        }
    }

    fn native() -> Option<Self> {
        let home = if let Some(home) = std::env::var_os("JAVA8_HOME") {
            let home = PathBuf::from(home);
            assert!(
                home.join("bin/javac").is_file() && home.join("bin/java").is_file(),
                "JAVA8_HOME must name a JDK 8 with bin/javac and bin/java: {}",
                home.display()
            );
            home
        } else {
            let output = Command::new("/usr/libexec/java_home")
                .args(["-v", "1.8"])
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            PathBuf::from(String::from_utf8(output.stdout).ok()?.trim())
        };
        assert!(
            home.join("bin/javac").is_file() && home.join("bin/java").is_file(),
            "native Java 8 discovery did not return a JDK with bin/javac and bin/java: {}",
            home.display()
        );
        Some(Self {
            label: "native",
            home: Some(home),
        })
    }

    fn tool(&self, name: &str) -> PathBuf {
        self.home
            .as_ref()
            .map_or_else(|| java_tool(name), |home| home.join("bin").join(name))
    }

    fn compile(&self, directory: &Path, source: &Path) {
        self.compile_with(directory, source, &[]);
    }

    /// [`Self::compile`] with further sources on the same invocation, so they see each other.
    fn compile_with(&self, directory: &Path, source: &Path, beside: &[PathBuf]) {
        let mut command = Command::new(self.tool("javac"));
        match &self.home {
            None => command.args(["--release", "8", "-g:none", "-Xlint:-options"]),
            Some(_) => command.args(["-g:none", "-source", "8", "-target", "8", "-Xlint:-options"]),
        };
        let output = command
            .arg("-d")
            .arg(directory)
            .arg(source)
            .args(beside)
            .output()
            .expect("javac starts");
        assert!(
            output.status.success(),
            "{} javac rejected {}:\n{}",
            self.label,
            source.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn run(&self, directory: &Path, class_name: &str) -> String {
        let output = Command::new(self.tool("java"))
            .args(["-Xverify:all", "-cp"])
            .arg(directory)
            .arg(class_name)
            .output()
            .expect("java starts");
        assert!(
            output.status.success(),
            "{} java failed {class_name}:\n{}",
            self.label,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("the run prints utf-8")
    }
}

fn named_handler(bytes: &[u8]) -> ExceptionHandlerFact {
    let code = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: model::JvmBytes(b"walk".to_vec()),
            descriptor: model::JvmBytes(b"(Ljava/lang/String;Z)I".to_vec()),
        },
        &mut budget(),
    )
    .expect("walk's bytecode is inspected");
    assert!(code.stopped_at.is_none(), "{:?}", code.diagnostics);
    let mut rows = code
        .exception_handlers
        .into_iter()
        .filter(|row| row.catch_type_index.is_some());
    let row = rows.next().expect("walk has a named handler");
    assert!(rows.next().is_none(), "walk has one named handler");
    assert!(row.start_bci < row.end_bci && row.handler_bci >= row.end_bci);
    row
}

fn saved_statement(text: &str, start: usize, end: usize) -> Option<&str> {
    let slice = text[start..end].trim();
    if slice.contains('\n') || slice.contains("try {") || !slice.contains(" saved") {
        return None;
    }
    let (lhs, _) = slice.trim_end_matches(';').split_once('=')?;
    let name = lhs.split_whitespace().nth(1)?;
    name.starts_with("saved").then_some(slice)
}

/// The lead before a named `try` is one physical block the body walks again. Saved values decided
/// on the first walk stay outside the protected range, and a different producer inside the range
/// is still declared there. Renaming, changing values and shifting the lead are one input; each
/// compiler's class is recovered on its own.
#[test]
fn a_try_prefix_binding_is_published_once_before_the_protected_range() {
    let mut legs = vec![Jdk8::modern()];
    legs.extend(Jdk8::native());
    assert_eq!(legs[0].label, "modern", "modern --release 8 is mandatory");
    for jdk in &legs {
        let original = ScratchDir::new(&format!("try-prefix-{}-source", jdk.label));
        let source = original.path().join("ShiftedPrefixGuard.java");
        std::fs::write(&source, SHIFTED_PREFIX_GUARD).expect("the source is written");
        jdk.compile(original.path(), &source);
        let bytes = std::fs::read(original.path().join("ShiftedPrefixGuard.class"))
            .expect("the class file is readable");
        let row = named_handler(&bytes);
        let opened = open(&bytes);
        let report = class_source_of(&opened, "ShiftedPrefixGuard");
        let run = run_of(&report, "walk");
        let text = &run.text;
        let try_at = at(text, "try {");
        let catch_at = at(text, "} catch (java.lang.IllegalStateException");
        assert!(
            text[..try_at].contains("\"head=\"") && !text[..try_at].contains("\"core=\""),
            "{}: the lead call stays before the protected range:\n{text}",
            jdk.label
        );
        assert!(
            text[try_at..catch_at].contains("\"core=\""),
            "{}: the protected call stays inside the try:\n{text}",
            jdk.label
        );
        let saved: Vec<_> = run
            .source_map
            .segments()
            .iter()
            .filter_map(|segment| {
                saved_statement(text, segment.start(), segment.end()).map(|slice| {
                    (
                        segment.start(),
                        segment.end(),
                        segment.origin().primary().bci(),
                        slice,
                    )
                })
            })
            .collect();
        let (prefix, body): (Vec<_>, Vec<_>) =
            saved.iter().partition(|(_, end, _, _)| *end <= try_at);
        let body: Vec<_> = body
            .into_iter()
            .filter(|(start, _, _, _)| *start >= try_at && *start < catch_at)
            .collect();
        assert!(
            !prefix.is_empty() && !body.is_empty(),
            "{}: lead and protected range each publish a saved value:\n{text}",
            jdk.label
        );
        let first = prefix
            .iter()
            .map(|(_, _, bci, _)| *bci)
            .min()
            .expect("the lead publishes a value");
        assert!(
            first < row.start_bci,
            "{}: the first saved publication BCI {first} is before the handler start {}:\n{text}",
            jdk.label,
            row.start_bci
        );
        assert!(
            run.source_map
                .direct_of_bci(first)
                .iter()
                .all(|segment| segment.end() <= try_at),
            "{}: BCI {first} is not published again inside the protected range:\n{text}",
            jdk.label
        );
        assert!(
            prefix.iter().all(|(_, _, bci, slice)| {
                let (lhs, rhs) = slice.trim_end_matches(';').split_once('=').unwrap();
                let name = lhs.split_whitespace().nth(1).unwrap();
                *bci < row.start_bci && rhs.trim() != name
            }),
            "{}: every lead binding keeps its original source before {}:\n{text}",
            jdk.label,
            row.start_bci
        );
        assert!(
            body.iter().all(|(_, _, bci, slice)| {
                let (lhs, rhs) = slice.trim_end_matches(';').split_once('=').unwrap();
                let name = lhs.split_whitespace().nth(1).unwrap();
                *bci >= row.start_bci && *bci < row.end_bci && rhs.trim() != name
            }),
            "{}: a protected binding keeps its own source inside [{}, {}):\n{text}",
            jdk.label,
            row.start_bci,
            row.end_bci
        );
        let prefix_bcis: std::collections::BTreeSet<_> =
            prefix.iter().map(|(_, _, bci, _)| *bci).collect();
        assert!(
            body.iter().all(|(_, _, bci, _)| !prefix_bcis.contains(bci)),
            "{}: the protected producer is a different physical source:\n{text}",
            jdk.label
        );
        let streams = |rows: &[(usize, usize, u32, &str)]| {
            rows.iter()
                .filter(|row| row.3.contains("java.lang.System.out"))
                .count()
        };
        assert_eq!(
            streams(&prefix),
            1,
            "{}: the lead stream is one physical source:\n{text}",
            jdk.label
        );
        assert_eq!(
            streams(&body),
            1,
            "{}: the protected println is another System.out source:\n{text}",
            jdk.label
        );
        assert_eq!(run.content, RecoveryContent::ContainsStatements, "{text}");
        assert!(
            run.fallbacks.is_empty(),
            "{}: the shifted prefix is presented: {:?}\n{text}",
            jdk.label,
            run.fallbacks
        );
        assert_eq!(run.quality, Quality::Structured, "{text}");

        let recovered = ScratchDir::new(&format!("try-prefix-{}-recovered", jdk.label));
        let recovered_source = recovered.path().join("ShiftedPrefixGuard.java");
        std::fs::write(&recovered_source, &report.text).expect("the class text is written");
        jdk.compile(recovered.path(), &recovered_source);
        let expected = jdk.run(original.path(), "ShiftedPrefixGuard");
        assert_eq!(
            jdk.run(recovered.path(), "ShiftedPrefixGuard"),
            expected,
            "{}: the unchanged class text matches the original run:\n{}",
            jdk.label,
            report.text
        );
        assert_eq!(
            expected.matches("core=").count(),
            2,
            "{}: the protected producer runs on the normal and protected-failure paths only:\n{expected}",
            jdk.label
        );
        assert!(
            expected.contains("escaped=mark\n") && expected.contains("burst\n"),
            "{}: the run covers the protected failure and the prefix exception escaping:\n{expected}",
            jdk.label
        );
    }
}
