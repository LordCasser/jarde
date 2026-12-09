//! Public Engine coverage for a divergent conditional with one physical terminal `areturn`.
mod common;

use common::{
    ScratchDir, class_source_request, compile_java8, java_tool, non_comment_text, open_snapshot,
    recover_class_source,
};
use jarde::*;
use std::{fs, path::Path, process::Command};

struct Leg {
    name: &'static str,
    base: &'static [u8],
    shifted: &'static [u8],
    refused: &'static [u8],
}

macro_rules! leg {
    ($name:literal) => {
        Leg {
            name: $name,
            base: include_bytes!(concat!(
                "fixtures/recover-divergent-ternary-statement-split/",
                $name,
                "/DivergentReturn.class"
            )),
            shifted: include_bytes!(concat!(
                "fixtures/recover-divergent-ternary-statement-split/",
                $name,
                "/ShiftedReturn.class"
            )),
            refused: include_bytes!(concat!(
                "fixtures/recover-divergent-ternary-statement-split/",
                $name,
                "/RefusedReturn.class"
            )),
        }
    };
}

const LEGS: [Leg; 2] = [leg!("modern"), leg!("native")];
const DRIVE: &str = include_str!("fixtures/recover-divergent-ternary-statement-split/Drive.java");

fn recover(bytes: &[u8], class: &str) -> ClassSourceReport {
    recover_class_source(
        &open_snapshot(bytes.to_vec()),
        class,
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::all(),
        &mut task_budget(&[]).expect("bounded default budget"),
    )
}

fn body<'a>(class: &'a ClassSourceReport, name: &str) -> &'a RecoveryReport {
    let member = class
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap_or_else(|| panic!("missing {name}: {}", class.text));
    let ClassSourceOutcome::Recovered { report, .. } = &member.outcome else {
        panic!("{name}: {:?}", member.outcome);
    };
    report
}

fn assert_split(
    body: &RecoveryReport,
    bytes: &[u8],
    selector: (&str, &str),
    branch: u32,
    join: u32,
) {
    assert_eq!(body.representation, Representation::Java, "{}", body.text);
    assert_eq!(body.quality, Quality::Structured, "{}", body.text);
    let text = non_comment_text(&body.text);
    assert!(text.contains("if (") && text.contains("else {"), "{text}");
    assert_eq!(text.matches("return ").count(), 2, "{text}");
    let physical = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes::from_unicode(selector.0),
            descriptor: JvmBytes::from_unicode(selector.1),
        },
        &mut task_budget(&[]).unwrap(),
    )
    .expect("the frozen method has readable physical instructions");
    assert!(physical.stopped_at.is_none());
    assert_eq!(
        physical.instructions.last().map(|i| (i.bci, i.opcode)),
        Some((join, 0xb0))
    );
    for instruction in &physical.instructions {
        let bci = instruction.bci;
        let segments = body.source_map.of_bci(bci);
        assert!(!segments.is_empty(), "unmapped BCI {bci}: {}", body.text);
        if instruction.opcode == 0xa7 {
            assert!(
                segments
                    .iter()
                    .any(|s| s.text(&body.text).trim_start().starts_with("return "))
            );
        }
        if bci > branch
            && let Some(cp) = instruction.constant_pool_index
        {
            assert!(
                segments.iter().any(|s| {
                    std::iter::once(s.origin().primary())
                        .chain(s.origin().derived())
                        .any(|origin| {
                            origin.bci() == bci
                                && origin.cp() == Some(cp)
                                && origin
                                    .method()
                                    .is_some_and(|method| method.name.0 == selector.0.as_bytes())
                        })
                }),
                "missing member and CP #{cp} for BCI {bci}"
            );
        }
    }
    assert_eq!(
        body.text_of_bci(join)
            .into_iter()
            .filter(|segment| segment.contains("return "))
            .count(),
        2,
        "both distinct return statements must map to the physical areturn: {:?}",
        body.text_of_bci(join)
    );
}

#[test]
fn terminal_object_return_splits_and_keeps_physical_origins() {
    for leg in &LEGS {
        let base = recover(leg.base, "DivergentReturn");
        assert_split(
            body(&base, "value"),
            leg.base,
            ("value", "(Z)Ljava/lang/Object;"),
            1,
            13,
        );
        let same = body(&base, "same");
        assert_eq!(same.quality, Quality::Structured, "{}", same.text);
        assert!(
            same.text.contains("? \"left\" : \"right\""),
            "{}",
            same.text
        );
        let separate = body(&base, "separate");
        assert_eq!(separate.quality, Quality::Structured, "{}", separate.text);
        assert_eq!(
            non_comment_text(&separate.text).matches("return ").count(),
            2
        );

        let shifted = recover(leg.shifted, "ShiftedReturn");
        assert_split(
            body(&shifted, "selected"),
            leg.shifted,
            ("selected", "(ZI)Ljava/lang/Object;"),
            12,
            25,
        );
    }
}

#[test]
fn invocation_generic_return_poly_expression_and_handler_keep_the_refusal() {
    for leg in &LEGS {
        let class = recover(leg.refused, "RefusedReturn");
        for name in ["argument", "genericResult", "targetTyped"] {
            let refused = body(&class, name);
            assert_eq!(
                refused.representation,
                Representation::Mixed,
                "{name}: {}",
                refused.text
            );
            assert!(
                refused.text.contains("do not have a conditional Java type"),
                "{name}: {}",
                refused.text
            );
            assert_eq!(
                non_comment_text(&refused.text).matches("return ").count(),
                0,
                "{name}: {}",
                refused.text
            );
        }
        let protected = body(&class, "protectedReturn");
        assert_eq!(
            protected.representation,
            Representation::Mixed,
            "{}",
            protected.text
        );
        assert!(
            !protected
                .text
                .contains("return java.lang.Integer.valueOf(4)"),
            "{}",
            protected.text
        );
    }
}

#[test]
fn stopped_terminal_split_publishes_no_method_body_or_origins() {
    let snapshot = open_snapshot(LEGS[0].shifted.to_vec());
    let request = class_source_request(&snapshot, "ShiftedReturn", EnvironmentPolicy::SingleClass);
    let evidence = RecoveryEvidenceRequest::all();
    let complete = recover(LEGS[0].shifted, "ShiftedReturn");
    let ExecutionReport::Complete { usage } = &body(&complete, "selected").execution else {
        panic!("selected must have a complete execution");
    };
    let mut limits = task_budget(&[]).unwrap().limits().clone();
    limits.analysis_steps = usage.analysis_steps - 1;
    let recover_with = |budget: &mut Budget| {
        Engine::new()
            .class_source_with_evidence(
                std::slice::from_ref(&snapshot),
                &request,
                &evidence,
                budget,
            )
            .expect("stops are returned as outcomes")
    };
    let OperationOutcome::Performed(stopped) = recover_with(&mut Budget::new(limits)) else {
        panic!("the late budget stop must reach selected");
    };
    let stopped = body(&stopped, "selected");
    assert!(matches!(
        stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::AnalysisSteps
            },
            ..
        }
    ));
    assert!(!stopped.produced() && stopped.text.is_empty() && stopped.source_map.is_empty());

    let token = CancellationToken::new();
    token.cancel();
    let mut cancelled =
        Budget::with_cancellation_token(task_budget(&[]).unwrap().limits().clone(), token);
    let execution = match recover_with(&mut cancelled) {
        OperationOutcome::Incomplete(report) => report.execution,
        OperationOutcome::Performed(report) => {
            assert!(report.methods.is_empty());
            report.execution
        }
        other => panic!("expected a cancellation, got {other:?}"),
    };
    assert!(matches!(execution, ExecutionReport::Cancelled { .. }));
}

fn run(classes: &Path, input: &str) -> String {
    let output = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classes)
        .args(["Drive", input])
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("runner output is UTF-8")
}

#[test]
#[ignore = "requires javac --release 8 and java"]
fn complete_recovered_classes_recompile_and_match_all_paths() {
    let scratch = ScratchDir::new("divergent-terminal-return");
    for leg in &LEGS {
        let original = scratch.path().join(leg.name).join("original");
        let recovered = scratch.path().join(leg.name).join("recovered");
        compile_java8(
            &original,
            &[
                (
                    "DivergentReturn.java",
                    include_str!(
                        "fixtures/recover-divergent-ternary-statement-split/DivergentReturn.java"
                    ),
                ),
                (
                    "ShiftedReturn.java",
                    include_str!(
                        "fixtures/recover-divergent-ternary-statement-split/ShiftedReturn.java"
                    ),
                ),
                ("Drive.java", DRIVE),
            ],
            false,
        );
        fs::write(original.join("DivergentReturn.class"), leg.base).unwrap();
        fs::write(original.join("ShiftedReturn.class"), leg.shifted).unwrap();
        let base = recover(leg.base, "DivergentReturn");
        let shifted = recover(leg.shifted, "ShiftedReturn");
        compile_java8(
            &recovered,
            &[
                ("DivergentReturn.java", &base.text),
                ("ShiftedReturn.java", &shifted.text),
                ("Drive.java", DRIVE),
            ],
            false,
        );

        for (input, expected) in [
            (
                "DivergentReturn",
                "java.lang.Integer:1\njava.lang.Integer:1\njava.lang.String:left\njava.lang.String:s\njava.lang.String:s\njava.lang.String:right\n",
            ),
            (
                "ShiftedReturn",
                "prefix|test|number|java.lang.Integer:37\nprefix|test|number|java.lang.ArithmeticException\nprefix|test|word|java.lang.String:renamed\nprefix|test|word|java.lang.String:renamed\n",
            ),
        ] {
            assert_eq!(run(&original, input), expected, "{} {input}", leg.name);
            assert_eq!(run(&recovered, input), expected, "{} {input}", leg.name);
        }
    }
}
