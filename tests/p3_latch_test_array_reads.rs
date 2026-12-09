//! P3 2b.6: a bottom-tested loop's own test may read the array.
//!
//! A `do … while` whose latch block is separate from the body — the body's last statement and the
//! test sharing one block — keeps the array length or element read the branch consumes in the
//! condition, exactly as a header test does (`recover-postfix-condition-positions`). The read stays
//! at the iteration's end: the body runs first, and the read that can throw runs where the bytecode
//! ran it, never hoisted in front of the loop and never moved to the body's start.
//!
//! The same per-instruction rule that admits those reads still refuses a test-block store whose
//! target has no place in the condition expression, and a split latch is only written as a body
//! plus a condition when every instruction from the condition's first value on belongs to it.

use jarde::*;
use jarde_jvm::ir::{Quality, Representation};
use jarde_reader::classfile::{class_facts, method_code_facts};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};

const READS: &[u8] =
    include_bytes!("fixtures/p3-latch-test-array-reads/v8/LatchTestArrayReads.class");
const REFUSALS: &[u8] =
    include_bytes!("fixtures/p3-latch-test-array-reads/v8/LatchTestArrayReadRefusals.class");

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

/// The line the presentation writes the loop's own test on.
fn bottom_test(text: &str) -> &str {
    text.lines()
        .find(|line| line.contains("while ("))
        .unwrap_or_else(|| panic!("no bottom test in:\n{text}"))
}

/// Every physical instruction BCI of one member.
fn physical_bcis(bytes: &[u8], name: &str, descriptor: &str) -> BTreeSet<u32> {
    let mut budget = budget();
    let facts = class_facts(bytes, &mut budget).expect("class facts");
    let header = facts
        .methods
        .iter()
        .find(|method| {
            method.name.raw().0 == name.as_bytes()
                && method.descriptor.raw().0 == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("missing method header {name}{descriptor}"));
    let code = method_code_facts(bytes, header, &mut budget).expect("method code facts");
    assert!(code.stopped_at.is_none());
    code.instructions.into_iter().map(|i| i.bci).collect()
}

/// Every instruction of the member is anchored in the presentation's own source map: the latch
/// test's reads included, since they were written into the condition.
fn assert_fully_mapped(bytes: &[u8], member: &ClassSourceMethod) {
    let name = String::from_utf8_lossy(&member.item.name.raw().0).into_owned();
    let descriptor = String::from_utf8_lossy(&member.item.descriptor.raw().0).into_owned();
    let body = recovered(member);
    let physical = physical_bcis(bytes, &name, &descriptor);
    let mut mapped = BTreeSet::new();
    for segment in body.source_map.segments() {
        assert!(segment.start() <= segment.end());
        assert!(body.text.get(segment.start()..segment.end()).is_some());
        for anchor in std::iter::once(segment.origin().primary()).chain(segment.origin().derived())
        {
            mapped.insert(anchor.bci());
        }
    }
    let gap: Vec<u32> = physical.difference(&mapped).copied().collect();
    assert!(
        gap.is_empty(),
        "source map gap for {name}{descriptor}: missing BCIs {gap:?}\ntext:\n{}",
        body.text
    );
}

#[test]
fn a_split_latch_keeps_the_array_read_in_the_condition() {
    let source = report(READS, "LatchTestArrayReads");

    let bound = whole_body(&source, "lengthBound");
    assert!(bound.text.contains("do {"), "{}", bound.text);
    assert!(
        !bound.text.contains("for ("),
        "a bottom-tested loop is not rewritten as a counted `for`:\n{}",
        bound.text
    );
    assert!(
        bottom_test(&bound.text).contains("arg0.length"),
        "the length read stays the condition the branch wrote:\n{}",
        bound.text
    );
    assert!(
        bound
            .source_map
            .text_of_bci(&bound.text, 18)
            .contains(&"arg0.length"),
        "the arraylength is mapped inside the condition:\n{}",
        bound.text
    );

    let element = whole_body(&source, "elementTest");
    assert!(element.text.contains("do {"), "{}", element.text);
    assert!(
        !element.text.contains("for ("),
        "a bottom-tested loop is not rewritten as a counted `for`:\n{}",
        element.text
    );
    assert!(
        bottom_test(&element.text).contains("arg0[") && bottom_test(&element.text).contains("!= 0"),
        "the element read stays the condition the branch wrote:\n{}",
        element.text
    );
    assert!(
        element
            .source_map
            .text_of_bci(&element.text, 20)
            .contains(&"arg0[local2]"),
        "the element read is mapped inside the condition:\n{}",
        element.text
    );

    for name in [
        "lengthBound",
        "elementTest",
        "sumChars",
        "ranOnceThenLength",
    ] {
        assert_fully_mapped(READS, member(&source, name));
    }
    assert!(
        !source.text.contains("// jarde: not recovered"),
        "no member of the class is refused:\n{}",
        source.text
    );
}

#[test]
fn a_body_and_test_sharing_one_block_still_presents_its_length_test() {
    // The shape the rule was first stated for: the body and the test are one block, and the block
    // is its own latch. It keeps presenting — this is the regression the split latch must not buy.
    let source = report(READS, "LatchTestArrayReads");
    let sum = whole_body(&source, "sumChars");
    assert!(
        sum.text.contains("do {") && bottom_test(&sum.text).contains("arg0.length"),
        "{}",
        sum.text
    );
}

#[test]
fn the_throwing_read_runs_after_the_body_once() {
    // `ranOnceThenLength` writes a statement into the body before its test reads the length: the
    // read stays at the iteration's end, so the body's own statement is written before it.
    let source = report(READS, "LatchTestArrayReads");
    let late = whole_body(&source, "ranOnceThenLength");
    let body = late
        .text
        .find("java.lang.System.out.print")
        .unwrap_or_else(|| panic!("the body's own statement is missing:\n{}", late.text));
    let test = late
        .text
        .find("while (")
        .unwrap_or_else(|| panic!("the bottom test is missing:\n{}", late.text));
    assert!(
        body < test,
        "the body's statement must precede the test's read:\n{}",
        late.text
    );
    assert!(
        bottom_test(&late.text).contains("arg0.length"),
        "the length read is not hoisted in front of the loop:\n{}",
        late.text
    );
}

#[test]
fn a_store_in_a_latch_test_remains_refused() {
    let source = report(REFUSALS, "LatchTestArrayReadRefusals");
    for name in ["storeIntoParameter", "storeIntoField"] {
        let body = recovered(member(&source, name));
        assert_eq!(
            body.content,
            RecoveryContent::ExplanationOnly,
            "{name} must keep its refusal:\n{}",
            body.text
        );
        assert!(
            body.text.contains("@bytecode"),
            "the store's target has no place inside the condition:\n{}",
            body.text
        );
        assert!(
            member(&source, name).text.contains("not recovered"),
            "the refused member is marked:\n{}",
            member(&source, name).text
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Whole-class round trip. The frozen class is written to a directory beside the probe that calls
// it, the recovered text is compiled from the same whole-class presentation, and both runs answer
// the same on ordinary, empty, unterminated, negative and null inputs.
// ---------------------------------------------------------------------------------------------

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-latch-array-reads-{label}-{}-{id}",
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

/// One generated class: the names and constants every shape of it is written with, and the
/// statements that shift the loop's own offsets.
#[derive(Clone, Copy)]
struct Shape {
    class: &'static str,
    sum: &'static str,
    length: &'static str,
    element: &'static str,
    late: &'static str,
    /// The character the element test counts, as its own constant-pool literal.
    marked: u16,
    /// The character that ends the element test.
    terminator: u16,
    /// The length test's bound.
    threshold: i32,
    /// Statements written before the loop.
    lead: &'static str,
    /// A branch written at the top of the loop's body.
    extra: &'static str,
}

const LEAD: &str = "        int padding = 0;\n        padding = padding + 1;\n";
const EXTRA: &str =
    "            if (i > 1000) {\n                count = count + padding;\n            }\n";

fn base_shape() -> Shape {
    Shape {
        class: "LatchTestArrayReads",
        sum: "sumChars",
        length: "lengthBound",
        element: "elementTest",
        late: "ranOnceThenLength",
        marked: u16::from(b'x'),
        terminator: 0,
        threshold: 0,
        lead: "",
        extra: "",
    }
}

fn source(shape: &Shape) -> String {
    format!(
        r#"public class {class} {{
    public static int {sum}(char[] chars) {{
        int sum = 0;
        int i = 0;
        do {{
            sum += chars[i];
            i++;
        }} while (i < chars.length);
        return sum;
    }}

    public static int {length}(int[] values) {{
        int count = 0;
        int i = 0;
{lead}        do {{
{extra}            if (values[i] > {threshold}) {{
                count++;
            }}
            i++;
        }} while (i < values.length);
        return count;
    }}

    public static int {element}(char[] chars) {{
        int count = 0;
        int i = 0;
        do {{
            if (chars[i] == {marked}) {{
                count++;
            }}
            i++;
        }} while (chars[i] != {terminator});
        return count;
    }}

    public static int {late}(int[] values) {{
        int count = 0;
        int i = 0;
        do {{
            System.out.print("b");
            if (i > 100) {{
                count++;
            }}
            i++;
        }} while (i < values.length);
        return count;
    }}
}}
"#,
        class = shape.class,
        sum = shape.sum,
        length = shape.length,
        element = shape.element,
        late = shape.late,
        marked = shape.marked,
        terminator = shape.terminator,
        threshold = shape.threshold,
        lead = shape.lead,
        extra = shape.extra,
    )
}

/// The semantics-breaking counterexample: the same element test, but its block stores into a
/// parameter — an effect with no place inside the condition expression, so the latch is refused.
fn broken_source(shape: &Shape) -> String {
    format!(
        r#"public class {class}Broken {{
    public static int {element}(char[] chars, char slot) {{
        int count = 0;
        int i = 0;
        do {{
            if (chars[i] == {marked}) {{
                count++;
            }}
            i++;
        }} while ((slot = chars[i]) != {terminator});
        return count;
    }}
}}
"#,
        class = shape.class,
        element = shape.element,
        marked = shape.marked,
        terminator = shape.terminator,
    )
}

/// The probe both sides are run through: every input the shapes are judged on answers with its
/// value, or with the class of the exception it threw. It is written and compiled against each
/// side, never recovered itself. `late-null` prints the body's own `b` before the exception when
/// the throwing read stays at the iteration's end.
fn probe(shape: &Shape) -> String {
    format!(
        r#"public final class Probe {{
    interface Call {{
        int call();
    }}

    static void attempt(String label, Call call) {{
        try {{
            System.out.println(label + "=" + call.call());
        }} catch (Throwable failure) {{
            System.out.println(label + "=" + failure.getClass().getName());
        }}
    }}

    public static void main(String[] args) {{
        attempt("sum-empty", () -> {class}.{sum}(new char[0]));
        attempt("sum-values", () -> {class}.{sum}(new char[]{{97, 98}}));
        attempt("sum-null", () -> {class}.{sum}(null));
        attempt("length-empty", () -> {class}.{length}(new int[0]));
        attempt("length-mixed", () -> {class}.{length}(new int[]{{{above}, -2, {threshold}, -4}}));
        attempt("length-negative", () -> {class}.{length}(new int[]{{-1, -2}}));
        attempt("length-null", () -> {class}.{length}(null));
        attempt("element-empty", () -> {class}.{element}(new char[0]));
        attempt("element-terminated", () -> {class}.{element}(new char[]{{{marked}, 97, {marked}, {terminator}}}));
        attempt("element-unterminated", () -> {class}.{element}(new char[]{{{marked}, 97}}));
        attempt("element-null", () -> {class}.{element}(null));
        attempt("late-null", () -> {class}.{late}(null));
        attempt("late-values", () -> {class}.{late}(new int[]{{5, -1, 7}}));
    }}
}}
"#,
        class = shape.class,
        sum = shape.sum,
        length = shape.length,
        element = shape.element,
        late = shape.late,
        marked = shape.marked,
        terminator = shape.terminator,
        threshold = shape.threshold,
        above = shape.threshold.saturating_add(1),
    )
}

fn compile_source(dir: &Path, file: &str, text: &str) -> std::result::Result<(), String> {
    fs::write(dir.join(file), text).expect("the source is written");
    let output = Command::new("javac")
        .args(["--release", "8", "-nowarn"])
        .arg("-cp")
        .arg(dir)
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

fn compile_probe(dir: &Path, shape: &Shape) {
    let file = "Probe.java";
    if let Err(stderr) = compile_source(dir, file, &probe(shape)) {
        panic!("the probe compiles against `{}`:\n{stderr}", shape.class);
    }
}

fn run_probe(dir: &Path) -> String {
    let output = Command::new("java")
        .arg("-Xverify:all")
        .arg("-cp")
        .arg(dir)
        .arg("Probe")
        .output()
        .expect("java runs");
    assert!(
        output.status.success(),
        "the probe did not verify or run:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The whole recovered class, recompiled as written, answers exactly what the original class
/// answers.
fn assert_round_trip(shape: &Shape, original: &[u8], recovered_text: &str, label: &str) {
    let want = TempDir::new(&format!("{label}-want"));
    fs::write(want.path().join(format!("{}.class", shape.class)), original)
        .expect("the original class is written");
    compile_probe(want.path(), shape);
    let expected = run_probe(want.path());

    let got = TempDir::new(&format!("{label}-got"));
    let file = format!("{}.java", shape.class);
    if let Err(stderr) = compile_source(got.path(), &file, recovered_text) {
        panic!(
            "the recovered `{}` does not compile:\n{stderr}\n{recovered_text}",
            shape.class
        );
    }
    compile_probe(got.path(), shape);
    let observed = run_probe(got.path());
    assert_eq!(
        observed, expected,
        "the recovered `{}` answers differently:\n{recovered_text}",
        shape.class
    );
}

#[test]
#[ignore = "compiles and runs the recovered class beside the original; needs the installed JDK"]
fn the_recovered_class_answers_as_the_original_class() {
    let shape = base_shape();
    let source = report(READS, shape.class);
    for member in &source.methods {
        whole_body(&source, &String::from_utf8_lossy(&member.item.name.raw().0));
        assert_fully_mapped(READS, member);
    }
    assert_round_trip(&shape, READS, &source.text, "frozen");

    // The refused class is quoted whole: the text a reader gets is one that must not compile, never
    // one that compiles and behaves differently.
    let refusals = report(REFUSALS, "LatchTestArrayReadRefusals");
    assert!(
        refusals.text.contains("// jarde: not recovered"),
        "{}",
        refusals.text
    );
    let dir = TempDir::new("refusals");
    assert!(
        compile_source(
            dir.path(),
            "LatchTestArrayReadRefusals.java",
            &refusals.text
        )
        .is_err(),
        "a class with refused bodies must not compile:\n{}",
        refusals.text
    );
}

#[test]
#[ignore = "compiles and runs every generated variant; needs the installed JDK"]
fn renamed_valued_and_shifted_latches_recover_and_run_alike() {
    let base = base_shape();
    let renamed = Shape {
        class: "RenamedLatch",
        sum: "totalOf",
        length: "boundedBy",
        element: "markedElement",
        late: "printsThenBounds",
        ..base
    };
    let valued = Shape {
        threshold: 3,
        marked: u16::from(b'q'),
        terminator: 1,
        ..base
    };
    let shifted = Shape {
        lead: LEAD,
        extra: EXTRA,
        ..base
    };
    let combined = Shape {
        class: "RenamedShiftedLatch",
        sum: "totalOf",
        length: "boundedBy",
        element: "markedElement",
        late: "printsThenBounds",
        threshold: -1,
        marked: u16::from(b'q'),
        terminator: 1,
        lead: LEAD,
        extra: EXTRA,
    };

    for shape in [renamed, valued, shifted, combined] {
        let dir = TempDir::new(&format!("{}-src", shape.class));
        if let Err(stderr) = compile_source(
            dir.path(),
            &format!("{}.java", shape.class),
            &source(&shape),
        ) {
            panic!("the generated `{}` compiles:\n{stderr}", shape.class);
        }
        let bytes = fs::read(dir.path().join(format!("{}.class", shape.class)))
            .expect("the generated class reads");

        let source = report(&bytes, shape.class);
        for member in &source.methods {
            whole_body(&source, &String::from_utf8_lossy(&member.item.name.raw().0));
            assert_fully_mapped(&bytes, member);
        }
        assert!(
            !source.text.contains("// jarde: not recovered"),
            "`{}` has a refused member:\n{}",
            shape.class,
            source.text
        );
        assert_round_trip(&shape, &bytes, &source.text, shape.class);

        // The counterexample this variant is judged by: the same latch test, with a store into a
        // parameter. It must stay refused, and the text it comes back as must not compile.
        let broken_dir = TempDir::new(&format!("{}-broken", shape.class));
        if let Err(stderr) = compile_source(
            broken_dir.path(),
            &format!("{}Broken.java", shape.class),
            &broken_source(&shape),
        ) {
            panic!("the generated counterexample compiles:\n{stderr}");
        }
        let broken_bytes = fs::read(
            broken_dir
                .path()
                .join(format!("{}Broken.class", shape.class)),
        )
        .expect("the generated counterexample reads");
        let broken = report(&broken_bytes, &format!("{}Broken", shape.class));
        let body = recovered(member(&broken, shape.element));
        assert_eq!(
            body.content,
            RecoveryContent::ExplanationOnly,
            "the store into a parameter must stay refused in `{}`",
            shape.class
        );
        assert!(
            broken.text.contains("// jarde: not recovered"),
            "{}",
            broken.text
        );
        assert!(
            compile_source(
                broken_dir.path(),
                &format!("{}Broken.java", shape.class),
                &broken.text
            )
            .is_err(),
            "a refused body must not compile:\n{}",
            broken.text
        );
    }
}
