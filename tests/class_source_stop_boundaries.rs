//! Pre-body stop boundaries for `Engine::class_source_with_evidence`.
//!
//! Covers exhausted `analysis_steps`, `ir_items`, `elapsed_millis`, pre-cancelled tokens, and
//! `method_bodies = 1` on a two-method class, plus the unrestricted baseline control.

mod common;

use common::{class_source_request, compile_single_class, non_comment_text, open_snapshot};
use jarde::*;
use std::sync::OnceLock;

const TWO_BODIES_SOURCE: &str = r#"
public class TwoBodies {
    static int first() { return 1; }
    static int second() { return 2; }
}
"#;

fn two_bodies_class() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| {
        compile_single_class(
            "two-bodies-stops",
            "TwoBodies.java",
            TWO_BODIES_SOURCE,
            "TwoBodies.class",
        )
    })
}

fn produced(method: &ClassSourceMethod) -> bool {
    matches!(
        &method.outcome,
        ClassSourceOutcome::Recovered { report, .. }
            if report.content != RecoveryContent::NotProduced
    )
}

fn method_named<'a>(
    methods: &'a [ClassSourceMethod],
    name: &[u8],
) -> Option<&'a ClassSourceMethod> {
    methods
        .iter()
        .find(|method| method.item.name.raw().0.as_slice() == name)
}

fn assert_budget_stop(execution: &ExecutionReport, expected: BudgetDimension) {
    match execution {
        ExecutionReport::Partial { reason, .. } | ExecutionReport::Failed { reason, .. } => {
            assert_eq!(
                reason,
                &TerminationReason::BudgetExceeded {
                    dimension: expected,
                },
                "{execution:?}"
            );
        }
        other => panic!("expected {expected:?} stop, got {other:?}"),
    }
}

fn assert_bodies_not_both_published(text: &str) {
    let body = non_comment_text(text);
    assert!(
        !(body.contains("return 1") && body.contains("return 2")),
        "both method bodies were published:\n{text}"
    );
}

#[test]
fn zero_analysis_steps_does_not_decode_method_bodies() {
    let snapshot = open_snapshot(two_bodies_class().to_vec());
    let request = class_source_request(&snapshot, "TwoBodies", EnvironmentPolicy::SingleClass);
    let mut limits = task_limits(&[]).expect("task limits");
    limits.analysis_steps = 0;
    let mut budget = Budget::new(limits);
    let outcome = Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let usage = budget.usage();
    assert_eq!(
        (usage.method_bodies, usage.ir_items, usage.analysis_steps),
        (0, 0, 0)
    );
    match outcome {
        Ok(OperationOutcome::Performed(report)) => {
            assert_budget_stop(&report.execution, BudgetDimension::AnalysisSteps);
            assert_eq!(
                (
                    report.usage.method_bodies,
                    report.usage.ir_items,
                    report.usage.analysis_steps
                ),
                (0, 0, 0)
            );
            assert!(report.methods.iter().all(|method| !produced(method)));
            assert_bodies_not_both_published(&report.text);
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert_budget_stop(&candidates.execution, BudgetDimension::AnalysisSteps);
        }
        Ok(OperationOutcome::Ambiguous(candidates)) => {
            panic!("one class is not ambiguous: {candidates:?}")
        }
        Err(Error::BudgetExceeded { dimension, .. }) => {
            assert_eq!(dimension, BudgetDimension::AnalysisSteps);
        }
        Err(error) => panic!("unexpected class-source error: {error}"),
    }
}

#[test]
fn zero_ir_items_does_not_decode_method_bodies() {
    let snapshot = open_snapshot(two_bodies_class().to_vec());
    let request = class_source_request(&snapshot, "TwoBodies", EnvironmentPolicy::SingleClass);
    let mut limits = task_limits(&[]).expect("task limits");
    limits.ir_items = 0;
    let mut budget = Budget::new(limits);
    let outcome = Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert_eq!(
        (budget.usage().method_bodies, budget.usage().ir_items),
        (0, 0)
    );
    match outcome {
        Ok(OperationOutcome::Performed(report)) => {
            assert_budget_stop(&report.execution, BudgetDimension::IrItems);
            assert_eq!((report.usage.method_bodies, report.usage.ir_items), (0, 0));
            assert!(
                report
                    .methods
                    .iter()
                    .all(|method| !matches!(method.outcome, ClassSourceOutcome::Recovered { .. }))
            );
            assert_bodies_not_both_published(&report.text);
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert_budget_stop(&candidates.execution, BudgetDimension::IrItems);
        }
        Ok(OperationOutcome::Ambiguous(candidates)) => {
            panic!("one class is not ambiguous: {candidates:?}")
        }
        Err(Error::BudgetExceeded { dimension, .. }) => {
            assert_eq!(dimension, BudgetDimension::IrItems);
        }
        Err(error) => panic!("unexpected class-source error: {error}"),
    }
}

#[test]
fn zero_elapsed_does_not_decode_method_bodies() {
    let snapshot = open_snapshot(two_bodies_class().to_vec());
    let request = class_source_request(&snapshot, "TwoBodies", EnvironmentPolicy::SingleClass);
    let mut limits = task_limits(&[]).expect("task limits");
    limits.elapsed_millis = 0;
    let mut budget = Budget::new(limits);
    let outcome = Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert_eq!(
        (budget.usage().method_bodies, budget.usage().ir_items),
        (0, 0)
    );
    match outcome {
        Ok(OperationOutcome::Performed(report)) => {
            assert_budget_stop(&report.execution, BudgetDimension::ElapsedMillis);
            assert_eq!((report.usage.method_bodies, report.usage.ir_items), (0, 0));
            assert_bodies_not_both_published(&report.text);
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert_budget_stop(&candidates.execution, BudgetDimension::ElapsedMillis);
        }
        Ok(OperationOutcome::Ambiguous(candidates)) => {
            panic!("one class is not ambiguous: {candidates:?}")
        }
        Err(Error::BudgetExceeded { dimension, .. }) => {
            assert_eq!(dimension, BudgetDimension::ElapsedMillis);
        }
        Err(error) => panic!("unexpected class-source error: {error}"),
    }
}

#[test]
fn already_cancelled_does_not_decode_method_bodies() {
    let snapshot = open_snapshot(two_bodies_class().to_vec());
    let request = class_source_request(&snapshot, "TwoBodies", EnvironmentPolicy::SingleClass);
    let limits = task_limits(&[]).expect("task limits");
    let token = CancellationToken::new();
    token.cancel();
    let mut budget = Budget::with_cancellation_token(limits, token);
    let outcome = Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert_eq!(
        (budget.usage().method_bodies, budget.usage().ir_items),
        (0, 0)
    );
    match outcome {
        Ok(OperationOutcome::Performed(report)) => {
            assert!(matches!(
                report.execution,
                ExecutionReport::Cancelled { .. }
            ));
            assert_eq!((report.usage.method_bodies, report.usage.ir_items), (0, 0));
            assert!(report.methods.iter().all(|method| !produced(method)));
            assert_bodies_not_both_published(&report.text);
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert!(matches!(
                candidates.execution,
                ExecutionReport::Cancelled { .. }
            ));
        }
        Ok(OperationOutcome::Ambiguous(candidates)) => {
            panic!("one class is not ambiguous: {candidates:?}")
        }
        Err(Error::Cancelled { .. }) => {}
        Err(error) => panic!("unexpected class-source error: {error}"),
    }
}

#[test]
fn one_method_body_keeps_the_decoded_method() {
    let snapshot = open_snapshot(two_bodies_class().to_vec());
    let request = class_source_request(&snapshot, "TwoBodies", EnvironmentPolicy::SingleClass);
    let limits = task_limits(&[BudgetOverride::new("method_bodies", 1).expect("legal limit")])
        .expect("task limits");
    let mut budget = Budget::new(limits);
    let outcome = Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let Ok(OperationOutcome::Performed(report)) = outcome else {
        panic!("the class source request is performed: {outcome:?}");
    };
    assert_budget_stop(&report.execution, BudgetDimension::MethodBodies);
    assert_eq!(report.usage.method_bodies, 1);
    assert_eq!(budget.usage().method_bodies, 1);

    let produced_methods: Vec<_> = report
        .methods
        .iter()
        .filter(|method| produced(method))
        .collect();
    assert_eq!(produced_methods.len(), 1);
    assert_eq!(produced_methods[0].item.name.raw().0.as_slice(), b"<init>");

    let produced_at = report
        .methods
        .iter()
        .position(produced)
        .expect("decoded method present");
    if let Some(refused) = report.methods.get(produced_at + 1) {
        let ClassSourceOutcome::Recovered {
            report: run,
            analysis,
        } = &refused.outcome
        else {
            panic!("refused member stays recovered: {refused:?}");
        };
        assert_eq!(run.content, RecoveryContent::NotProduced);
        assert_budget_stop(&analysis.execution, BudgetDimension::MethodBodies);
    }

    let first = method_named(&report.methods, b"first");
    let second = method_named(&report.methods, b"second");
    assert!(!(first.is_some_and(produced) && second.is_some_and(produced)));
}

#[test]
fn normal_budget_recovers_every_method_body() {
    let snapshot = open_snapshot(two_bodies_class().to_vec());
    let request = class_source_request(&snapshot, "TwoBodies", EnvironmentPolicy::SingleClass);
    let mut budget = task_budget(&[]).expect("default budget");
    let outcome = Engine::new()
        .class_source_with_evidence(
            std::slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        )
        .expect("normal budget succeeds");
    let OperationOutcome::Performed(report) = outcome else {
        panic!("TwoBodies resolves to one class: {outcome:?}");
    };
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert_eq!(report.usage.method_bodies, 3);
    assert!(produced(
        method_named(&report.methods, b"first").expect("first")
    ));
    assert!(produced(
        method_named(&report.methods, b"second").expect("second")
    ));
    let body = non_comment_text(&report.text);
    assert!(body.contains("return 1"), "{}", report.text);
    assert!(body.contains("return 2"), "{}", report.text);
}
