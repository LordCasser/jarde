//! Class-level projection safety boundaries: multi-site anonymous allocation consistency,
//! double-brace stop rollback, enum declaration/clinit ordering, and JLS §12.4.2 / §12.5
//! static/instance initializer side-effect and forward-read barriers.

mod common;

use common::{
    ScratchDir, compile_java8, compile_single_class, non_comment_text, open_snapshot,
    recover_class_source, store_jar,
};
use jarde::*;
use std::fs;

const ANON_DOUBLE_SOURCE: &str =
    include_str!("fixtures/proved-java-structure/anonymous-double-site/AnonymousDoubleSite.java");

const TWO_CAP_ROOT: &[u8] = include_bytes!(
    "fixtures/proved-java-structure/anonymous-super-mixed-refusals/two-capture-fields/TwoCaptureFields.class"
);
const TWO_CAP_CHILD: &[u8] = include_bytes!(
    "fixtures/proved-java-structure/anonymous-super-mixed-refusals/two-capture-fields/TwoCaptureFields$1.class"
);
const TWO_CAP_BASE: &[u8] =
    include_bytes!("fixtures/proved-java-structure/anonymous-super-mixed-direct/Base.class");

const DB: &[u8] = include_bytes!("fixtures/proved-java-structure/double-brace-capture/v8/DB.class");
const DB1: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v8/DB$1.class");
const DB2: &[u8] =
    include_bytes!("fixtures/proved-java-structure/double-brace-capture/v8/DB$2.class");

fn assert_consistent_two_anonymous(text: &str, outer: &str, base: &str) {
    let code = non_comment_text(text);
    let n1 = format!("{outer}$1");
    let n2 = format!("{outer}$2");
    let has1 = code.contains(&n1);
    let has2 = code.contains(&n2);
    assert_eq!(
        has1, has2,
        "both anonymous allocations must stay physical or both inline:\n{code}"
    );
    let inlined = code.matches(&format!("new {base}()")).count();
    let physical = code.contains(&format!("new {outer}$"));
    assert!(
        !(physical && inlined > 0),
        "mixed inlined and physical anonymous sites:\n{code}"
    );
    if !has1 {
        assert!(inlined >= 2 && !physical, "missing inlined sites:\n{code}");
    } else if physical && code.contains(&format!("class {outer}$")) {
        for name in [&n1, &n2] {
            if code.contains(&format!("new {name}")) {
                assert!(
                    code.contains(&format!("class {name}")),
                    "dangling `new {name}`:\n{code}"
                );
            }
        }
    }
}

#[test]
fn two_superclass_allocations_in_one_method_do_not_dangle_one_name() {
    let dir = ScratchDir::new("anon-double-site");
    compile_java8(
        dir.path(),
        &[("AnonymousDoubleSite.java", ANON_DOUBLE_SOURCE)],
        true,
    );
    let root = fs::read(dir.path().join("AnonymousDoubleSite.class")).unwrap();
    let first = fs::read(dir.path().join("AnonymousDoubleSite$1.class")).unwrap();
    let second = fs::read(dir.path().join("AnonymousDoubleSite$2.class")).unwrap();
    let base = fs::read(dir.path().join("DoubleBase.class")).unwrap();
    assert!(
        root.windows(b"AnonymousDoubleSite$1".len())
            .any(|w| w == b"AnonymousDoubleSite$1")
            && root
                .windows(b"AnonymousDoubleSite$2".len())
                .any(|w| w == b"AnonymousDoubleSite$2")
    );
    let snapshot = open_snapshot(store_jar(&[
        (b"AnonymousDoubleSite.class", root.as_slice()),
        (b"AnonymousDoubleSite$1.class", first.as_slice()),
        (b"AnonymousDoubleSite$2.class", second.as_slice()),
        (b"DoubleBase.class", base.as_slice()),
    ]));
    let report = recover_class_source(
        &snapshot,
        "AnonymousDoubleSite",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert_consistent_two_anonymous(&report.text, "AnonymousDoubleSite", "DoubleBase");
}

#[test]
fn two_methods_each_with_one_superclass_allocation_do_not_dangle_one_name() {
    let dir = ScratchDir::new("anon-two-methods");
    compile_java8(
        dir.path(),
        &[(
            "TwoMethods.java",
            "abstract class TwoBase { abstract int value(); }\npublic final class TwoMethods {\n    static TwoBase first() { return new TwoBase() { int value() { return 1; } }; }\n    static TwoBase second() { return new TwoBase() { int value() { return 2; } }; }\n}\n",
        )],
        true,
    );
    let root = fs::read(dir.path().join("TwoMethods.class")).unwrap();
    let first = fs::read(dir.path().join("TwoMethods$1.class")).unwrap();
    let second = fs::read(dir.path().join("TwoMethods$2.class")).unwrap();
    let base = fs::read(dir.path().join("TwoBase.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[
        (b"TwoMethods.class", root.as_slice()),
        (b"TwoMethods$1.class", first.as_slice()),
        (b"TwoMethods$2.class", second.as_slice()),
        (b"TwoBase.class", base.as_slice()),
    ]));
    let report = recover_class_source(
        &snapshot,
        "TwoMethods",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert_consistent_two_anonymous(&report.text, "TwoMethods", "TwoBase");
}

#[test]
fn two_capture_fields_keep_the_physical_allocation_and_the_shape_refusal() {
    let snapshot = open_snapshot(store_jar(&[
        (b"TwoCaptureFields.class", TWO_CAP_ROOT),
        (b"TwoCaptureFields$1.class", TWO_CAP_CHILD),
        (b"Base.class", TWO_CAP_BASE),
    ]));
    let report = recover_class_source(
        &snapshot,
        "TwoCaptureFields",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    assert!(report.text.contains("new TwoCaptureFields$1("));
    assert!(!report.text.contains("new Base("));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|diag| diag.code == "anonymous_super_child_shape_unproved")
    );
}

#[test]
fn a_later_double_brace_stop_leaves_neither_allocation_rewritten() {
    let snapshot = open_snapshot(store_jar(&[
        (b"DB.class", DB),
        (b"DB$1.class", DB1),
        (b"DB$2.class", DB2),
    ]));
    let evidence = RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap);
    let expressions = |report: &ClassSourceReport| -> Vec<String> {
        let ClassSourceAnonymousInterfaceProjection::Projected { derived } =
            &report.anonymous_interface_projection
        else {
            return Vec::new();
        };
        derived
            .iter()
            .filter_map(|projection| {
                let slice = report.text.get(projection.start..projection.end)?;
                (projection.kind == MemberFamilyDerivedKind::NestedAnonymousExpression
                    && slice.starts_with("new java.util.ArrayList"))
                .then(|| slice.to_owned())
            })
            .collect()
    };

    let full = recover_class_source(
        &snapshot,
        "DB",
        EnvironmentPolicy::PlainJar,
        &evidence,
        &mut task_budget(&[]).unwrap(),
    );
    assert!(matches!(full.execution, ExecutionReport::Complete { .. }));
    assert_eq!(expressions(&full).len(), 2);

    let mut limits = task_limits(&[]).unwrap();
    limits.output_bytes = full.usage.output_bytes.saturating_sub(1);
    let stopped = recover_class_source(
        &snapshot,
        "DB",
        EnvironmentPolicy::PlainJar,
        &evidence,
        &mut Budget::new(limits),
    );
    assert!(matches!(
        stopped.execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes
            },
            ..
        } | ExecutionReport::Failed {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes
            },
            ..
        }
    ));
    assert!(expressions(&stopped).is_empty());
    assert!(stopped.text.contains("DB$1") && stopped.text.contains("DB$2"));
}

#[test]
fn enum_constant_arguments_and_static_block_calls_keep_order() {
    let order_bytes = compile_single_class(
        "enum-order",
        "EnumOrder.java",
        "public enum EnumOrder {\n    A(tick(1)), B(tick(2));\n    final int n;\n    EnumOrder(int n) { this.n = n; }\n    static int tick(int n) { return n; }\n}\n",
        "EnumOrder.class",
    );
    let order_snap = open_snapshot(order_bytes);
    let order_report = recover_class_source(
        &order_snap,
        "EnumOrder",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let order_body = non_comment_text(&order_report.text);
    let first = order_body.find("tick(1)").expect("tick(1)");
    let second = order_body.find("tick(2)").expect("tick(2)");
    assert!(first < second);
    assert!(!order_body.contains("B(tick(1))") && !order_body.contains("A(tick(2))"));

    let call_bytes = compile_single_class(
        "enum-call",
        "EnumCall.java",
        "public enum EnumCall {\n    A, B;\n    static { tick(); }\n    static void tick() {}\n}\n",
        "EnumCall.class",
    );
    let call_snap = open_snapshot(call_bytes);
    let call_report = recover_class_source(
        &call_snap,
        "EnumCall",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let call_body = non_comment_text(&call_report.text);
    let is_token = |at: usize, name: &str| {
        let end = at + name.len();
        (at == 0 || !call_body.as_bytes()[at - 1].is_ascii_alphanumeric())
            && (end == call_body.len() || !call_body.as_bytes()[end].is_ascii_alphanumeric())
    };
    let a = call_body
        .match_indices('A')
        .find(|(at, _)| is_token(*at, "A"))
        .map(|(at, _)| at)
        .expect("constant A");
    let call = call_body.find("tick();").expect("tick();");
    assert!(a < call);
    assert!(!call_body.contains("A(tick())"));
}

#[test]
fn instance_and_static_initializer_barriers_preserve_effect_and_read_order() {
    // Forward read in constructor
    let forward_bytes = compile_single_class(
        "forward-field",
        "ForwardField.java",
        "public class ForwardField {\n    int earlier;\n    int later;\n    ForwardField() {\n        this.earlier = this.later;\n        this.later = 1;\n    }\n}\n",
        "ForwardField.class",
    );
    let forward_snap = open_snapshot(forward_bytes);
    let forward = recover_class_source(
        &forward_snap,
        "ForwardField",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    let forward_body = non_comment_text(&forward.text);
    let read = [
        "this.earlier = this.later",
        "this.earlier = ForwardField.this.later",
        "ForwardField.this.earlier = this.later",
        "ForwardField.this.earlier = ForwardField.this.later",
    ]
    .into_iter()
    .filter_map(|needle| forward_body.find(needle))
    .min()
    .expect("read of later");
    let write = ["this.later = 1", "ForwardField.this.later = 1"]
        .into_iter()
        .filter_map(|needle| forward_body.find(needle))
        .min()
        .expect("write of later");
    assert!(read < write);

    // Call between instance writes
    let call_bytes = compile_single_class(
        "instance-init-call",
        "InitCall.java",
        "public class InitCall {\n    int first;\n    int second;\n    InitCall() {\n        this.first = 1;\n        tick();\n        this.second = 2;\n    }\n    void tick() {}\n}\n",
        "InitCall.class",
    );
    let call_snap = open_snapshot(call_bytes);
    let init_call = recover_class_source(
        &call_snap,
        "InitCall",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    for name in [b"first".as_slice(), b"second".as_slice()] {
        let decl = init_call
            .fields
            .iter()
            .find(|f| f.item.name.raw().0 == name)
            .and_then(|f| f.declaration.as_deref())
            .expect("field declaration");
        assert!(!decl.contains(" = "), "{decl}");
    }
    let f1 = init_call.text.find("this.first = 1").unwrap();
    let tick = init_call.text.find("tick()").unwrap();
    let f2 = init_call.text.find("this.second = 2").unwrap();
    assert!(f1 < tick && tick < f2);

    // Throw between instance writes
    let inst_throw_bytes = compile_single_class(
        "instance-throw",
        "ThrowInit.java",
        "public class ThrowInit {\n    int first;\n    int second;\n    ThrowInit() {\n        this.first = 1;\n        if (this.first == 0) { throw new IllegalStateException(); }\n        this.second = 2;\n    }\n}\n",
        "ThrowInit.class",
    );
    let inst_throw_snap = open_snapshot(inst_throw_bytes);
    let inst_throw = recover_class_source(
        &inst_throw_snap,
        "ThrowInit",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    for name in [b"first".as_slice(), b"second".as_slice()] {
        let decl = inst_throw
            .fields
            .iter()
            .find(|f| f.item.name.raw().0 == name)
            .and_then(|f| f.declaration.as_deref())
            .expect("field declaration");
        assert!(!decl.contains(" = "), "{decl}");
    }
    let it_body = non_comment_text(&inst_throw.text);
    let it_first = it_body
        .find("this.first = 1")
        .or_else(|| it_body.find("ThrowInit.this.first = 1"))
        .unwrap();
    let it_throw = it_body
        .find("throw new IllegalStateException")
        .or_else(|| it_body.find("throw new java.lang.IllegalStateException"))
        .unwrap();
    let it_second = it_body
        .find("this.second = 2")
        .or_else(|| it_body.find("ThrowInit.this.second = 2"))
        .unwrap();
    assert!(it_first < it_throw && it_throw < it_second);

    // Throw between static writes
    let static_throw_bytes = compile_single_class(
        "static-throw",
        "ThrowBetween.java",
        "public class ThrowBetween {\n    static int first;\n    static int second;\n    static {\n        first = 1;\n        if (first == 0) { throw new IllegalStateException(); }\n        second = 2;\n    }\n}\n",
        "ThrowBetween.class",
    );
    let static_throw_snap = open_snapshot(static_throw_bytes);
    let static_throw = recover_class_source(
        &static_throw_snap,
        "ThrowBetween",
        EnvironmentPolicy::SingleClass,
        &RecoveryEvidenceRequest::essential(),
        &mut task_budget(&[]).unwrap(),
    );
    for name in [b"first".as_slice(), b"second".as_slice()] {
        let decl = static_throw
            .fields
            .iter()
            .find(|f| f.item.name.raw().0 == name)
            .and_then(|f| f.declaration.as_deref())
            .expect("field declaration");
        assert!(!decl.contains(" = "), "{decl}");
    }
    let st_body = non_comment_text(&static_throw.text);
    let st_first = st_body
        .find("first = 1")
        .or_else(|| st_body.find("ThrowBetween.first = 1"))
        .unwrap();
    let st_throw = st_body
        .find("throw new IllegalStateException")
        .or_else(|| st_body.find("throw new java.lang.IllegalStateException"))
        .unwrap();
    let st_second = st_body
        .find("second = 2")
        .or_else(|| st_body.find("ThrowBetween.second = 2"))
        .unwrap();
    assert!(st_first < st_throw && st_throw < st_second);
}
