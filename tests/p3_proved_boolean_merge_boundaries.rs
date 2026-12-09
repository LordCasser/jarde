//! The exact 0/1 Boolean abbreviation of a conditional return is admitted only for a closed 0/1
//! stack Phi whose single consumer is `ireturn Z`. The frozen `BooleanMergeControls` fixes both
//! polarities; three verifier-valid rewrites of its `positive` body keep the same `instanceof` test
//! and must not be abbreviated: arms `2/3`, a second consumer of the merged value, and an arm
//! entered from outside the test diamond. Every input goes through the public `Engine`; a class
//! presented as Java is recompiled with `javac --release 8` on an isolated classpath and run under
//! `-Xverify:all` for return values and the `calls` side effect.
mod common;

use common::{compile_java8, non_comment_text, open_snapshot, recover_class_source};
use jarde::*;
use std::{collections::BTreeSet, fs, path::Path, process::Command};

const CONTROLS: &[u8] = include_bytes!(
    "fixtures/recovered-inputs/evidence/java-syntax-2026-09-25/instanceof-boolean-merge/BooleanMergeControls.class"
);
const RUNNER: &str = include_str!("fixtures/p3-proved-boolean-merge-boundaries/Runner.java");
const PROBE: &str = include_str!("fixtures/p3-proved-boolean-merge-boundaries/PolarityProbe.java");

/// One frozen or rewritten control class with the behaviour fixed for it.
struct Case {
    label: &'static str,
    class: &'static [u8],
    expected: &'static str,
}

const FROZEN: Case = Case {
    label: "frozen",
    class: CONTROLS,
    expected: include_str!("fixtures/p3-proved-boolean-merge-boundaries/expected-original.txt"),
};
const NON_01: Case = Case {
    label: "non01",
    class: include_bytes!(
        "fixtures/p3-proved-boolean-merge-boundaries/rewrites/BooleanMergeControls-non01.class"
    ),
    expected: include_str!(
        "fixtures/p3-proved-boolean-merge-boundaries/rewrites/expected-non01.txt"
    ),
};
const EXTRA_CONSUMER: Case = Case {
    label: "extra-consumer",
    class: include_bytes!(
        "fixtures/p3-proved-boolean-merge-boundaries/rewrites/BooleanMergeControls-extra-consumer.class"
    ),
    expected: include_str!(
        "fixtures/p3-proved-boolean-merge-boundaries/rewrites/expected-extra-consumer.txt"
    ),
};
const OPEN_ENTRY: Case = Case {
    label: "open-entry",
    class: include_bytes!(
        "fixtures/p3-proved-boolean-merge-boundaries/rewrites/BooleanMergeControls-open-entry.class"
    ),
    expected: include_str!(
        "fixtures/p3-proved-boolean-merge-boundaries/rewrites/expected-open-entry.txt"
    ),
};

const FROZEN_INVOCATIONS: &str = "positive=0 negative=0 positive=5";
const REWRITE_INVOCATIONS: &str = "positive=0 positive=5";

fn report(bytes: &[u8], class: &str) -> ClassSourceReport {
    let snapshot = open_snapshot(bytes.to_vec());
    let mut budget = task_budget(&[]).expect("bounded defaults");
    recover_class_source(
        &snapshot,
        class,
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    )
}

/// The structured Java text of one method, which must have recovered without fallback.
fn java_body(report: &ClassSourceReport, name: &str) -> String {
    let member = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("missing {name}"));
    let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
        panic!("{name} did not recover: {:?}", member.outcome)
    };
    assert_eq!(
        body.representation,
        Representation::Java,
        "{name}: {}",
        body.text
    );
    assert_eq!(body.quality, Quality::Structured, "{name}: {}", body.text);
    non_comment_text(&body.text).trim().to_owned()
}

/// Compile the runner (and any `sources`) into the isolated classpath `classes` and run it there.
fn run(
    classes: &Path,
    sources: &[(&str, &str)],
    class: &str,
    counter: &str,
    invocations: &str,
) -> String {
    fs::create_dir_all(classes).expect("create classpath directory");
    compile_java8(
        classes,
        &sources
            .iter()
            .copied()
            .chain(std::iter::once(("Runner.java", RUNNER)))
            .collect::<Vec<_>>(),
        false,
    );
    let run = Command::new(common::java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classes)
        .arg("Runner")
        .arg(class)
        .arg(counter)
        .args(invocations.split_whitespace())
        .output()
        .expect("java starts");
    assert!(
        run.status.success(),
        "{}: -Xverify:all run failed:\n{}",
        classes.display(),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("run output is UTF-8")
}

fn assert_original(dir: &Path, case: &Case, invocations: &str) {
    let classes = dir.join(case.label).join("original");
    fs::create_dir_all(&classes).expect("create original classpath");
    fs::write(classes.join("BooleanMergeControls.class"), case.class).unwrap();
    assert_eq!(
        run(&classes, &[], "BooleanMergeControls", "calls", invocations).trim(),
        case.expected.trim(),
        "{}",
        case.label
    );
}

/// Every BCI a quoted body names on its `@bytecode` lines, as whole integer tokens.
fn quoted_bcis(text: &str) -> BTreeSet<u32> {
    text.lines()
        .filter_map(|line| line.split("@bytecode").nth(1))
        .flat_map(|rest| rest.split_whitespace())
        .map(|token| token.parse::<u32>().expect("a quoted BCI is an integer"))
        .collect()
}

/// A refused body: mixed presentation, and every instruction of `starts` quoted with visible source.
fn assert_quoted(body: &RecoveryReport, starts: &[u32]) {
    assert_eq!(body.representation, Representation::Mixed, "{}", body.text);
    assert_eq!(body.quality, Quality::Fallback, "{}", body.text);
    let quoted = quoted_bcis(&body.text);
    for bci in starts {
        assert!(
            quoted.contains(bci),
            "BCI {bci} is not quoted: {}",
            body.text
        );
        assert!(
            !body.text_of_bci(*bci).is_empty(),
            "BCI {bci} has no visible source: {:?}",
            body.source_map.segments()
        );
    }
}

/// The whole recovered class must recompile on its own and answer as its own class file.
fn assert_recovered_runs_as_original(dir: &Path, case: &Case, invocations: &str) {
    let report = report(case.class, "BooleanMergeControls");
    let text = non_comment_text(&report.text);
    let original = dir.join(case.label).join("original");
    let recovered = dir.join(case.label).join("recovered");
    assert_eq!(
        run(
            &recovered,
            &[("BooleanMergeControls.java", &text)],
            "BooleanMergeControls",
            "calls",
            invocations
        ),
        run(&original, &[], "BooleanMergeControls", "calls", invocations),
        "{}: recovered class\n{text}",
        case.label
    );
}

/// An unabbreviated conditional return keeps the test, both arms and the low-bit conversion.
fn assert_keeps_conditional(text: &str, arms: &str) {
    assert!(
        text.contains(&format!("instanceof java.lang.String ? {arms}) % 2 != 0")),
        "{text}"
    );
    assert_eq!(text.matches("value(arg0)").count(), 1, "{text}");
}

#[test]
fn frozen_polarities_abbreviate_the_test_and_run_as_the_original_class() {
    let dir = common::ScratchDir::new("boolean-merge-frozen");
    assert_original(dir.path(), &FROZEN, FROZEN_INVOCATIONS);

    let report = report(FROZEN.class, "BooleanMergeControls");
    assert_eq!(
        java_body(&report, "positive"),
        "{\n    return value(arg0) instanceof java.lang.String;\n}"
    );
    assert_eq!(
        java_body(&report, "negative"),
        "{\n    return !(value(arg0) instanceof java.lang.String);\n}"
    );
    for name in ["positive", "negative"] {
        let body = report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0 == name.as_bytes())
            .and_then(|method| match &method.outcome {
                ClassSourceOutcome::Recovered { report, .. } => Some(report),
                _ => None,
            })
            .expect("recovered body");
        assert!(!body.text.contains("%"), "{}", body.text);
        for bci in [0, 1, 4, 7, 10, 11, 14, 15] {
            assert!(
                !body.text_of_bci(bci).is_empty(),
                "{name} lost source BCI {bci}: {:?}",
                body.source_map.segments()
            );
        }
    }
    assert_recovered_runs_as_original(dir.path(), &FROZEN, FROZEN_INVOCATIONS);
}

#[test]
fn non_0_1_arms_keep_the_low_bit_conversion_and_its_behaviour() {
    let dir = common::ScratchDir::new("boolean-merge-non01");
    assert_original(dir.path(), &NON_01, REWRITE_INVOCATIONS);
    // 2 is even and 3 is odd: the low bit inverts the test, and `calls` keeps the single call.
    assert!(
        NON_01.expected.contains("positive:null:true:1"),
        "{}",
        NON_01.expected
    );
    assert!(
        NON_01.expected.contains("positive:string:false:1"),
        "{}",
        NON_01.expected
    );

    let report = report(NON_01.class, "BooleanMergeControls");
    assert_keeps_conditional(&java_body(&report, "positive"), "2 : 3");
    assert_recovered_runs_as_original(dir.path(), &NON_01, REWRITE_INVOCATIONS);
}

#[test]
fn a_second_consumer_of_the_merged_value_refuses_the_abbreviation() {
    let dir = common::ScratchDir::new("boolean-merge-extra-consumer");
    assert_original(dir.path(), &EXTRA_CONSUMER, REWRITE_INVOCATIONS);
    // `calls` ends as the stored 0/1 instead of the `value` call's increment.
    assert!(
        EXTRA_CONSUMER.expected.contains("positive:null:false:0"),
        "{}",
        EXTRA_CONSUMER.expected
    );
    assert!(
        EXTRA_CONSUMER.expected.contains("positive:string:true:1"),
        "{}",
        EXTRA_CONSUMER.expected
    );

    // No rule proves the `dup` of a stack value, so the method is refused rather than shortened
    // or presented without its store: the body quotes BCIs 15, 16 and 19 with the refusal reasons.
    let report = report(EXTRA_CONSUMER.class, "BooleanMergeControls");
    let member = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"positive")
        .unwrap();
    let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
        panic!("positive did not produce a body: {:?}", member.outcome)
    };
    // `15: dup; 16: putstatic calls; 19: ireturn`
    assert_quoted(body, &[15, 16, 19]);
    assert!(
        !body.text.contains("instanceof java.lang.String ? 1 : 0)"),
        "{}",
        body.text
    );
}

#[test]
fn an_arm_entered_outside_the_test_refuses_the_abbreviation() {
    let dir = common::ScratchDir::new("boolean-merge-open-entry");
    assert_original(dir.path(), &OPEN_ENTRY, REWRITE_INVOCATIONS);
    // A non-zero `calls` stores 5, answers false and never calls `value`; zero evaluates the
    // test once, with the `value` call's increment kept.
    assert!(
        OPEN_ENTRY.expected.contains("positive:string:false:5"),
        "{}",
        OPEN_ENTRY.expected
    );
    assert!(
        OPEN_ENTRY.expected.contains("positive:string:true:1"),
        "{}",
        OPEN_ENTRY.expected
    );

    // The false arm at 27 is owned by both the entry path (24) and the test (13), and the entry
    // path owns an independent store, so neither the abbreviation nor a closed conditional value
    // covers the merge at 28. The whole method is refused and every instruction is quoted by BCI;
    // its behaviour is only the original class's fixed run above.
    let report = report(OPEN_ENTRY.class, "BooleanMergeControls");
    let member = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"positive")
        .unwrap();
    let ClassSourceOutcome::Recovered { report: body, .. } = &member.outcome else {
        panic!("positive did not produce a body: {:?}", member.outcome)
    };
    // Instruction starts, from `javap -v` of the rewritten class.
    assert_quoted(body, &[0, 3, 6, 7, 10, 13, 16, 17, 20, 21, 24, 27, 28]);
    assert!(
        !body.text.contains("instanceof java.lang.String ? 1 : 0)"),
        "{}",
        body.text
    );
}

#[test]
fn renamed_revalued_and_shifted_same_shape_controls_recover_and_run_alike() {
    // A same-shape variant, not an independent hold-out: it only shows the invariants survive
    // other names, counter updates and BCIs.
    let dir = common::ScratchDir::new("boolean-merge-probe");
    let classes = dir.path().join("original");
    compile_java8(&classes, &[("PolarityProbe.java", PROBE)], false);
    let class = fs::read(classes.join("PolarityProbe.class")).unwrap();
    let invocations = "affirm=0 deny=0 affirm=5";
    let original = run(&classes, &[], "PolarityProbe", "taps", invocations);
    assert!(original.contains("affirm:string:true:3"), "{original}");
    assert!(original.contains("deny:string:false:-1"), "{original}");

    let report = report(&class, "PolarityProbe");
    assert_eq!(
        java_body(&report, "affirm"),
        "{\n    PolarityProbe.taps = PolarityProbe.taps + 1;\n    return tap(arg0) instanceof java.lang.String;\n}"
    );
    assert_eq!(
        java_body(&report, "deny"),
        "{\n    PolarityProbe.taps = PolarityProbe.taps - 3;\n    return !(tap(arg0) instanceof java.lang.String);\n}"
    );
    let recovered = dir.path().join("recovered");
    assert_eq!(
        run(
            &recovered,
            &[("PolarityProbe.java", &non_comment_text(&report.text))],
            "PolarityProbe",
            "taps",
            invocations
        ),
        original
    );
}
