//! Task 6.3 / A5.2 gate: synthetic-member hiding closure and observable-domain boundaries across
//! `access$NNN`, covariant/generic `bridge`, lambda companion, and array-constructor helper.

mod common;

use common::{
    ScratchDir, compile_java8, non_comment_text, open_snapshot, recover_class_source, store_jar,
};
use jarde::*;
use std::fs;

fn compile_jar_entries(prefix: &str, sources: &[(&str, &str)], class_files: &[&str]) -> Vec<u8> {
    let dir = ScratchDir::new(prefix);
    compile_java8(dir.path(), sources, false);
    let owned: Vec<(Vec<u8>, Vec<u8>)> = class_files
        .iter()
        .map(|rel| {
            let bytes = fs::read(dir.path().join(rel))
                .unwrap_or_else(|error| panic!("missing compiled class `{rel}`: {error}"));
            (rel.as_bytes().to_vec(), bytes)
        })
        .collect();
    let refs: Vec<(&[u8], &[u8])> = owned
        .iter()
        .map(|(name, bytes)| (name.as_slice(), bytes.as_slice()))
        .collect();
    store_jar(&refs)
}

fn find_synthetic_method_name(report: &ClassSourceReport, needle: &str) -> Option<String> {
    report.methods.iter().find_map(|method| {
        let name = String::from_utf8_lossy(&method.item.name.raw().0).into_owned();
        name.contains(needle).then_some(name)
    })
}

fn mentions_symbol_count(
    snapshot: &ArtifactSnapshot,
    owner: &str,
    name: &str,
    descriptor: &str,
) -> usize {
    let request = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes(owner.as_bytes().to_vec()),
                name: JvmBytes(name.as_bytes().to_vec()),
                descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: ConsumerSchema::new(
            1,
            [
                ConsumerKind::Invocation,
                ConsumerKind::Constant,
                ConsumerKind::Bootstrap,
            ],
        ),
        max_items: 16,
        cursor: None,
    };
    let mut budget = task_budget(&[]).expect("query budget");
    let report = Engine::new()
        .query(snapshot, &request, &mut budget)
        .expect("query succeeds");
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "expected Complete query for {owner}.{name}{descriptor}, got {:?}",
        report.execution
    );
    report.items.len()
}

fn recover_with_snapshots(
    snapshots: &[ArtifactSnapshot],
    internal_name: &str,
    policy: EnvironmentPolicy,
    multi_release: MultiReleasePolicy,
    budget: &mut Budget,
) -> ClassSourceReport {
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(internal_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshots[0].id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    match Engine::new()
        .class_source_with_evidence(
            snapshots,
            &request,
            &RecoveryEvidenceRequest::essential(),
            budget,
        )
        .expect("class_source succeeds")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("expected Performed for {internal_name}, got {other:?}"),
    }
}

fn set_method_flags_synthetic_bridge(class_bytes: &[u8], target_method_name: &str) -> Vec<u8> {
    let mut out = class_bytes.to_vec();
    let mut cursor = 8usize;
    let cp_count = u16::from_be_bytes([out[cursor], out[cursor + 1]]);
    cursor += 2;
    let mut utf8 = std::collections::HashMap::<u16, String>::new();
    let mut idx = 1u16;
    while idx < cp_count {
        let tag = out[cursor];
        cursor += 1;
        match tag {
            1 => {
                let len = u16::from_be_bytes([out[cursor], out[cursor + 1]]) as usize;
                cursor += 2;
                let text = String::from_utf8_lossy(&out[cursor..cursor + len]).into_owned();
                utf8.insert(idx, text);
                cursor += len;
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => cursor += 4,
            5 | 6 => {
                cursor += 8;
                idx += 1;
            }
            7 | 8 | 16 | 19 | 20 => cursor += 2,
            15 => cursor += 3,
            other => panic!("unexpected constant pool tag {other}"),
        }
        idx += 1;
    }
    cursor += 6; // access_flags + this_class + super_class
    let interfaces_count = u16::from_be_bytes([out[cursor], out[cursor + 1]]) as usize;
    cursor += 2 + interfaces_count * 2;
    let fields_count = u16::from_be_bytes([out[cursor], out[cursor + 1]]) as usize;
    cursor += 2;
    for _ in 0..fields_count {
        cursor += 6;
        let attrs = u16::from_be_bytes([out[cursor], out[cursor + 1]]) as usize;
        cursor += 2;
        for _ in 0..attrs {
            cursor += 2;
            let len = u32::from_be_bytes([
                out[cursor],
                out[cursor + 1],
                out[cursor + 2],
                out[cursor + 3],
            ]) as usize;
            cursor += 4 + len;
        }
    }
    let methods_count = u16::from_be_bytes([out[cursor], out[cursor + 1]]) as usize;
    cursor += 2;
    let mut patched = false;
    for _ in 0..methods_count {
        let flags_offset = cursor;
        let flags = u16::from_be_bytes([out[flags_offset], out[flags_offset + 1]]);
        let name_idx = u16::from_be_bytes([out[cursor + 2], out[cursor + 3]]);
        cursor += 6;
        let attrs = u16::from_be_bytes([out[cursor], out[cursor + 1]]) as usize;
        cursor += 2;
        if utf8.get(&name_idx).map(String::as_str) == Some(target_method_name) {
            let new_flags = flags | 0x1040; // ACC_SYNTHETIC | ACC_BRIDGE
            out[flags_offset..flags_offset + 2].copy_from_slice(&new_flags.to_be_bytes());
            patched = true;
        }
        for _ in 0..attrs {
            cursor += 2;
            let len = u32::from_be_bytes([
                out[cursor],
                out[cursor + 1],
                out[cursor + 2],
                out[cursor + 3],
            ]) as usize;
            cursor += 4 + len;
        }
    }
    assert!(patched, "method `{target_method_name}` not found to patch");
    out
}

#[test]
fn all_four_synthetic_kinds_hide_in_closed_jar_and_remain_queryable() {
    // 1. access$NNN (non-static inner class reading outer private field)
    let access_jar = compile_jar_entries(
        "s53-access-hide",
        &[(
            "p/AccessHost.java",
            r#"package p;
public class AccessHost {
    private int secret = 7;
    public class Inner {
        public int read() { return secret; }
    }
    public int run() { return new Inner().read(); }
}
"#,
        )],
        &["p/AccessHost.class", "p/AccessHost$Inner.class"],
    );
    let access_snap = open_snapshot(access_jar);
    let mut budget = task_budget(&[]).unwrap();
    let access_report = recover_class_source(
        &access_snap,
        "p/AccessHost",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let access_bridge = access_report
        .methods
        .iter()
        .find(|m| String::from_utf8_lossy(&m.item.name.raw().0).starts_with("access$"))
        .expect("javac emits an access$ bridge for private field access from Inner");
    let access_name = String::from_utf8_lossy(&access_bridge.item.name.raw().0).into_owned();
    let access_desc = String::from_utf8_lossy(&access_bridge.item.descriptor.raw().0).into_owned();
    assert!(
        !non_comment_text(&access_report.text).contains(&access_name),
        "closed JAR must hide proved access$ bridge:\n{}",
        access_report.text
    );
    assert!(
        mentions_symbol_count(&access_snap, "p/AccessHost", &access_name, &access_desc) >= 1,
        "Engine::query MentionsSymbol must keep physical reference to hidden {access_name}"
    );

    // 2. Covariant / generic bridge
    let bridge_jar = compile_jar_entries(
        "s53-bridge-hide",
        &[(
            "p/CovariantBox.java",
            r#"package p;
class BaseBox<T> {
    public T get() { return null; }
}
public class CovariantBox extends BaseBox<String> {
    @Override
    public String get() { return "ok"; }
}
"#,
        )],
        &["p/BaseBox.class", "p/CovariantBox.class"],
    );
    let bridge_snap = open_snapshot(bridge_jar);
    let mut budget = task_budget(&[]).unwrap();
    let bridge_report = recover_class_source(
        &bridge_snap,
        "p/CovariantBox",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let bridge_method = bridge_report
        .methods
        .iter()
        .find(|m| {
            m.item.name.raw().0 == b"get" && m.item.descriptor.raw().0 == b"()Ljava/lang/Object;"
        })
        .expect("javac emits synthetic covariant bridge ()Ljava/lang/Object;");
    assert!(
        !non_comment_text(&bridge_report.text).contains("Object get()"),
        "closed JAR must hide proved covariant bridge:\n{}",
        bridge_report.text
    );
    assert!(
        bridge_method.item.access_flags & 0x1040 == 0x1040,
        "covariant bridge retains physical ACC_SYNTHETIC|ACC_BRIDGE identity"
    );
    assert!(
        mentions_symbol_count(
            &bridge_snap,
            "p/CovariantBox",
            "get",
            "()Ljava/lang/String;"
        ) >= 1,
        "Engine::query MentionsSymbol still sees the bridge's physical forward edge"
    );

    // 3. Lambda companion
    let lambda_jar = compile_jar_entries(
        "s53-lambda-hide",
        &[(
            "p/LambdaHost.java",
            r#"package p;
import java.util.function.IntUnaryOperator;
public class LambdaHost {
    public static IntUnaryOperator make() {
        return x -> x + 1;
    }
}
"#,
        )],
        &["p/LambdaHost.class"],
    );
    let lambda_snap = open_snapshot(lambda_jar);
    let mut budget = task_budget(&[]).unwrap();
    let lambda_report = recover_class_source(
        &lambda_snap,
        "p/LambdaHost",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let lambda_method = lambda_report
        .methods
        .iter()
        .find(|m| String::from_utf8_lossy(&m.item.name.raw().0).starts_with("lambda$"))
        .expect("javac emits lambda$ companion");
    let lambda_name = String::from_utf8_lossy(&lambda_method.item.name.raw().0).into_owned();
    let lambda_desc = String::from_utf8_lossy(&lambda_method.item.descriptor.raw().0).into_owned();
    assert!(
        !non_comment_text(&lambda_report.text).contains(&lambda_name),
        "closed JAR must hide proved lambda companion:\n{}",
        lambda_report.text
    );
    assert!(
        mentions_symbol_count(&lambda_snap, "p/LambdaHost", &lambda_name, &lambda_desc) >= 1,
        "Engine::query MentionsSymbol must keep bootstrap handle reference to hidden {lambda_name}"
    );

    // 4. Array-constructor helper
    let array_snap =
        open_snapshot(include_bytes!("fixtures/s1-array-helper-raw/ascii.jar").to_vec());
    let mut budget = task_budget(&[]).unwrap();
    let array_report = recover_class_source(
        &array_snap,
        "Subject",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let array_method = array_report
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"lambda$arrayCtor$0")
        .expect("fixture carries physical array-constructor helper");
    let array_desc = String::from_utf8_lossy(&array_method.item.descriptor.raw().0).into_owned();
    assert!(
        !non_comment_text(&array_report.text).contains("lambda$arrayCtor$0"),
        "closed JAR must omit proved array helper:\n{}",
        array_report.text
    );
    assert!(
        mentions_symbol_count(&array_snap, "Subject", "lambda$arrayCtor$0", &array_desc) >= 1,
        "Engine::query MentionsSymbol must keep bootstrap reference to omitted array helper"
    );
}

#[test]
fn open_world_scope_keeps_all_four_synthetic_members_declared() {
    let extra_jar = compile_jar_entries(
        "s53-open-world-extra",
        &[("q/Extra.java", "package q; public class Extra {}")],
        &["q/Extra.class"],
    );
    let extra_snap = open_snapshot(extra_jar);

    // 1. access$NNN kept in open world (2 snapshots)
    let access_jar = compile_jar_entries(
        "s53-open-access",
        &[(
            "p/AccessHost.java",
            r#"package p;
public class AccessHost {
    private int secret = 7;
    public class Inner { public int read() { return secret; } }
    public int run() { return new Inner().read(); }
}
"#,
        )],
        &["p/AccessHost.class", "p/AccessHost$Inner.class"],
    );
    let access_snap = open_snapshot(access_jar);
    let mut budget = task_budget(&[]).unwrap();
    let access_open = recover_with_snapshots(
        &[access_snap, extra_snap.clone()],
        "p/AccessHost",
        EnvironmentPolicy::PlainJar,
        MultiReleasePolicy::Disabled,
        &mut budget,
    );
    let access_name = find_synthetic_method_name(&access_open, "access$").expect("access$ present");
    assert!(
        non_comment_text(&access_open.text).contains(&access_name),
        "open-world scope must keep {access_name} declared:\n{}",
        access_open.text
    );

    // 2. Covariant bridge kept in open world (2 snapshots)
    let bridge_jar = compile_jar_entries(
        "s53-open-bridge",
        &[(
            "p/CovariantBox.java",
            r#"package p;
class BaseBox<T> { public T get() { return null; } }
public class CovariantBox extends BaseBox<String> {
    @Override public String get() { return "ok"; }
}
"#,
        )],
        &["p/BaseBox.class", "p/CovariantBox.class"],
    );
    let bridge_snap = open_snapshot(bridge_jar);
    let mut budget = task_budget(&[]).unwrap();
    let bridge_open = recover_with_snapshots(
        &[bridge_snap, extra_snap.clone()],
        "p/CovariantBox",
        EnvironmentPolicy::PlainJar,
        MultiReleasePolicy::Disabled,
        &mut budget,
    );
    assert!(
        non_comment_text(&bridge_open.text).contains("Object get()"),
        "open-world scope must keep covariant bridge declared:\n{}",
        bridge_open.text
    );

    // 3. Lambda companion kept in open world (MultiRelease enabled)
    let lambda_jar = compile_jar_entries(
        "s53-open-lambda",
        &[(
            "p/LambdaHost.java",
            r#"package p;
import java.util.function.IntUnaryOperator;
public class LambdaHost {
    public static IntUnaryOperator make() { return x -> x + 1; }
}
"#,
        )],
        &["p/LambdaHost.class"],
    );
    let lambda_snap = open_snapshot(lambda_jar);
    let mut budget = task_budget(&[]).unwrap();
    let lambda_open = recover_with_snapshots(
        &[lambda_snap],
        "p/LambdaHost",
        EnvironmentPolicy::PlainJar,
        MultiReleasePolicy::Enabled,
        &mut budget,
    );
    let lambda_name = find_synthetic_method_name(&lambda_open, "lambda$").expect("lambda$ present");
    assert!(
        non_comment_text(&lambda_open.text).contains(&lambda_name),
        "multi-release scope must keep {lambda_name} declared:\n{}",
        lambda_open.text
    );

    // 4. Array helper kept in open world (2 snapshots)
    let array_snap =
        open_snapshot(include_bytes!("fixtures/s1-array-helper-raw/ascii.jar").to_vec());
    let mut budget = task_budget(&[]).unwrap();
    let array_open = recover_with_snapshots(
        &[array_snap, extra_snap],
        "Subject",
        EnvironmentPolicy::PlainJar,
        MultiReleasePolicy::Disabled,
        &mut budget,
    );
    assert!(
        non_comment_text(&array_open.text).contains("lambda$arrayCtor$0"),
        "open-world scope must keep array helper declared:\n{}",
        array_open.text
    );
}

#[test]
fn missing_third_party_javax_servlet_dependency_blocks_hiding() {
    // Compile with javax.servlet.Filter on the compile path, then omit Filter.class from the JAR.
    let jar = compile_jar_entries(
        "s53-missing-javax-servlet",
        &[
            (
                "javax/servlet/Filter.java",
                "package javax.servlet; public interface Filter { void init(); }",
            ),
            (
                "p/MissingDepHost.java",
                r#"package p;
import java.util.function.IntUnaryOperator;
import javax.servlet.Filter;
class Base<T> { public T get() { return null; } }
public class MissingDepHost extends Base<String> {
    private int secret = 9;
    public Filter dep;
    public class Inner { public int read() { return secret; } }
    public int run() { return new Inner().read(); }
    @Override public String get() { return "x"; }
    public static IntUnaryOperator make() { return x -> x + 2; }
}
"#,
            ),
        ],
        &[
            "p/Base.class",
            "p/MissingDepHost.class",
            "p/MissingDepHost$Inner.class",
        ],
    );
    let snap = open_snapshot(jar);
    let mut budget = task_budget(&[]).unwrap();
    let report = recover_class_source(
        &snap,
        "p/MissingDepHost",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let body = non_comment_text(&report.text);
    let access_name = find_synthetic_method_name(&report, "access$").expect("access$ present");
    let lambda_name = find_synthetic_method_name(&report, "lambda$").expect("lambda$ present");
    assert!(
        body.contains(&access_name),
        "missing javax/servlet/Filter must keep {access_name} declared:\n{}",
        report.text
    );
    assert!(
        body.contains("Object get()"),
        "missing javax/servlet/Filter must keep covariant bridge declared:\n{}",
        report.text
    );
    assert!(
        body.contains(&lambda_name),
        "missing javax/servlet/Filter must keep {lambda_name} declared:\n{}",
        report.text
    );
}

#[test]
fn acc_synthetic_and_bridge_flags_alone_never_hide_an_unproved_member() {
    let dir = ScratchDir::new("s53-flags-only");
    compile_java8(
        dir.path(),
        &[(
            "p/FlagsOnly.java",
            r#"package p;
public class FlagsOnly {
    public int regular(int x) { return x + 42; }
}
"#,
        )],
        false,
    );
    let raw = fs::read(dir.path().join("p/FlagsOnly.class")).expect("compiled class");
    let patched = set_method_flags_synthetic_bridge(&raw, "regular");
    let snap = open_snapshot(store_jar(&[(b"p/FlagsOnly.class", &patched)]));
    let mut budget = task_budget(&[]).unwrap();
    let report = recover_class_source(
        &snap,
        "p/FlagsOnly",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(
        matches!(report.execution, ExecutionReport::Complete { .. }),
        "expected Complete report, got {:?}",
        report.execution
    );
    assert!(
        non_comment_text(&report.text).contains("regular("),
        "ACC_SYNTHETIC|ACC_BRIDGE alone must never hide an unproved method:\n{}",
        report.text
    );
}

#[test]
fn tight_scan_budget_or_cancellation_never_hides_synthetic_member_as_zero_uses() {
    let jar = compile_jar_entries(
        "s53-budget-stop",
        &[(
            "p/BudgetHost.java",
            r#"package p;
import java.util.function.IntUnaryOperator;
class Base<T> { public T get() { return null; } }
public class BudgetHost extends Base<String> {
    @Override public String get() { return "ok"; }
    public static IntUnaryOperator make() { return x -> x + 3; }
}
"#,
        )],
        &["p/Base.class", "p/BudgetHost.class"],
    );
    let snap = open_snapshot(jar);

    // Pre-cancelled budget stops immediately without producing a Complete hidden projection.
    let mut cancelled = task_budget(&[]).unwrap();
    cancelled.cancellation_token().cancel();
    let req = common::class_source_request(&snap, "p/BudgetHost", EnvironmentPolicy::PlainJar);
    match Engine::new().class_source_with_evidence(
        std::slice::from_ref(&snap),
        &req,
        &RecoveryEvidenceRequest::essential(),
        &mut cancelled,
    ) {
        Ok(OperationOutcome::Performed(report)) => {
            assert!(
                matches!(report.execution, ExecutionReport::Cancelled { .. }),
                "pre-cancelled budget must report Cancelled, got {:?}",
                report.execution
            );
            assert!(
                !report.text.contains("omitted") && !report.text.contains("hidden"),
                "cancelled run must not emit synthetic-hide markers:\n{}",
                report.text
            );
        }
        Ok(OperationOutcome::Incomplete(candidates)) => {
            assert!(matches!(
                candidates.execution,
                ExecutionReport::Cancelled { .. }
            ));
        }
        Err(Error::Cancelled { .. }) => {}
        other => panic!("unexpected pre-cancelled outcome: {other:?}"),
    }

    // Tight IrItems sweep: any non-Complete run must NOT report Complete and must NOT hide the
    // lambda companion when its body/use scan was cut short.
    let mut baseline_budget = task_budget(&[]).unwrap();
    let _baseline = recover_class_source(
        &snap,
        "p/BudgetHost",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut baseline_budget,
    );
    let full_ir_items = baseline_budget.usage().ir_items;
    assert!(full_ir_items > 4, "baseline must consume ir_items");
    let mut observed_non_complete = false;
    for limit in [1, full_ir_items / 2, full_ir_items.saturating_sub(1)] {
        let limits = Limits {
            ir_items: limit,
            ..Limits::default()
        };
        let mut tight = Budget::new(limits);
        match Engine::new().class_source_with_evidence(
            std::slice::from_ref(&snap),
            &req,
            &RecoveryEvidenceRequest::essential(),
            &mut tight,
        ) {
            Ok(OperationOutcome::Performed(report)) => {
                if !matches!(report.execution, ExecutionReport::Complete { .. }) {
                    observed_non_complete = true;
                    // If the lambda body text wasn't projected into `x ->`, it must not claim
                    // synthetic omission on an incomplete scan.
                    if report.text.contains("make(") && !report.text.contains("->") {
                        assert!(
                            !report.text.contains("omitted"),
                            "incomplete scan at ir_items={limit} must not hide unprojected lambda:\n{}",
                            report.text
                        );
                    }
                }
            }
            Ok(OperationOutcome::Incomplete(candidates)) => {
                assert!(
                    !matches!(candidates.execution, ExecutionReport::Complete { .. }),
                    "Incomplete outcome must not report Complete"
                );
                observed_non_complete = true;
            }
            Err(Error::BudgetExceeded { .. }) => {
                observed_non_complete = true;
            }
            other => panic!("unexpected outcome at ir_items={limit}: {other:?}"),
        }
    }
    assert!(
        observed_non_complete,
        "tight ir_items sweep must observe at least one non-Complete stop"
    );
}

#[test]
fn residual_external_direct_call_keeps_covariant_bridge_declared() {
    let dir = ScratchDir::new("s53-residual-bridge");
    compile_java8(
        dir.path(),
        &[(
            "p/SubBox01.java",
            r#"package p;
class BaseBox1<T> {
    public T get() { return null; }
}
public class SubBox01 extends BaseBox1<String> {
    @Override
    public String get() { return "ok"; }
}
class ExtCall1 {
    static Object call(BaseBox1 b) { return b.get(); }
}
"#,
        )],
        false,
    );
    let base = fs::read(dir.path().join("p/BaseBox1.class")).unwrap();
    let sub = fs::read(dir.path().join("p/SubBox01.class")).unwrap();
    let mut ext = fs::read(dir.path().join("p/ExtCall1.class")).unwrap();
    let needle = b"p/BaseBox1";
    let replacement = b"p/SubBox01";
    let pos = ext
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("ExtCall1 constant pool names p/BaseBox1");
    ext[pos..pos + needle.len()].copy_from_slice(replacement);

    let snap = open_snapshot(store_jar(&[
        (b"p/BaseBox1.class", &base),
        (b"p/SubBox01.class", &sub),
        (b"p/ExtCall1.class", &ext),
    ]));
    let mut budget = task_budget(&[]).unwrap();
    let report = recover_class_source(
        &snap,
        "p/SubBox01",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(
        non_comment_text(&report.text).contains("Object get()"),
        "residual direct caller of SubBox01.get()Ljava/lang/Object; must keep covariant bridge declared:\n{}",
        report.text
    );
}
