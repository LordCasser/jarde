//! P3 2.11: `try (Res r = …) { … } catch (E e) { … }` — a resource header with a user `catch`.
//!
//! `read([B)I` is the commonest resource idiom there is: `try (InputStream in = new
//! ByteArrayInputStream(data)) { return in.read(); } catch (IOException e) { return -1; }`. javac
//! writes **four** exception-table rows for it, and only two of them are the user's `catch`:
//!
//! ```text
//!   from    to  target type
//!      9    14      20   Class java/lang/Throwable     <- the compiler's cleanup of the header
//!     21    25      28   Class java/lang/Throwable     <- ... and the close's own self-protection
//!      0    18      36   Class java/io/IOException     <- the source's `catch`, split in two
//!     20    36      36   Class java/io/IOException     <- ... because the code between cannot raise
//! ```
//!
//! The two `IOException` rows are **one** clause the compiler split around the `iload_2; ireturn` of
//! the statement's tail. The guard reads them as the clause of the whole construct when they name one
//! class, reach one handler, the first begins no later than the resource's initialisation, the last
//! ends at the cleanup's rethrow and every instruction between that may throw lies in one of them
//! (`split_whole_construct`, `region/guard/mod.rs`); the clause's rows then join the statement's own
//! before the cleanup blocks are audited, and must follow every synthetic row in the table. The
//! shapes that are not one clause — two clauses, a multi-catch, a clause and a `finally`, a clause
//! body with a branch — keep the refusal: no partial TWR, no disguised catch, physical BCIs kept.
//!
//! The committed samples are `tests/fixtures/p3-twr-catch/v8/{Combo,Shapes,Throwing,ShapesMain}.class`
//! (see the fixture's `README.md` for the command, the byte counts and the SHA-256s). The recovered
//! `Shapes` and `Combo` are recompiled under `javac --release 8`, and the recovered `ShapesMain` runs
//! under `java -Xverify:all` against the original on every path the clause's dispatch states: the
//! normal value, the body's exception, the initialisation's `NullPointerException` (not caught), the
//! normal path's `close()` exception, and body and `close()` both raising (suppressed).

use jarde::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

/// The committed sample: javac 23.0.1, `--release 8 -g:none` (see the fixture's README for the
/// command, the 550 bytes and the SHA-256).
const SAMPLE: &[u8] = include_bytes!("fixtures/p3-twr-catch/v8/Combo.class");
/// The shape family: the same compiler and flags (the fixture's README states the bytes and the
/// SHA-256 of each class).
const SHAPES: &[u8] = include_bytes!("fixtures/p3-twr-catch/v8/Shapes.class");
/// The refused family, in a class of its own so the presented class recompiles whole.
const REFUSED: &[u8] = include_bytes!("fixtures/p3-twr-catch/v8/Refused.class");
const SHAPES_MAIN_CLASS: &[u8] = include_bytes!("fixtures/p3-twr-catch/v8/ShapesMain.class");
const THROWING_CLASS: &[u8] = include_bytes!("fixtures/p3-twr-catch/v8/Throwing.class");
const SHAPES_MAIN_SOURCE: &str = include_str!("fixtures/p3-twr-catch/ShapesMain.java");
const THROWING_SOURCE: &str = include_str!("fixtures/p3-twr-catch/Throwing.java");
const SHAPES_SOURCE: &str = include_str!("fixtures/p3-twr-catch/Shapes.java");
const REFUSED_SOURCE: &str = include_str!("fixtures/p3-twr-catch/Refused.java");

/// What the original `ShapesMain` prints: every path the clause's dispatch states, in the order the
/// driver states them.
const SHAPES_RUN: &str = "\
65
npe
0
0
1
-1
42
42
-2
-1
-1
-1:-3
-1
-2
";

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

/// The presentation of one presented member, as a whole-construct statement with its clause: one
/// header, the body's statements, the clause's header after the body's closing brace, and the
/// clause's own statements after it — and never a piece of the compiler's cleanup as source.
fn presented_with_clause(report: &ClassSourceReport, name: &str, body: &[&str], clause: &str) {
    let text = text_of(report, name);
    let run = run_of(report, name);
    let header = at(text, "try (");
    let closing = body
        .iter()
        .map(|statement| at(text, statement))
        .max()
        .expect("the body states a statement")
        + text[at(text, body.last().expect("a body statement"))..]
            .find('}')
            .expect("the statement is closed");
    let caught = at(text, clause);
    assert!(
        header < closing && closing < caught,
        "the header, the body, the closing brace and the clause come in that order:\n{text}"
    );
    assert_eq!(
        text.matches("try (").count(),
        1,
        "one resource, declared by one header:\n{text}"
    );
    assert!(
        !text.contains("addSuppressed") && !text.contains("catch (java.lang.Throwable"),
        "the cleanup belongs to the header, not to the source:\n{text}"
    );
    assert!(
        run.fallbacks.is_empty(),
        "a presented statement leaves no fallback: {:?}",
        run.fallbacks
    );
    assert_eq!(
        run.content,
        RecoveryContent::ContainsStatements,
        "the member's content plane is what a proved statement produces:\n{text}"
    );
}

#[test]
fn a_resource_statement_and_the_catch_around_it_are_presented_together() {
    let sample = open(SAMPLE);
    let report = class_source_of(&sample, "Combo");
    let text = text_of(&report, "read");
    let header = at(
        text,
        "try (java.io.ByteArrayInputStream local1 = new java.io.ByteArrayInputStream(arg0)) {",
    );
    let read = at(text, "int local2 = local1.read();");
    let returned = at(text, "return local2;");
    // The brace that closes the resource statement: the first one after the statement's own read.
    let closing = read
        + text[read..]
            .find('}')
            .expect("the resource statement is closed");
    let clause = at(text, "catch (java.io.IOException");
    let caught = at(text, "return -1;");
    assert!(
        header < read
            && read < returned
            && returned < closing
            && closing < clause
            && clause < caught,
        "the header declares the resource, the body reads it, the return the normal path performs \
         closes the statement, and the clause the source wrote follows it:\n{text}"
    );
    // The compiler's cleanup is claimed by the rule and never written: the closes at BCI 15 and 22,
    // the `addSuppressed` at 31 and the rethrow at 35 are what the header's own `try` performs for
    // the source — and the synthetic handler is not a clause.
    assert!(
        !text.contains("addSuppressed") && !text.contains("catch (java.lang.Throwable"),
        "the cleanup belongs to the header, not to the source:\n{text}"
    );
    assert_eq!(
        text.matches("try (").count(),
        1,
        "one resource, declared by one header:\n{text}"
    );
    assert_eq!(
        text.matches("local1.read()").count(),
        1,
        "the body holds one read of the resource:\n{text}"
    );
    assert_eq!(
        run_of(&report, "read").content,
        RecoveryContent::ContainsStatements,
        "the member's content plane is what a proved statement produces:\n{text}"
    );
    // The clause's handler entry is an anchor of the statement, so the summary's throw sites
    // reconcile against it: the row the table names is the clause the text writes.
    let anchors: std::collections::BTreeSet<u32> = run_of(&report, "read")
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| segment.origin().bcis())
        .collect();
    assert!(
        anchors.contains(&36),
        "the handler entry at BCI 36 is recorded beside the text: {anchors:?}"
    );
}

#[test]
fn the_shape_family_presents_one_clause_and_refuses_the_rest() {
    let sample = open(SHAPES);
    let report = class_source_of(&sample, "Shapes");
    presented_with_clause(
        &report,
        "readReturning",
        &["int local2 = local1.read();", "return local2;"],
        "catch (java.io.IOException",
    );
    presented_with_clause(
        &report,
        "readSuppressed",
        &["int local2 = local1.read();", "return local2;"],
        "catch (java.io.IOException",
    );
    assert!(
        text_of(&report, "readSuppressed").contains("return suppressed(local1);"),
        "the clause body is the call the source wrote:\n{}",
        text_of(&report, "readSuppressed")
    );
    presented_with_clause(
        &report,
        "voidBody",
        &["Shapes.note = local1.read();"],
        "catch (java.io.IOException",
    );
    assert!(
        text_of(&report, "voidBody").contains("Shapes.note = -1;"),
        "the void clause body states its assignment:\n{}",
        text_of(&report, "voidBody")
    );
    presented_with_clause(
        &report,
        "fallThrough",
        &["Shapes.note = local1.read();"],
        "catch (java.io.IOException",
    );
    assert!(
        text_of(&report, "fallThrough").contains("return Shapes.note;"),
        "the clause body returns the assigned note, and the code after the statement follows:\n{}",
        text_of(&report, "fallThrough")
    );

    // Every other shape keeps the refusal: no partial TWR, no disguised catch, physical BCIs kept.
    let refused = class_source_of(&open(REFUSED), "Refused");
    for name in ["twoClauses", "multiCatch", "catchFinally"] {
        let run = run_of(&refused, name);
        let text = text_of(&refused, name);
        assert_eq!(
            run.quality,
            Quality::Fallback,
            "`{name}` keeps its refusal, not a recovery: {text}"
        );
        assert!(
            !run.fallbacks.is_empty(),
            "`{name}` states its refusal: {:?}",
            run.fallbacks
        );
        assert!(
            !text.contains("try (") && !text.contains("catch (") && !text.contains("addSuppressed"),
            "no partial resource statement, no clause of the compiler's or the source's, no cleanup as source:\n{text}"
        );
        assert_eq!(
            run.content,
            RecoveryContent::ExplanationOnly,
            "`{name}` is explained and nothing of it is presented:\n{text}"
        );
        assert!(
            text.contains("@bytecode 0 "),
            "the explanation retains physical block-entry BCIs:\n{text}"
        );
    }
    // A single whole-construct catch whose handler branches now recovers cleanly as a structured
    // enclosing catch clause on `Region::Guard`.
    let branched_run = run_of(&refused, "branchedClause");
    let branched_text = text_of(&refused, "branchedClause");
    assert_eq!(
        branched_run.quality,
        Quality::Structured,
        "`branchedClause` recovers as a structured enclosing catch:\n{branched_text}"
    );
    assert!(
        branched_run.fallbacks.is_empty(),
        "`branchedClause` has no fallbacks: {:?}",
        branched_run.fallbacks
    );
    assert!(
        branched_text.contains("try (")
            && branched_text.contains("catch (java.io.IOException")
            && branched_text.contains("if ("),
        "`branchedClause` presents the TWR and branching catch:\n{branched_text}"
    );
}

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "jarde-twr-catch-{tag}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock runs")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("the scratch directory creates");
    dir
}

/// Compiles the given sources with `javac --release 8` into `dir`, which is also the classpath.
fn javac(dir: &Path, files: &[PathBuf]) {
    let compile = Command::new("javac")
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
fn java(dir: &Path, main: &str) -> String {
    let run = Command::new("java")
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

/// The whole-class source of one class file, as the public Engine path presents it.
fn class_text(bytes: &[u8], class: &str) -> String {
    class_source_of(&open(bytes), class).text
}

/// The compile-and-run leg of one recovery: writes the recovered class and its companions into a
/// scratch directory, recompiles under `javac --release 8`, and returns the driver's output.
fn recompiled_run(
    tag: &str,
    shapes_class: &[u8],
    throwing_source: &str,
    main_source: &str,
) -> String {
    let dir = scratch_dir(tag);
    let mut files = Vec::new();
    for (name, text) in [
        ("Shapes.java", class_text(shapes_class, "Shapes")),
        ("Refused.java", REFUSED_SOURCE.to_owned()),
        ("Throwing.java", throwing_source.to_owned()),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("the scratch source writes");
        files.push(path);
    }
    let path = dir.join("ShapesMain.java");
    std::fs::write(&path, main_source).expect("the scratch source writes");
    files.push(path);
    javac(&dir, &files);
    java(&dir, "ShapesMain")
}

/// The original leg: the committed classes, run as they are.
fn original_run(shapes_class: &[u8], main_class: &[u8], throwing_class: &[u8]) -> String {
    let dir = scratch_dir("original");
    for (name, bytes) in [
        ("Shapes.class", shapes_class),
        ("Refused.class", REFUSED),
        ("ShapesMain.class", main_class),
        ("Throwing.class", throwing_class),
    ] {
        std::fs::write(dir.join(name), bytes).expect("the committed class writes");
    }
    java(&dir, "ShapesMain")
}

#[test]
fn the_recovered_classes_compile_and_run_the_original_paths() {
    let original = original_run(SHAPES, SHAPES_MAIN_CLASS, THROWING_CLASS);
    assert_eq!(
        original, SHAPES_RUN,
        "the original prints every path the clause's dispatch states"
    );
    let recovered = recompiled_run("recovered", SHAPES, THROWING_SOURCE, SHAPES_MAIN_SOURCE);
    assert_eq!(
        recovered, original,
        "the recovered `Shapes` runs the original paths under `-Xverify:all`"
    );
    // `Combo` has no driver: its recovered class recompiles under the same release.
    let dir = scratch_dir("combo");
    let path = dir.join("Combo.java");
    std::fs::write(&path, class_text(SAMPLE, "Combo")).expect("the scratch source writes");
    javac(&dir, &[path]);
}

/// One metamorphic variant: the source is renamed, re-valued and shifted; the variant's own class is
/// compiled by javac, recovered by the Engine, recompiled, and run against its own original.
fn variant_run(
    tag: &str,
    shapes_source: &str,
    throwing_source: &str,
    main_source: &str,
    expected: &str,
) {
    let original_dir = scratch_dir(&format!("{tag}-original"));
    let mut files = Vec::new();
    for (name, text) in [
        ("Shapes.java", shapes_source),
        ("Refused.java", REFUSED_SOURCE),
        ("Throwing.java", throwing_source),
        ("ShapesMain.java", main_source),
    ] {
        let path = original_dir.join(name);
        std::fs::write(&path, text).expect("the scratch source writes");
        files.push(path);
    }
    javac(&original_dir, &files);
    let shapes_class =
        std::fs::read(original_dir.join("Shapes.class")).expect("javac wrote Shapes");
    let original = java(&original_dir, "ShapesMain");
    assert_eq!(
        original, expected,
        "the {tag} original prints its own values"
    );
    let recovered = recompiled_run(tag, &shapes_class, throwing_source, main_source);
    assert_eq!(
        recovered, original,
        "the recovered {tag} variant runs the original's paths"
    );
}

#[test]
fn renamed_revalued_and_shifted_variants_recover_and_run_the_same() {
    // Renamed: the method, the field, the parameter and the local carry other names.
    let renamed = SHAPES_SOURCE
        .replacen("readReturning", "loadFirst", 10)
        .replacen("note", "marks", 20)
        .replacen("data", "bytes", 2);
    assert_ne!(renamed, SHAPES_SOURCE, "the renaming took");
    let renamed_main = SHAPES_MAIN_SOURCE
        .replacen("readReturning", "loadFirst", 10)
        .replacen("Shapes.note", "Shapes.marks", 10);
    assert_ne!(
        renamed_main, SHAPES_MAIN_SOURCE,
        "the driver's renaming took"
    );
    // The driver is the original's companion for the committed fixture; a renamed driver is written
    // beside the variant by the leg below, so the leg takes the driver's text as a parameter.
    let dir = scratch_dir("renamed");
    let mut files = Vec::new();
    for (name, text) in [
        ("Shapes.java", renamed.as_str()),
        ("Refused.java", REFUSED_SOURCE),
        ("Throwing.java", THROWING_SOURCE),
        ("ShapesMain.java", renamed_main.as_str()),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("the scratch source writes");
        files.push(path);
    }
    javac(&dir, &files);
    let shapes_class = std::fs::read(dir.join("Shapes.class")).expect("javac wrote Shapes");
    let original = java(&dir, "ShapesMain");
    assert_eq!(original, SHAPES_RUN, "renaming changes no value");
    let recovered_dir = scratch_dir("renamed-recovered");
    let mut recovered_files = Vec::new();
    let path = recovered_dir.join("Shapes.java");
    std::fs::write(&path, class_text(&shapes_class, "Shapes")).expect("the scratch source writes");
    recovered_files.push(path);
    for (name, text) in [
        ("Refused.java", REFUSED_SOURCE),
        ("Throwing.java", THROWING_SOURCE),
        ("ShapesMain.java", renamed_main.as_str()),
    ] {
        let path = recovered_dir.join(name);
        std::fs::write(&path, text).expect("the scratch source writes");
        recovered_files.push(path);
    }
    javac(&recovered_dir, &recovered_files);
    assert_eq!(
        java(&recovered_dir, "ShapesMain"),
        original,
        "the recovered renamed variant runs the original's paths"
    );

    // Re-valued: the two clause bodies' assignments, the stream's value and the driver's input
    // change; the clause's `return -1` of `readReturning` has no raising path in the driver, so the
    // values the driver observes are the ones re-valued.
    let revalued = SHAPES_SOURCE
        .replacen("note = -1;", "note = -7;", 1)
        .replacen("note = -2;", "note = -8;", 1);
    assert_ne!(revalued, SHAPES_SOURCE, "the re-valuation took");
    let revalued_throwing = THROWING_SOURCE.replacen("return 42;", "return 43;", 1);
    let revalued_main = SHAPES_MAIN_SOURCE.replacen("65, 0", "66, 0", 1);
    let revalued_expected =
        SHAPES_RUN
            .replacen("65\n", "66\n", 1)
            .replacen("-1\n42\n42\n-2\n", "-7\n43\n43\n-8\n", 1);
    variant_run(
        "revalued",
        &revalued,
        &revalued_throwing,
        &revalued_main,
        &revalued_expected,
    );

    // Shifted: a statement of the method's own before the resource statement moves every BCI of
    // the member. Its `if` ends the block it begins, so the resource statement still begins a
    // block; a statement fused into the statement's own block is a lead this build refuses with
    // or without a clause, and is not this slice's.
    let shifted = SHAPES_SOURCE.replacen(
        "static int readReturning(byte[] data) throws IOException {\n",
        "static int readReturning(byte[] data) throws IOException {\n        if (data == null) {\n            note = 5;\n        }\n",
        1,
    );
    assert_ne!(shifted, SHAPES_SOURCE, "the shift took");
    variant_run(
        "shifted",
        &shifted,
        THROWING_SOURCE,
        SHAPES_MAIN_SOURCE,
        SHAPES_RUN,
    );
}
