//! Public Engine acceptance gate for S5-6.6 (`tasks.md` 6.6 / A5.1–A5.3):
//! single-candidate atomic transactions, independent committed prefix preservation with honest
//! `Partial` reporting, and immediate global-stop truncation (`BudgetExceeded`, `Cancelled`,
//! `ElapsedMillis`) with zero post-stop `Body`/`MethodIr` decodes and zero whole-class rebuild.

mod common;

use common::{
    ScratchDir, class_source_request, compile_java8, compile_single_class, non_comment_text,
    open_snapshot, recover_class_source, store_jar,
};
use jarde::*;
use std::fs;

fn assert_class_map_valid(report: &ClassSourceReport) {
    assert_eq!(
        report.class_map.digest(),
        *blake3::hash(report.text.as_bytes()).as_bytes(),
        "class_map digest must match published text"
    );
    for record in report.class_map.records() {
        assert!(record.start <= record.end);
        assert!(
            report.text.get(record.start..record.end).is_some(),
            "class_map range {}..{} must lie on UTF-8 boundaries of text (len={})",
            record.start,
            record.end,
            report.text.len()
        );
    }
}

fn produced_body_count(report: &ClassSourceReport) -> usize {
    report
        .methods
        .iter()
        .filter(|method| {
            matches!(
                &method.outcome,
                ClassSourceOutcome::Recovered { report, .. }
                    if report.content != RecoveryContent::NotProduced
            )
        })
        .count()
}

#[test]
fn static_initializer_group_output_stop_is_all_or_nothing_and_preserves_independent_methods() {
    let bytes = compile_single_class(
        "s56-static-init-atomic",
        "StaticAtomic.java",
        r#"
public class StaticAtomic {
    static final int FIRST;
    static final int SECOND;
    static {
        FIRST = compute(11);
        SECOND = compute(29);
    }
    static int compute(int n) { return n * 2 + 1; }
    static int independent() { return 77; }
}
"#,
        "StaticAtomic.class",
    );
    let snapshot = open_snapshot(bytes);
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);

    let full = recover_class_source(
        &snapshot,
        "StaticAtomic",
        EnvironmentPolicy::SingleClass,
        &evidence,
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(full.execution, ExecutionReport::Complete { .. }));
    assert!(matches!(
        full.initializer_proof,
        ClassSourceInitializerProof::Proved { .. }
    ));
    let full_code = non_comment_text(&full.text);
    assert!(
        full_code.contains("FIRST = compute(11)")
            || full_code.contains("FIRST = StaticAtomic.compute(11)")
    );
    assert!(
        full_code.contains("SECOND = compute(29)")
            || full_code.contains("SECOND = StaticAtomic.compute(29)")
    );
    assert!(full_code.contains("return 77;"));
    assert_class_map_valid(&full);

    let full_output = full.usage.output_bytes;
    assert!(full_output > 1);

    let mut tight_limits = task_limits(&[]).unwrap();
    tight_limits.output_bytes = full_output - 1;
    let mut tight_budget = Budget::new(tight_limits);
    let stopped = recover_class_source(
        &snapshot,
        "StaticAtomic",
        EnvironmentPolicy::SingleClass,
        &evidence,
        &mut tight_budget,
    );
    assert!(
        matches!(
            stopped.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes,
                },
                ..
            } | ExecutionReport::Failed {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes,
                },
                ..
            }
        ),
        "expected OutputBytes stop, got {:?}",
        stopped.execution
    );
    assert_eq!(stopped.usage.method_bodies, full.usage.method_bodies);
    assert_eq!(tight_budget.usage().method_bodies, full.usage.method_bodies);
    assert_class_map_valid(&stopped);

    // Atomic single-candidate check on the static initializer group: either both fields carry
    // projected `= ...` initializers or neither does (zero half-committed field group).
    let field_inits: Vec<bool> = stopped
        .fields
        .iter()
        .filter(|field| matches!(field.item.name.raw().0.as_slice(), b"FIRST" | b"SECOND"))
        .map(|field| {
            field
                .declaration
                .as_deref()
                .is_some_and(|decl| decl.contains(" = "))
        })
        .collect();
    assert_eq!(field_inits.len(), 2);
    assert_eq!(
        field_inits[0], field_inits[1],
        "static initializer group must never half-commit one field without its sibling: {:?}",
        stopped.fields
    );
    assert!(
        !field_inits[0],
        "stopped static initializer candidate must roll back both fields"
    );
    // Independent already-recovered method remains intact.
    assert!(
        non_comment_text(&stopped.text).contains("return 77;"),
        "independent method body should stay intact:\n{}",
        stopped.text
    );
}

#[test]
fn independent_committed_first_pass_survives_later_post_assembly_output_stop() {
    let dir = ScratchDir::new("s56-prefix-survives-post-stop");
    compile_java8(
        dir.path(),
        &[(
            "PrefixHost.java",
            r#"
public class PrefixHost {
    static int guardCheck(boolean ok, int x) {
        assert ok;
        return x + 1;
    }

    public static class NestedLeaf {
        public static int leafValue() {
            return 42;
        }
    }
}
"#,
        )],
        false,
    );
    let host = fs::read(dir.path().join("PrefixHost.class")).unwrap();
    let leaf = fs::read(dir.path().join("PrefixHost$NestedLeaf.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[
        (b"PrefixHost.class", host.as_slice()),
        (b"PrefixHost$NestedLeaf.class", leaf.as_slice()),
    ]));
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);

    let full = recover_class_source(
        &snapshot,
        "PrefixHost",
        EnvironmentPolicy::PlainJar,
        &evidence,
        &mut task_budget(&[]).unwrap(),
    );
    assert!(
        matches!(full.execution, ExecutionReport::Complete { .. }),
        "baseline should complete: {:?}",
        full.execution
    );
    let full_code = non_comment_text(&full.text);
    assert!(
        full_code.contains("assert arg0;"),
        "assert should commit:\n{}",
        full.text
    );
    assert!(
        !full_code.contains("$assertionsDisabled"),
        "assert switch field should be hidden:\n{}",
        full.text
    );
    assert!(
        full_code.contains("class NestedLeaf"),
        "nested static member should fold:\n{}",
        full.text
    );
    assert_class_map_valid(&full);

    // One byte short of the complete run stops the post-assembly member fold on OutputBytes
    // without touching the already-committed first-pass `assert` projection.
    let mut limits = task_limits(&[]).unwrap();
    limits.output_bytes = full.usage.output_bytes - 1;
    let mut stopped_budget = Budget::new(limits);
    let stopped = recover_class_source(
        &snapshot,
        "PrefixHost",
        EnvironmentPolicy::PlainJar,
        &evidence,
        &mut stopped_budget,
    );
    assert!(
        matches!(
            stopped.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes,
                },
                ..
            } | ExecutionReport::Failed {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::OutputBytes,
                },
                ..
            }
        ),
        "expected OutputBytes stop, got {:?}",
        stopped.execution
    );
    let stopped_code = non_comment_text(&stopped.text);
    assert!(
        stopped_code.contains("assert arg0;"),
        "earlier independent first-pass assert commit must be preserved:\n{}",
        stopped.text
    );
    assert!(
        !stopped_code.contains("$assertionsDisabled"),
        "earlier independent assert field hide must remain committed:\n{}",
        stopped.text
    );
    assert!(
        !stopped_code.contains("class NestedLeaf"),
        "stopped post-assembly member fold must not half-commit:\n{}",
        stopped.text
    );
    assert_class_map_valid(&stopped);
    for record in stopped.class_map.records() {
        assert!(
            !stopped.text[record.start..record.end].contains("NestedLeaf"),
            "rolled-back nested fold must leave zero class_map spans"
        );
    }
    assert!(
        stopped.usage.method_bodies <= full.usage.method_bodies,
        "post-stop truncation must not decode extra bodies"
    );
    assert_eq!(
        stopped.usage.method_bodies,
        stopped_budget.usage().method_bodies
    );
}

#[test]
fn global_stop_kinds_halt_immediately_with_zero_post_stop_body_decodes() {
    let dir = ScratchDir::new("s56-global-stops");
    compile_java8(
        dir.path(),
        &[(
            "StopTarget.java",
            r#"
public class StopTarget {
    static int m1() { return 1; }
    static int m2() { return 2; }
    static int m3() { return 3; }
    static int m4() { return 4; }

    public static class Child {
        static int c1() { return 10; }
        static int c2() { return 20; }
    }
}
"#,
        )],
        false,
    );
    let root = fs::read(dir.path().join("StopTarget.class")).unwrap();
    let child = fs::read(dir.path().join("StopTarget$Child.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[
        (b"StopTarget.class", root.as_slice()),
        (b"StopTarget$Child.class", child.as_slice()),
    ]));
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);
    let request = class_source_request(&snapshot, "StopTarget", EnvironmentPolicy::PlainJar);

    // Control: unrestricted run decodes root (5 methods incl. <init>) + child (3 methods incl. <init>).
    let full = recover_class_source(
        &snapshot,
        "StopTarget",
        EnvironmentPolicy::PlainJar,
        &evidence,
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(full.execution, ExecutionReport::Complete { .. }));
    assert!(full.usage.method_bodies >= 7);
    assert!(non_comment_text(&full.text).contains("class Child"));

    // 1. MethodBodies = 2: stops after 2 decodes, never touches remaining root methods or Child.
    let mut mb_limits = task_limits(&[]).unwrap();
    mb_limits.method_bodies = 2;
    let mut mb_budget = Budget::new(mb_limits);
    let mb_report = recover_class_source(
        &snapshot,
        "StopTarget",
        EnvironmentPolicy::PlainJar,
        &evidence,
        &mut mb_budget,
    );
    assert!(
        matches!(
            mb_report.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::MethodBodies,
                },
                ..
            }
        ),
        "expected Partial(MethodBodies), got {:?}",
        mb_report.execution
    );
    assert_eq!(mb_report.usage.method_bodies, 2);
    assert_eq!(mb_budget.usage().method_bodies, 2);
    let produced = produced_body_count(&mb_report);
    assert!(
        (1..=2).contains(&produced),
        "expected 1..=2 produced bodies before MethodBodies=2 stop, got {produced}"
    );
    assert!(
        mb_report.methods.len() < full.methods.len(),
        "remaining root methods must be truncated immediately after global MethodBodies stop"
    );
    assert!(
        !non_comment_text(&mb_report.text).contains("class Child"),
        "global stop must not enter child preparation"
    );
    assert_class_map_valid(&mb_report);

    // 2. Cancelled token: zero body decodes and zero IR items.
    let token = CancellationToken::new();
    token.cancel();
    let mut cancel_budget = Budget::with_cancellation_token(task_limits(&[]).unwrap(), token);
    let cancel_outcome = Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &evidence,
        &mut cancel_budget,
    );
    assert_eq!(cancel_budget.usage().method_bodies, 0);
    assert_eq!(cancel_budget.usage().ir_items, 0);
    match cancel_outcome {
        Ok(OperationOutcome::Performed(report)) => {
            assert!(matches!(
                report.execution,
                ExecutionReport::Cancelled { .. }
            ));
            assert_eq!(report.usage.method_bodies, 0);
            assert_class_map_valid(&report);
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert!(matches!(
                candidates.execution,
                ExecutionReport::Cancelled { .. }
            ));
        }
        Err(Error::Cancelled { .. }) => {}
        other => panic!("expected Cancelled stop, got {other:?}"),
    }

    // 3. ElapsedMillis = 0: zero body decodes and zero IR items.
    let mut elapsed_limits = task_limits(&[]).unwrap();
    elapsed_limits.elapsed_millis = 0;
    let mut elapsed_budget = Budget::new(elapsed_limits);
    let elapsed_outcome = Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snapshot),
        &request,
        &evidence,
        &mut elapsed_budget,
    );
    assert_eq!(elapsed_budget.usage().method_bodies, 0);
    assert_eq!(elapsed_budget.usage().ir_items, 0);
    match elapsed_outcome {
        Ok(OperationOutcome::Performed(report)) => {
            assert!(matches!(
                report.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::ElapsedMillis,
                    },
                    ..
                } | ExecutionReport::Failed {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::ElapsedMillis,
                    },
                    ..
                }
            ));
            assert_eq!(report.usage.method_bodies, 0);
            assert_class_map_valid(&report);
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert!(matches!(
                candidates.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::ElapsedMillis,
                    },
                    ..
                } | ExecutionReport::Failed {
                    reason: TerminationReason::BudgetExceeded {
                        dimension: BudgetDimension::ElapsedMillis,
                    },
                    ..
                }
            ));
        }
        Err(Error::BudgetExceeded {
            dimension: BudgetDimension::ElapsedMillis,
            ..
        }) => {}
        other => panic!("expected ElapsedMillis stop, got {other:?}"),
    }
}

#[test]
fn local_nested_refusal_keeps_independent_first_pass_commit_and_valid_map() {
    // Host has both an independent first-pass `assert` commitment and a nested static member whose
    // class file is intentionally omitted from the JAR so the nested fold refuses locally.
    let dir = ScratchDir::new("s56-local-refusal-keeps-prefix");
    compile_java8(
        dir.path(),
        &[(
            "MixedRefusalHost.java",
            r#"
public class MixedRefusalHost {
    static int check(boolean flag, int v) {
        assert flag;
        return v + 3;
    }

    public static class MissingChild {
        public static int value() { return 5; }
    }
}
"#,
        )],
        false,
    );
    let host = fs::read(dir.path().join("MixedRefusalHost.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[(b"MixedRefusalHost.class", host.as_slice())]));
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);

    let report = recover_class_source(
        &snapshot,
        "MixedRefusalHost",
        EnvironmentPolicy::PlainJar,
        &evidence,
        &mut task_budget(&[]).unwrap(),
    );
    let code = non_comment_text(&report.text);
    assert!(
        code.contains("assert arg0;"),
        "independent assert commit must survive missing nested child refusal:\n{}",
        report.text
    );
    assert!(
        !code.contains("$assertionsDisabled"),
        "independent assert field hide must survive:\n{}",
        report.text
    );
    assert!(
        !code.contains("class MissingChild"),
        "missing nested child must not be fabricated:\n{}",
        report.text
    );
    assert!(
        matches!(
            report.member_family,
            ClassSourceMemberFamily::Refused { .. } | ClassSourceMemberFamily::RefusedPair { .. }
        ),
        "expected nested member refusal, got {:?}",
        report.member_family
    );
    assert_class_map_valid(&report);
}
