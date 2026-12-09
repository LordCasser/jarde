//! Task 6.3 / A5.2 gate: synthetic-member hiding closure and observable-domain boundaries across
//! `access$NNN`, covariant/generic `bridge`, lambda companion, and array-constructor helper.

mod common;

use common::{
    ScratchDir, compile_java8, java_tool, non_comment_text, open_snapshot, recover_class_source,
    store_jar,
};
use jarde::*;
use std::fs;
use std::path::Path;
use std::process::Command;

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
        !body.contains("Object get()"),
        "unrelated missing javax/servlet/Filter field must not block self-contained covariant bridge hiding:\n{}",
        report.text
    );
    assert!(
        body.contains(&lambda_name),
        "missing javax/servlet/Filter must keep {lambda_name} declared:\n{}",
        report.text
    );
}

#[test]
fn missing_bridge_scoped_dependency_keeps_bridge_declared() {
    // 1. Missing type referenced in bridge return/target descriptor keeps bridge declared,
    //    while a sibling bridge on the same class whose own types are closed still hides.
    let return_jar = compile_jar_entries(
        "s53-bridge-missing-return",
        &[
            (
                "javax/servlet/Filter.java",
                "package javax.servlet; public interface Filter { void init(); }",
            ),
            (
                "p/BridgeDeps.java",
                r#"package p;
import javax.servlet.Filter;
class Base<T, U> {
    public T getFilter() { return null; }
    public U getString() { return null; }
}
public class BridgeDeps extends Base<Filter, String> {
    @Override public Filter getFilter() { return null; }
    @Override public String getString() { return "ok"; }
}
"#,
            ),
        ],
        &["p/Base.class", "p/BridgeDeps.class"],
    );
    let return_snap = open_snapshot(return_jar);
    let mut budget = task_budget(&[]).unwrap();
    let return_report = recover_class_source(
        &return_snap,
        "p/BridgeDeps",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    let return_body = non_comment_text(&return_report.text);
    assert!(
        return_body.contains("Object getFilter()"),
        "bridge whose target returns missing javax/servlet/Filter must stay declared:\n{}",
        return_report.text
    );
    assert!(
        !return_body.contains("Object getString()"),
        "sibling bridge whose own types are closed must still hide:\n{}",
        return_report.text
    );

    // 2. Missing type referenced in bridge parameter & parameter cast keeps bridge declared.
    let cast_jar = compile_jar_entries(
        "s53-bridge-missing-cast",
        &[
            (
                "javax/servlet/Filter.java",
                "package javax.servlet; public interface Filter { void init(); }",
            ),
            (
                "p/CastDep.java",
                r#"package p;
import javax.servlet.Filter;
class Base<T> { public void accept(T value) {} }
public class CastDep extends Base<Filter> {
    @Override public void accept(Filter value) {}
}
"#,
            ),
        ],
        &["p/Base.class", "p/CastDep.class"],
    );
    let cast_snap = open_snapshot(cast_jar);
    let mut budget = task_budget(&[]).unwrap();
    let cast_report = recover_class_source(
        &cast_snap,
        "p/CastDep",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(
        non_comment_text(&cast_report.text).contains("accept(java.lang.Object")
            || non_comment_text(&cast_report.text).contains("accept(Object"),
        "bridge casting parameter to missing javax/servlet/Filter must stay declared:\n{}",
        cast_report.text
    );

    // 3. Missing type referenced ONLY in bridge Exceptions (override dropped throws) keeps bridge declared.
    let ex_jar = compile_jar_entries(
        "s53-bridge-missing-exception",
        &[
            (
                "javax/servlet/ServletException.java",
                "package javax.servlet; public class ServletException extends Exception {}",
            ),
            (
                "p/ExDep.java",
                r#"package p;
import javax.servlet.ServletException;
class Base<T> { public T run() throws ServletException { return null; } }
public class ExDep extends Base<String> {
    @Override public String run() { return "ok"; }
}
"#,
            ),
        ],
        &["p/Base.class", "p/ExDep.class"],
    );
    let ex_snap = open_snapshot(ex_jar);
    let mut budget = task_budget(&[]).unwrap();
    let ex_report = recover_class_source(
        &ex_snap,
        "p/ExDep",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(
        non_comment_text(&ex_report.text).contains("Object run()"),
        "bridge declaring missing javax/servlet/ServletException in Exceptions must stay declared:\n{}",
        ex_report.text
    );

    // 4. Missing super contract owner keeps bridge declared (refused at proof).
    let super_jar = compile_jar_entries(
        "s53-bridge-missing-super",
        &[
            (
                "javax/servlet/FilterBase.java",
                "package javax.servlet; public interface FilterBase<T> { T get(); }",
            ),
            (
                "p/SuperDep.java",
                r#"package p;
import javax.servlet.FilterBase;
public class SuperDep implements FilterBase<String> {
    @Override public String get() { return "ok"; }
}
"#,
            ),
        ],
        &["p/SuperDep.class"],
    );
    let super_snap = open_snapshot(super_jar);
    let mut budget = task_budget(&[]).unwrap();
    let super_report = recover_class_source(
        &super_snap,
        "p/SuperDep",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert!(
        non_comment_text(&super_report.text).contains("Object get()"),
        "bridge whose inherited contract owner is missing from the JAR must stay declared:\n{}",
        super_report.text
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

fn compile_java8_ex(
    src_dir: &Path,
    out_dir: &Path,
    sources: &[(&str, &str)],
    extra_flags: &[&str],
    classpath: Option<&Path>,
) {
    fs::create_dir_all(out_dir).expect("create output class dir");
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = src_dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent dir");
        }
        fs::write(&path, content).expect("write Java source");
        paths.push(path);
    }
    let mut cmd = Command::new(java_tool("javac"));
    cmd.args(["--release", "8", "-g:none"]);
    cmd.args(extra_flags);
    if let Some(cp) = classpath {
        cmd.arg("-cp").arg(cp);
    }
    cmd.arg("-d").arg(out_dir).args(&paths);
    let output = cmd.output().expect("javac starts");
    assert!(
        output.status.success(),
        "javac --release 8 failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_java_verified(classpath: &Path, main_class: &str) -> String {
    let output = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg(main_class)
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "java -Xverify:all {main_class} failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

fn jar_from_dir(dir: &Path, class_files: &[&str]) -> Vec<u8> {
    let owned: Vec<(Vec<u8>, Vec<u8>)> = class_files
        .iter()
        .map(|rel| {
            let bytes = fs::read(dir.join(rel))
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

struct ParsedMethodLayout {
    flags_offset: usize,
    name: Vec<u8>,
    descriptor: Vec<u8>,
    attr_count_offset: usize,
    end_offset: usize,
    attrs: Vec<(Vec<u8>, usize, usize)>,
}

struct ParsedClassLayout {
    cp_count: u16,
    pool_end: usize,
    utf8: std::collections::HashMap<u16, Vec<u8>>,
    class_entries: std::collections::HashMap<u16, u16>,
    nat_entries: std::collections::HashMap<u16, (u16, u16)>,
    methodref_entries: Vec<(u16, usize, u16, u16)>,
    class_flags_offset: usize,
    methods: Vec<ParsedMethodLayout>,
}

fn parse_class_layout(bytes: &[u8]) -> ParsedClassLayout {
    let mut cursor = 8usize;
    let cp_count = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
    cursor += 2;
    let mut utf8 = std::collections::HashMap::new();
    let mut class_entries = std::collections::HashMap::new();
    let mut nat_entries = std::collections::HashMap::new();
    let mut methodref_entries = Vec::new();
    let mut idx = 1u16;
    while idx < cp_count {
        let entry_offset = cursor;
        let tag = bytes[cursor];
        cursor += 1;
        match tag {
            1 => {
                let len = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
                cursor += 2;
                utf8.insert(idx, bytes[cursor..cursor + len].to_vec());
                cursor += len;
            }
            7 => {
                let name_idx = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
                class_entries.insert(idx, name_idx);
                cursor += 2;
            }
            10 => {
                let class_idx = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
                let nat_idx = u16::from_be_bytes([bytes[cursor + 2], bytes[cursor + 3]]);
                methodref_entries.push((idx, entry_offset, class_idx, nat_idx));
                cursor += 4;
            }
            12 => {
                let name_idx = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
                let desc_idx = u16::from_be_bytes([bytes[cursor + 2], bytes[cursor + 3]]);
                nat_entries.insert(idx, (name_idx, desc_idx));
                cursor += 4;
            }
            3 | 4 | 9 | 11 | 17 | 18 => cursor += 4,
            5 | 6 => {
                cursor += 8;
                idx += 1;
            }
            8 | 16 | 19 | 20 => cursor += 2,
            15 => cursor += 3,
            other => panic!("unexpected constant pool tag {other}"),
        }
        idx += 1;
    }
    let pool_end = cursor;
    let class_flags_offset = cursor;
    cursor += 6; // access_flags + this_class + super_class
    let interfaces_count = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
    cursor += 2 + interfaces_count * 2;
    let fields_count = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
    cursor += 2;
    for _ in 0..fields_count {
        cursor += 6;
        let attrs = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
        cursor += 2;
        for _ in 0..attrs {
            cursor += 2;
            let len = u32::from_be_bytes([
                bytes[cursor],
                bytes[cursor + 1],
                bytes[cursor + 2],
                bytes[cursor + 3],
            ]) as usize;
            cursor += 4 + len;
        }
    }
    let methods_count = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
    cursor += 2;
    let mut methods = Vec::with_capacity(methods_count);
    for _ in 0..methods_count {
        let flags_offset = cursor;
        let name_idx = u16::from_be_bytes([bytes[cursor + 2], bytes[cursor + 3]]);
        let desc_idx = u16::from_be_bytes([bytes[cursor + 4], bytes[cursor + 5]]);
        let attr_count_offset = cursor + 6;
        let attrs_count = u16::from_be_bytes([bytes[cursor + 6], bytes[cursor + 7]]) as usize;
        cursor += 8;
        let mut attrs = Vec::with_capacity(attrs_count);
        for _ in 0..attrs_count {
            let attr_name_idx = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
            let attr_len = u32::from_be_bytes([
                bytes[cursor + 2],
                bytes[cursor + 3],
                bytes[cursor + 4],
                bytes[cursor + 5],
            ]) as usize;
            let payload_offset = cursor + 6;
            let attr_name = utf8.get(&attr_name_idx).cloned().unwrap_or_default();
            attrs.push((attr_name, payload_offset, attr_len));
            cursor = payload_offset + attr_len;
        }
        methods.push(ParsedMethodLayout {
            flags_offset,
            name: utf8.get(&name_idx).cloned().unwrap_or_default(),
            descriptor: utf8.get(&desc_idx).cloned().unwrap_or_default(),
            attr_count_offset,
            end_offset: cursor,
            attrs,
        });
    }
    ParsedClassLayout {
        cp_count,
        pool_end,
        utf8,
        class_entries,
        nat_entries,
        methodref_entries,
        class_flags_offset,
        methods,
    }
}

fn patch_class_flags(bytes: &[u8], new_flags: u16) -> Vec<u8> {
    let layout = parse_class_layout(bytes);
    let mut out = bytes.to_vec();
    out[layout.class_flags_offset..layout.class_flags_offset + 2]
        .copy_from_slice(&new_flags.to_be_bytes());
    out
}

fn patch_method_flags_exact(
    bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    new_flags: u16,
) -> Vec<u8> {
    let layout = parse_class_layout(bytes);
    let method = layout
        .methods
        .iter()
        .find(|m| m.name.as_slice() == method_name && m.descriptor.as_slice() == descriptor)
        .unwrap_or_else(|| {
            panic!(
                "method {}{} not found",
                String::from_utf8_lossy(method_name),
                String::from_utf8_lossy(descriptor)
            )
        });
    let mut out = bytes.to_vec();
    out[method.flags_offset..method.flags_offset + 2].copy_from_slice(&new_flags.to_be_bytes());
    out
}

fn push_cp_utf8(buf: &mut Vec<u8>, text: &[u8]) {
    buf.push(1);
    buf.extend_from_slice(&u16::try_from(text.len()).unwrap().to_be_bytes());
    buf.extend_from_slice(text);
}

fn append_method_attr_raw(
    bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    attr_name: &[u8],
    extra_cp: &[u8],
    extra_cp_slots: u16,
    payload: &[u8],
) -> Vec<u8> {
    let layout = parse_class_layout(bytes);
    let attr_name_idx = layout.cp_count;
    let new_cp_count = layout.cp_count + 1 + extra_cp_slots;
    let mut inserted_cp = Vec::new();
    push_cp_utf8(&mut inserted_cp, attr_name);
    inserted_cp.extend_from_slice(extra_cp);

    let mut out = bytes.to_vec();
    out[8..10].copy_from_slice(&new_cp_count.to_be_bytes());
    out.splice(layout.pool_end..layout.pool_end, inserted_cp);

    let updated = parse_class_layout(&out);
    let method = updated
        .methods
        .iter()
        .find(|m| m.name.as_slice() == method_name && m.descriptor.as_slice() == descriptor)
        .expect("target method present after cp splice");
    let old_attr_count = u16::from_be_bytes([
        out[method.attr_count_offset],
        out[method.attr_count_offset + 1],
    ]);
    out[method.attr_count_offset..method.attr_count_offset + 2]
        .copy_from_slice(&(old_attr_count + 1).to_be_bytes());
    let mut attr_bytes = Vec::with_capacity(6 + payload.len());
    attr_bytes.extend_from_slice(&attr_name_idx.to_be_bytes());
    attr_bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    attr_bytes.extend_from_slice(payload);
    out.splice(method.end_offset..method.end_offset, attr_bytes);
    out
}

fn append_exceptions_attr(
    bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    exception_internal_name: &[u8],
) -> Vec<u8> {
    let layout = parse_class_layout(bytes);
    let ex_utf8_idx = layout.cp_count + 1;
    let ex_class_idx = layout.cp_count + 2;
    let mut extra_cp = Vec::new();
    push_cp_utf8(&mut extra_cp, exception_internal_name);
    extra_cp.push(7);
    extra_cp.extend_from_slice(&ex_utf8_idx.to_be_bytes());
    let mut payload = Vec::with_capacity(4);
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&ex_class_idx.to_be_bytes());
    append_method_attr_raw(
        bytes,
        method_name,
        descriptor,
        b"Exceptions",
        &extra_cp,
        2,
        &payload,
    )
}

fn append_marker_runtime_visible_annotation(
    bytes: &[u8],
    method_name: &[u8],
    descriptor: &[u8],
    annotation_descriptor: &[u8],
) -> Vec<u8> {
    let layout = parse_class_layout(bytes);
    let anno_utf8_idx = layout.cp_count + 1;
    let mut extra_cp = Vec::new();
    push_cp_utf8(&mut extra_cp, annotation_descriptor);
    let mut payload = Vec::with_capacity(6);
    payload.extend_from_slice(&1u16.to_be_bytes()); // num_annotations = 1
    payload.extend_from_slice(&anno_utf8_idx.to_be_bytes()); // type_index
    payload.extend_from_slice(&0u16.to_be_bytes()); // num_element_value_pairs = 0
    append_method_attr_raw(
        bytes,
        method_name,
        descriptor,
        b"RuntimeVisibleAnnotations",
        &extra_cp,
        1,
        &payload,
    )
}

fn retarget_methodref_owner(
    bytes: &[u8],
    method_name: &[u8],
    method_descriptor: &[u8],
    from_owner: &[u8],
    to_owner: &[u8],
) -> Vec<u8> {
    let layout = parse_class_layout(bytes);
    let new_utf8_idx = layout.cp_count;
    let new_class_idx = layout.cp_count + 1;
    let mut inserted_cp = Vec::new();
    push_cp_utf8(&mut inserted_cp, to_owner);
    inserted_cp.push(7);
    inserted_cp.extend_from_slice(&new_utf8_idx.to_be_bytes());

    let mut out = bytes.to_vec();
    let mut patched = false;
    for (_, entry_offset, class_idx, nat_idx) in &layout.methodref_entries {
        let Some(owner_utf8_idx) = layout.class_entries.get(class_idx) else {
            continue;
        };
        let Some((name_idx, desc_idx)) = layout.nat_entries.get(nat_idx) else {
            continue;
        };
        if layout.utf8.get(owner_utf8_idx).map(Vec::as_slice) == Some(from_owner)
            && layout.utf8.get(name_idx).map(Vec::as_slice) == Some(method_name)
            && layout.utf8.get(desc_idx).map(Vec::as_slice) == Some(method_descriptor)
        {
            out[entry_offset + 1..entry_offset + 3].copy_from_slice(&new_class_idx.to_be_bytes());
            patched = true;
        }
    }
    assert!(
        patched,
        "Methodref {}.{}{} not found",
        String::from_utf8_lossy(from_owner),
        String::from_utf8_lossy(method_name),
        String::from_utf8_lossy(method_descriptor)
    );
    out[8..10].copy_from_slice(&(layout.cp_count + 2).to_be_bytes());
    out.splice(layout.pool_end..layout.pool_end, inserted_cp);
    out
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create dst dir");
    for entry in fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("dir entry");
        let ty = entry.file_type().expect("file type");
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).expect("copy class file");
        }
    }
}

#[test]
fn bridge_metadata_protected_throws_and_json_array_shape_roundtrip_and_metamorphic() {
    let dir = ScratchDir::new("s53-bridge-meta-roundtrip");
    let orig_src = dir.path().join("orig_src");
    let orig_cls = dir.path().join("orig_cls");
    compile_java8_ex(
        &orig_src,
        &orig_cls,
        &[
            (
                "com/ext/CanIgnoreReturnValue.java",
                r#"package com.ext;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
@Retention(RetentionPolicy.CLASS)
public @interface CanIgnoreReturnValue {}
"#,
            ),
            (
                "p/Driver.java",
                r#"package p;
import com.ext.CanIgnoreReturnValue;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
import java.util.Arrays;
import java.util.List;

@Retention(RetentionPolicy.RUNTIME)
@interface VisTag { String value(); }

@Retention(RetentionPolicy.CLASS)
@interface InvisTag { String value(); }

interface PhonemeExpr {
    Iterable<String> getPhonemes();
}

abstract class ThrowsBase<T> {
    public abstract T narrow(final T input) throws IOException;
    public abstract T dropped(final T input) throws IOException;
}

abstract class ProtectedBase<T extends Exception> {
    protected abstract T makeError(Exception cause);
}

abstract class JsonBase {
    public abstract JsonBase deepCopy();
}

public class Driver {
    public static void main(String[] args) throws Exception {
        PhonemeExpr pe = new PhonemeList(Arrays.asList("a", "b"));
        ThrowsBase<String> tb = new ThrowsImpl();
        ProtectedBase<IllegalStateException> pb = new ProtectedSub();
        JsonBase jb = new JsonLike("v1");
        JsonBase copy = jb.deepCopy();

        StringBuilder sb = new StringBuilder();
        sb.append("phonemes=").append(pe.getPhonemes()).append('\n');
        sb.append("narrow=").append(tb.narrow("x")).append('\n');
        sb.append("dropped=").append(tb.dropped("y")).append('\n');
        sb.append("prot=").append(pb.makeError(new RuntimeException("boom")).getMessage()).append('\n');
        sb.append("json=").append(((JsonLike) copy).value()).append('\n');

        for (Class<?> cls : new Class<?>[] {
            PhonemeList.class, ThrowsImpl.class, ProtectedSub.class, JsonLike.class
        }) {
            java.lang.reflect.Method[] ms = cls.getDeclaredMethods();
            String[] sigs = new String[ms.length];
            for (int i = 0; i < ms.length; i++) {
                java.lang.reflect.Method m = ms[i];
                sigs[i] = cls.getSimpleName() + ":" + m.getName()
                    + ":" + m.getReturnType().getSimpleName()
                    + ":bridge=" + m.isBridge()
                    + ":synth=" + m.isSynthetic()
                    + ":mods=" + java.lang.reflect.Modifier.toString(m.getModifiers())
                    + ":ex=" + m.getExceptionTypes().length
                    + ":dep=" + m.isAnnotationPresent(Deprecated.class)
                    + ":vis=" + m.isAnnotationPresent(VisTag.class);
            }
            Arrays.sort(sigs);
            for (String s : sigs) {
                sb.append(s).append('\n');
            }
        }
        System.out.print(sb.toString());
    }
}
"#,
            ),
            (
                "p/PhonemeList.java",
                r#"package p;
import java.util.List;
public final class PhonemeList implements PhonemeExpr {
    private final List<String> phonemes;
    public PhonemeList(List<String> phonemes) {
        this.phonemes = phonemes;
    }
    @Override
    public List<String> getPhonemes() {
        return this.phonemes;
    }
}
"#,
            ),
            (
                "p/ThrowsImpl.java",
                r#"package p;
import java.io.FileNotFoundException;
public class ThrowsImpl extends ThrowsBase<String> {
    @Deprecated
    @VisTag("ok")
    @InvisTag("hidden")
    @Override
    public String narrow(final String input) throws FileNotFoundException {
        if (input == null) {
            throw new FileNotFoundException("missing");
        }
        return "N:" + input;
    }
    @Override
    public String dropped(final String input) {
        return "D:" + input;
    }
}
"#,
            ),
            (
                "p/ProtectedSub.java",
                r#"package p;
public class ProtectedSub extends ProtectedBase<IllegalStateException> {
    @Override
    protected IllegalStateException makeError(Exception cause) {
        return new IllegalStateException(cause.getMessage());
    }
}
"#,
            ),
            (
                "p/JsonLike.java",
                r#"package p;
import com.ext.CanIgnoreReturnValue;
public final class JsonLike extends JsonBase {
    private String val;
    public JsonLike() {
    }
    public JsonLike(String val) {
        this.val = val;
    }
    @CanIgnoreReturnValue
    public String value() {
        return this.val;
    }
    @Override
    public JsonLike deepCopy() {
        JsonLike copy = new JsonLike();
        copy.val = this.val;
        return copy;
    }
}
"#,
            ),
        ],
        &["-parameters"],
        None,
    );

    let orig_stdout = run_java_verified(&orig_cls, "p.Driver");

    // Deliberately OMIT `com/ext/CanIgnoreReturnValue.class` from the JAR to model Gson's
    // `JsonObject` / `JsonArray` with missing ErrorProne annotation on an unrelated method.
    let jar = jar_from_dir(
        &orig_cls,
        &[
            "p/VisTag.class",
            "p/InvisTag.class",
            "p/PhonemeExpr.class",
            "p/ThrowsBase.class",
            "p/ProtectedBase.class",
            "p/JsonBase.class",
            "p/PhonemeList.class",
            "p/ThrowsImpl.class",
            "p/ProtectedSub.class",
            "p/JsonLike.class",
        ],
    );
    let snap = open_snapshot(jar);

    let recomp_src = dir.path().join("recomp_src");
    let recomp_cls = dir.path().join("recomp_cls");
    copy_dir_recursive(&orig_cls, &recomp_cls);

    let mut recovered_sources: Vec<(&str, String)> = Vec::new();
    for (internal, rel_java, expected_bridges) in [
        ("p/PhonemeList", "p/PhonemeList.java", 1usize),
        ("p/ThrowsImpl", "p/ThrowsImpl.java", 2usize),
        ("p/ProtectedSub", "p/ProtectedSub.java", 1usize),
        ("p/JsonLike", "p/JsonLike.java", 1usize),
    ] {
        let mut budget = task_budget(&[]).unwrap();
        let report = recover_class_source(
            &snap,
            internal,
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{internal} unexpected execution status: {:?}",
            report.execution
        );
        assert_eq!(
            report.bridge_proofs.len(),
            expected_bridges,
            "{internal} bridge proofs: {:?}",
            report.bridge_proofs
        );
        for proof in &report.bridge_proofs {
            assert!(
                proof.admitted && proof.projected,
                "{internal} bridge must admit and project: {proof:?}\n{}",
                report.text
            );
        }
        // Remove compiled original for this recovered class so recompilation genuinely replaces it.
        fs::remove_file(recomp_cls.join(format!("{internal}.class"))).unwrap();
        recovered_sources.push((rel_java, report.text));
    }

    let source_refs: Vec<(&str, &str)> = recovered_sources
        .iter()
        .map(|(p, text)| (*p, text.as_str()))
        .collect();
    compile_java8_ex(
        &recomp_src,
        &recomp_cls,
        &source_refs,
        &["-parameters"],
        Some(&orig_cls),
    );
    let recomp_stdout = run_java_verified(&recomp_cls, "p.Driver");
    assert_eq!(
        recomp_stdout, orig_stdout,
        "recompiled recovered classes must match original behavior and reflected bridge metadata"
    );

    // Metamorphic variant: rename package, classes, methods, types, and shift CP/BCI offsets with
    // padding fields & methods.
    let meta_src = dir.path().join("meta_src");
    let meta_cls = dir.path().join("meta_cls");
    compile_java8_ex(
        &meta_src,
        &meta_cls,
        &[
            (
                "org/missing/ExtMarker.java",
                r#"package org.missing;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
@Retention(RetentionPolicy.CLASS)
public @interface ExtMarker {}
"#,
            ),
            (
                "m/AltDriver.java",
                r#"package m;
import java.io.IOException;
import java.util.Collection;
import java.util.Collections;
import java.util.Arrays;

interface AltSeq {
    Collection<Integer> items();
}

abstract class AltParent<V> {
    protected abstract V produce(int pad, Exception cause) throws IOException;
}

abstract class AltNode {
    public abstract AltNode duplicate();
}

public class AltDriver {
    public static void main(String[] args) throws Exception {
        AltSeq s = new AltSeqImpl(Arrays.asList(10, 20));
        AltParent<RuntimeException> ap = new AltChild();
        AltNode n = new AltLeaf(77);
        System.out.println(
            s.items() + "|" + ap.produce(1, new Exception("m")).getMessage()
            + "|" + ((AltLeaf) n.duplicate()).code()
            + "|bridges=" + countBridges(AltSeqImpl.class)
            + "," + countBridges(AltChild.class)
            + "," + countBridges(AltLeaf.class)
        );
    }
    private static int countBridges(Class<?> c) {
        int n = 0;
        for (java.lang.reflect.Method m : c.getDeclaredMethods()) {
            if (m.isBridge() && m.isSynthetic()) n++;
        }
        return n;
    }
}
"#,
            ),
            (
                "m/AltSeqImpl.java",
                r#"package m;
import java.util.ArrayList;
import java.util.List;
public final class AltSeqImpl implements AltSeq {
    private int pad0 = 1;
    private String pad1 = "shift";
    private final List<Integer> data;
    public AltSeqImpl(List<Integer> data) {
        this.data = new ArrayList<Integer>(data);
    }
    public int paddingHelper() { return this.pad0 + this.pad1.length(); }
    @Override
    public List<Integer> items() {
        return this.data;
    }
}
"#,
            ),
            (
                "m/AltChild.java",
                r#"package m;
public class AltChild extends AltParent<RuntimeException> {
    private int offsetPad = 3;
    public int padValue() { return this.offsetPad; }
    @Override
    protected RuntimeException produce(final int pad, final Exception cause) {
        String msg = cause.getMessage();
        return new RuntimeException(msg);
    }
}
"#,
            ),
            (
                "m/AltLeaf.java",
                r#"package m;
import org.missing.ExtMarker;
public final class AltLeaf extends AltNode {
    private int code;
    public AltLeaf() {}
    public AltLeaf(int code) { this.code = code; }
    @ExtMarker
    public int code() { return this.code; }
    @Override
    public AltLeaf duplicate() {
        AltLeaf copy = new AltLeaf();
        copy.code = this.code;
        return copy;
    }
}
"#,
            ),
        ],
        &["-parameters"],
        None,
    );
    let meta_orig_out = run_java_verified(&meta_cls, "m.AltDriver");
    let meta_jar = jar_from_dir(
        &meta_cls,
        &[
            "m/AltSeq.class",
            "m/AltParent.class",
            "m/AltNode.class",
            "m/AltSeqImpl.class",
            "m/AltChild.class",
            "m/AltLeaf.class",
        ],
    );
    let meta_snap = open_snapshot(meta_jar);
    let meta_recomp_src = dir.path().join("meta_recomp_src");
    let meta_recomp_cls = dir.path().join("meta_recomp_cls");
    copy_dir_recursive(&meta_cls, &meta_recomp_cls);
    let mut meta_recovered: Vec<(&str, String)> = Vec::new();
    for (internal, rel_java) in [
        ("m/AltSeqImpl", "m/AltSeqImpl.java"),
        ("m/AltChild", "m/AltChild.java"),
        ("m/AltLeaf", "m/AltLeaf.java"),
    ] {
        let mut budget = task_budget(&[]).unwrap();
        let report = recover_class_source(
            &meta_snap,
            internal,
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert_eq!(report.bridge_proofs.len(), 1, "{internal}");
        assert!(
            report.bridge_proofs[0].admitted && report.bridge_proofs[0].projected,
            "metamorphic {internal} must admit & project: {:?}",
            report.bridge_proofs[0]
        );
        fs::remove_file(meta_recomp_cls.join(format!("{internal}.class"))).unwrap();
        meta_recovered.push((rel_java, report.text));
    }
    let meta_refs: Vec<(&str, &str)> = meta_recovered
        .iter()
        .map(|(p, text)| (*p, text.as_str()))
        .collect();
    compile_java8_ex(
        &meta_recomp_src,
        &meta_recomp_cls,
        &meta_refs,
        &["-parameters"],
        Some(&meta_cls),
    );
    assert_eq!(
        run_java_verified(&meta_recomp_cls, "m.AltDriver"),
        meta_orig_out
    );
}

#[test]
fn visibility_bridge_direct_and_grandparent_roundtrip_with_cross_package_and_same_class_callers() {
    let dir = ScratchDir::new("s53-visibility-bridge-roundtrip");
    let orig_src = dir.path().join("orig_src");
    let orig_cls = dir.path().join("orig_cls");
    compile_java8_ex(
        &orig_src,
        &orig_cls,
        &[
            (
                "p/PkgBase.java",
                r#"package p;
import java.io.IOException;
class PkgBase {
    public String pub(int x) throws IOException {
        if (x < 0) {
            throw new IOException("neg");
        }
        return "base:" + x;
    }
    public int tag(final int n) {
        return n * 3 + 1;
    }
    @Deprecated
    public String legacy() {
        return "old";
    }
}
"#,
            ),
            (
                "p/PkgMid.java",
                r#"package p;
class PkgMid extends PkgBase {
    public int midOnly() { return 5; }
}
"#,
            ),
            (
                "p/PubSub.java",
                r#"package p;
import java.io.IOException;
public class PubSub extends PkgBase {
    public String selfCall(int x) throws IOException {
        return this.pub(x) + ":" + this.tag(x) + ":" + this.legacy();
    }
}
"#,
            ),
            (
                "p/PubGrandSub.java",
                r#"package p;
import java.io.IOException;
public class PubGrandSub extends PkgMid {
    public String selfCall(int x) throws IOException {
        return this.pub(x) + ":" + this.midOnly() + ":" + this.tag(x);
    }
}
"#,
            ),
            (
                "q/Caller.java",
                r#"package q;
import java.io.IOException;
import java.util.Arrays;
import p.PubGrandSub;
import p.PubSub;
public class Caller {
    public static void main(String[] args) throws Exception {
        PubSub sub = new PubSub();
        PubGrandSub grand = new PubGrandSub();
        StringBuilder sb = new StringBuilder();
        sb.append("sub.pub=").append(sub.pub(7)).append('\n');
        sb.append("sub.tag=").append(sub.tag(4)).append('\n');
        sb.append("sub.legacy=").append(sub.legacy()).append('\n');
        sb.append("sub.self=").append(sub.selfCall(2)).append('\n');
        sb.append("grand.pub=").append(grand.pub(9)).append('\n');
        sb.append("grand.mid=").append(grand.midOnly()).append('\n');
        sb.append("grand.self=").append(grand.selfCall(3)).append('\n');
        try {
            sub.pub(-1);
            sb.append("no-ex\n");
        } catch (IOException ex) {
            sb.append("ex=").append(ex.getMessage()).append('\n');
        }
        for (Class<?> cls : new Class<?>[] { PubSub.class, PubGrandSub.class }) {
            java.lang.reflect.Method[] ms = cls.getDeclaredMethods();
            String[] sigs = new String[ms.length];
            for (int i = 0; i < ms.length; i++) {
                java.lang.reflect.Method m = ms[i];
                sigs[i] = cls.getSimpleName() + ":" + m.getName()
                    + ":ret=" + m.getReturnType().getSimpleName()
                    + ":params=" + m.getParameterCount()
                    + ":bridge=" + m.isBridge()
                    + ":synth=" + m.isSynthetic()
                    + ":ex=" + m.getExceptionTypes().length;
            }
            Arrays.sort(sigs);
            for (String s : sigs) {
                sb.append(s).append('\n');
            }
        }
        System.out.print(sb.toString());
    }
}
"#,
            ),
        ],
        &["-parameters"],
        None,
    );

    let orig_stdout = run_java_verified(&orig_cls, "q.Caller");
    let jar = jar_from_dir(
        &orig_cls,
        &[
            "p/PkgBase.class",
            "p/PkgMid.class",
            "p/PubSub.class",
            "p/PubGrandSub.class",
            "q/Caller.class",
        ],
    );
    let snap = open_snapshot(jar);

    let recomp_src = dir.path().join("recomp_src");
    let recomp_cls = dir.path().join("recomp_cls");
    copy_dir_recursive(&orig_cls, &recomp_cls);

    let mut recovered: Vec<(&str, String)> = Vec::new();
    for (internal, rel_java, expected_bridges) in [
        ("p/PubSub", "p/PubSub.java", 3usize),
        ("p/PubGrandSub", "p/PubGrandSub.java", 4usize),
    ] {
        let mut budget = task_budget(&[]).unwrap();
        let report = recover_class_source(
            &snap,
            internal,
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{internal} unexpected execution status: {:?}",
            report.execution
        );
        assert_eq!(
            report.bridge_proofs.len(),
            expected_bridges,
            "{internal} bridge proofs: {:?}",
            report.bridge_proofs
        );
        for proof in &report.bridge_proofs {
            assert!(
                proof.admitted && proof.projected,
                "{internal} visibility bridge must admit & project: {proof:?}\n{}",
                report.text
            );
        }
        let body = non_comment_text(&report.text);
        assert!(
            !body.contains("public java.lang.String pub(")
                && !body.contains("public int tag(")
                && !body.contains("public java.lang.String legacy("),
            "{internal} must hide all proved visibility bridges:\n{}",
            report.text
        );
        fs::remove_file(recomp_cls.join(format!("{internal}.class"))).unwrap();
        recovered.push((rel_java, report.text));
    }

    // Recompile recovered PubSub.java, PubGrandSub.java, AND cross-package q/Caller.java!
    let caller_source = fs::read_to_string(orig_src.join("q/Caller.java")).unwrap();
    fs::remove_file(recomp_cls.join("q/Caller.class")).unwrap();
    let mut to_compile: Vec<(&str, &str)> = recovered
        .iter()
        .map(|(p, text)| (*p, text.as_str()))
        .collect();
    to_compile.push(("q/Caller.java", &caller_source));
    compile_java8_ex(
        &recomp_src,
        &recomp_cls,
        &to_compile,
        &["-parameters"],
        Some(&recomp_cls),
    );
    let recomp_stdout = run_java_verified(&recomp_cls, "q.Caller");
    assert_eq!(
        recomp_stdout, orig_stdout,
        "recompiled visibility bridge classes + cross-package caller must match original"
    );

    // Metamorphic variant: renamed packages/classes/methods + wide (long, String) parameter slots.
    let meta_src = dir.path().join("meta_src");
    let meta_cls = dir.path().join("meta_cls");
    compile_java8_ex(
        &meta_src,
        &meta_cls,
        &[
            (
                "r/HiddenRoot.java",
                r#"package r;
class HiddenRoot {
    public String compute(long a, String b) { return b + ":" + (a + 10L); }
}
"#,
            ),
            (
                "r/HiddenLayer.java",
                r#"package r;
class HiddenLayer extends HiddenRoot {}
"#,
            ),
            (
                "r/ExposedLeaf.java",
                r#"package r;
public class ExposedLeaf extends HiddenLayer {
    private long seed = 5L;
    public String invokeSelf(String k) { return this.compute(this.seed, k); }
}
"#,
            ),
            (
                "s/RemoteDriver.java",
                r#"package s;
import r.ExposedLeaf;
public class RemoteDriver {
    public static void main(String[] args) {
        ExposedLeaf leaf = new ExposedLeaf();
        System.out.println(leaf.compute(100L, "ok") + "|" + leaf.invokeSelf("self"));
    }
}
"#,
            ),
        ],
        &[],
        None,
    );
    let meta_orig = run_java_verified(&meta_cls, "s.RemoteDriver");
    let meta_jar = jar_from_dir(
        &meta_cls,
        &[
            "r/HiddenRoot.class",
            "r/HiddenLayer.class",
            "r/ExposedLeaf.class",
            "s/RemoteDriver.class",
        ],
    );
    let meta_snap = open_snapshot(meta_jar);
    let mut budget = task_budget(&[]).unwrap();
    let meta_report = recover_class_source(
        &meta_snap,
        "r/ExposedLeaf",
        EnvironmentPolicy::PlainJar,
        &RecoveryEvidenceRequest::essential(),
        &mut budget,
    );
    assert_eq!(meta_report.bridge_proofs.len(), 1);
    assert!(meta_report.bridge_proofs[0].admitted && meta_report.bridge_proofs[0].projected);
    let meta_recomp_src = dir.path().join("meta_recomp_src");
    let meta_recomp_cls = dir.path().join("meta_recomp_cls");
    copy_dir_recursive(&meta_cls, &meta_recomp_cls);
    fs::remove_file(meta_recomp_cls.join("r/ExposedLeaf.class")).unwrap();
    compile_java8_ex(
        &meta_recomp_src,
        &meta_recomp_cls,
        &[("r/ExposedLeaf.java", &meta_report.text)],
        &[],
        Some(&meta_recomp_cls),
    );
    assert_eq!(
        run_java_verified(&meta_recomp_cls, "s.RemoteDriver"),
        meta_orig
    );
}

#[test]
fn bridge_metadata_and_visibility_counterexamples_refuse_admission() {
    let dir = ScratchDir::new("s53-bridge-counterexamples");
    let src = dir.path().join("src");
    let cls = dir.path().join("cls");
    compile_java8_ex(
        &src,
        &cls,
        &[
            (
                "p/NegBases.java",
                r#"package p;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;

@Retention(RetentionPolicy.RUNTIME)
@interface MarkerTag {}

interface CovApi<T> {
    T get(T input);
}

abstract class ProtParent<T> {
    protected abstract T get();
}

class VisBase {
    public String pub() { return "base"; }
}
class VisMid extends VisBase {
    @Override
    public String pub() { return "mid"; }
}

class VisObjBase {
    public Object pub() { return "obj"; }
}
"#,
            ),
            (
                "p/CovImpl.java",
                r#"package p;
public class CovImpl implements CovApi<String> {
    @Override
    public String get(String input) { return input; }
}
"#,
            ),
            (
                "p/ProtChild.java",
                r#"package p;
public class ProtChild extends ProtParent<String> {
    @Override
    protected String get() { return "p"; }
}
"#,
            ),
            (
                "p/VisSub.java",
                r#"package p;
public class VisSub extends VisBase {}
"#,
            ),
            (
                "p/VisGrand.java",
                r#"package p;
public class VisGrand extends VisMid {}
"#,
            ),
            (
                "p/PublicParent.java",
                r#"package p;
public class PublicParent {
    public String pub() { return "pub"; }
}
"#,
            ),
            (
                "p/SubOfPublicParent.java",
                r#"package p;
public class SubOfPublicParent extends PublicParent {
    @Override
    public String pub() { return super.pub(); }
}
"#,
            ),
            (
                "p/VisSideEffect.java",
                r#"package p;
public class VisSideEffect extends VisBase {
    public static int hits;
    @Override
    public String pub() {
        hits++;
        return super.pub();
    }
}
"#,
            ),
            (
                "p/VisExtraCast.java",
                r#"package p;
public class VisExtraCast extends VisObjBase {
    @Override
    public Object pub() {
        return (String) super.pub();
    }
}
"#,
            ),
            (
                "q/CrossSub.java",
                r#"package q;
import p.PublicParent;
public class CrossSub extends PublicParent {
    @Override
    public String pub() {
        return super.pub();
    }
}
"#,
            ),
        ],
        &["-parameters"],
        None,
    );

    let cov_api = fs::read(cls.join("p/CovApi.class")).unwrap();
    let cov_impl = fs::read(cls.join("p/CovImpl.class")).unwrap();
    let marker_tag = fs::read(cls.join("p/MarkerTag.class")).unwrap();
    let prot_parent = fs::read(cls.join("p/ProtParent.class")).unwrap();
    let prot_child = fs::read(cls.join("p/ProtChild.class")).unwrap();
    let vis_base = fs::read(cls.join("p/VisBase.class")).unwrap();
    let vis_mid = fs::read(cls.join("p/VisMid.class")).unwrap();
    let vis_sub = fs::read(cls.join("p/VisSub.class")).unwrap();
    let vis_grand = fs::read(cls.join("p/VisGrand.class")).unwrap();
    let pub_parent = fs::read(cls.join("p/PublicParent.class")).unwrap();
    let sub_of_pub = fs::read(cls.join("p/SubOfPublicParent.class")).unwrap();
    let vis_side = fs::read(cls.join("p/VisSideEffect.class")).unwrap();
    let vis_obj_base = fs::read(cls.join("p/VisObjBase.class")).unwrap();
    let vis_extra_cast = fs::read(cls.join("p/VisExtraCast.class")).unwrap();
    let cross_sub = fs::read(cls.join("q/CrossSub.class")).unwrap();

    let assert_refused = |label: &str,
                          entries: &[(&[u8], &[u8])],
                          class_name: &str,
                          policy: EnvironmentPolicy,
                          expected_sig: &str| {
        let snap = open_snapshot(store_jar(entries));
        let mut budget = task_budget(&[]).unwrap();
        let report = recover_class_source(
            &snap,
            class_name,
            policy,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "{label}: expected Complete, got {:?}",
            report.execution
        );
        assert_eq!(
            report.bridge_proofs.len(),
            1,
            "{label}: expected 1 bridge proof, got {:?}",
            report.bridge_proofs
        );
        assert!(
            !report.bridge_proofs[0].admitted && !report.bridge_proofs[0].projected,
            "{label}: counterexample MUST refuse admission: {:?}",
            report.bridge_proofs[0]
        );
        assert!(
            non_comment_text(&report.text).contains(expected_sig),
            "{label}: refused bridge must remain declared ({expected_sig}):\n{}",
            report.text
        );
    };

    // 1. Bridge-only SQLException (neither parent contract nor target declares SQLException).
    let bridge_only_sql = append_exceptions_attr(
        &cov_impl,
        b"get",
        b"(Ljava/lang/Object;)Ljava/lang/Object;",
        b"java/sql/SQLException",
    );
    assert_refused(
        "bridge-only SQLException",
        &[
            (b"p/CovApi.class", &cov_api),
            (b"p/CovImpl.class", &bridge_only_sql),
        ],
        "p/CovImpl",
        EnvironmentPolicy::PlainJar,
        "Object get(",
    );

    // 2. Bridge-only annotation refused, while identical annotation on BOTH bridge and target admits.
    let bridge_only_anno = append_marker_runtime_visible_annotation(
        &cov_impl,
        b"get",
        b"(Ljava/lang/Object;)Ljava/lang/Object;",
        b"Lp/MarkerTag;",
    );
    assert_refused(
        "bridge-only annotation",
        &[
            (b"p/CovApi.class", &cov_api),
            (b"p/MarkerTag.class", &marker_tag),
            (b"p/CovImpl.class", &bridge_only_anno),
        ],
        "p/CovImpl",
        EnvironmentPolicy::PlainJar,
        "Object get(",
    );
    let both_matching_anno = append_marker_runtime_visible_annotation(
        &bridge_only_anno,
        b"get",
        b"(Ljava/lang/String;)Ljava/lang/String;",
        b"Lp/MarkerTag;",
    );
    {
        let snap = open_snapshot(store_jar(&[
            (b"p/CovApi.class", &cov_api),
            (b"p/MarkerTag.class", &marker_tag),
            (b"p/CovImpl.class", &both_matching_anno),
        ]));
        let mut budget = task_budget(&[]).unwrap();
        let report = recover_class_source(
            &snap,
            "p/CovImpl",
            EnvironmentPolicy::PlainJar,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert_eq!(report.bridge_proofs.len(), 1);
        assert!(
            report.bridge_proofs[0].admitted && report.bridge_proofs[0].projected,
            "matching annotation on bridge & target must admit and project: {:?}",
            report.bridge_proofs[0]
        );
    }

    // 3. Bridge-only Deprecated.
    let bridge_only_dep = append_method_attr_raw(
        &cov_impl,
        b"get",
        b"(Ljava/lang/Object;)Ljava/lang/Object;",
        b"Deprecated",
        &[],
        0,
        &[],
    );
    assert_refused(
        "bridge-only Deprecated",
        &[
            (b"p/CovApi.class", &cov_api),
            (b"p/CovImpl.class", &bridge_only_dep),
        ],
        "p/CovImpl",
        EnvironmentPolicy::PlainJar,
        "Object get(",
    );

    // 4. Unknown custom attribute on target AND on bridge.
    let target_unknown = append_method_attr_raw(
        &cov_impl,
        b"get",
        b"(Ljava/lang/String;)Ljava/lang/String;",
        b"UnknownTargetAttr",
        &[],
        0,
        &[],
    );
    assert_refused(
        "unknown custom attribute on target",
        &[
            (b"p/CovApi.class", &cov_api),
            (b"p/CovImpl.class", &target_unknown),
        ],
        "p/CovImpl",
        EnvironmentPolicy::PlainJar,
        "Object get(",
    );
    let bridge_unknown = append_method_attr_raw(
        &cov_impl,
        b"get",
        b"(Ljava/lang/Object;)Ljava/lang/Object;",
        b"UnknownBridgeAttr",
        &[],
        0,
        &[],
    );
    assert_refused(
        "unknown custom attribute on bridge",
        &[
            (b"p/CovApi.class", &cov_api),
            (b"p/CovImpl.class", &bridge_unknown),
        ],
        "p/CovImpl",
        EnvironmentPolicy::PlainJar,
        "Object get(",
    );

    // 5. ACC_FINAL bridge (0x1051).
    let final_bridge = patch_method_flags_exact(
        &cov_impl,
        b"get",
        b"(Ljava/lang/Object;)Ljava/lang/Object;",
        0x1051,
    );
    assert_refused(
        "ACC_FINAL bridge",
        &[
            (b"p/CovApi.class", &cov_api),
            (b"p/CovImpl.class", &final_bridge),
        ],
        "p/CovImpl",
        EnvironmentPolicy::PlainJar,
        "Object get(",
    );

    // 6. public bridge (0x1041) over protected target (0x0004).
    let widened_bridge =
        patch_method_flags_exact(&prot_child, b"get", b"()Ljava/lang/Object;", 0x1041);
    assert_refused(
        "public bridge over protected target",
        &[
            (b"p/ProtParent.class", &prot_parent),
            (b"p/ProtChild.class", &widened_bridge),
        ],
        "p/ProtChild",
        EnvironmentPolicy::PlainJar,
        "Object get()",
    );

    // 7. Bridge-only ACC_FINAL in MethodParameters (0x1010) when target param is non-final.
    let mut bad_mp = cov_impl.clone();
    {
        let layout = parse_class_layout(&bad_mp);
        let bridge_m = layout
            .methods
            .iter()
            .find(|m| m.descriptor.as_slice() == b"(Ljava/lang/Object;)Ljava/lang/Object;")
            .expect("bridge method");
        let (_, mp_offset, mp_len) = bridge_m
            .attrs
            .iter()
            .find(|(name, _, _)| name.as_slice() == b"MethodParameters")
            .expect("javac -parameters emits MethodParameters on bridge");
        assert_eq!(*mp_len, 5);
        // Set param 0 flags from 0x1000 to 0x1010 (ACC_FINAL | ACC_SYNTHETIC).
        bad_mp[mp_offset + 3..mp_offset + 5].copy_from_slice(&0x1010u16.to_be_bytes());
    }
    assert_refused(
        "bridge-only final in MethodParameters",
        &[(b"p/CovApi.class", &cov_api), (b"p/CovImpl.class", &bad_mp)],
        "p/CovImpl",
        EnvironmentPolicy::PlainJar,
        "Object get(",
    );

    // 8. Grandparent-skipping invokespecial p/VisBase.pub() on p/VisGrand (whose direct super is p/VisMid).
    let grandparent_skip = retarget_methodref_owner(
        &vis_grand,
        b"pub",
        b"()Ljava/lang/String;",
        b"p/VisMid",
        b"p/VisBase",
    );
    assert_refused(
        "grandparent-skipping invokespecial",
        &[
            (b"p/VisBase.class", &vis_base),
            (b"p/VisMid.class", &vis_mid),
            (b"p/VisGrand.class", &grandparent_skip),
        ],
        "p/VisGrand",
        EnvironmentPolicy::PlainJar,
        "String pub()",
    );

    // 9. protected superclass method in visibility bridge.
    let prot_vis_base =
        patch_method_flags_exact(&vis_base, b"pub", b"()Ljava/lang/String;", 0x0004);
    assert_refused(
        "protected superclass method",
        &[
            (b"p/VisBase.class", &prot_vis_base),
            (b"p/VisSub.class", &vis_sub),
        ],
        "p/VisSub",
        EnvironmentPolicy::PlainJar,
        "String pub()",
    );

    // 10. package-private superclass method in visibility bridge.
    let pkg_vis_base = patch_method_flags_exact(&vis_base, b"pub", b"()Ljava/lang/String;", 0x0000);
    assert_refused(
        "package-private superclass method",
        &[
            (b"p/VisBase.class", &pkg_vis_base),
            (b"p/VisSub.class", &vis_sub),
        ],
        "p/VisSub",
        EnvironmentPolicy::PlainJar,
        "String pub()",
    );

    // 11. final superclass method in visibility bridge.
    let final_vis_base =
        patch_method_flags_exact(&vis_base, b"pub", b"()Ljava/lang/String;", 0x0011);
    assert_refused(
        "final superclass method",
        &[
            (b"p/VisBase.class", &final_vis_base),
            (b"p/VisSub.class", &vis_sub),
        ],
        "p/VisSub",
        EnvironmentPolicy::PlainJar,
        "String pub()",
    );

    // 12a. Cross-package non-public superclass in visibility bridge.
    let non_public_parent = patch_class_flags(&pub_parent, 0x0020);
    let cross_sub_bridge =
        patch_method_flags_exact(&cross_sub, b"pub", b"()Ljava/lang/String;", 0x1041);
    assert_refused(
        "cross-package superclass",
        &[
            (b"p/PublicParent.class", &non_public_parent),
            (b"q/CrossSub.class", &cross_sub_bridge),
        ],
        "q/CrossSub",
        EnvironmentPolicy::PlainJar,
        "String pub()",
    );

    // 12b. Same-package PUBLIC superclass in visibility bridge.
    let sub_of_pub_bridge =
        patch_method_flags_exact(&sub_of_pub, b"pub", b"()Ljava/lang/String;", 0x1041);
    assert_refused(
        "same-package public superclass",
        &[
            (b"p/PublicParent.class", &pub_parent),
            (b"p/SubOfPublicParent.class", &sub_of_pub_bridge),
        ],
        "p/SubOfPublicParent",
        EnvironmentPolicy::PlainJar,
        "String pub()",
    );

    // 13. Extra side-effect in visibility bridge.
    let side_effect_bridge =
        patch_method_flags_exact(&vis_side, b"pub", b"()Ljava/lang/String;", 0x1041);
    assert_refused(
        "extra side-effect in visibility bridge",
        &[
            (b"p/VisBase.class", &vis_base),
            (b"p/VisSideEffect.class", &side_effect_bridge),
        ],
        "p/VisSideEffect",
        EnvironmentPolicy::PlainJar,
        "String pub()",
    );

    // 14. Extra checkcast in visibility bridge.
    let extra_cast_bridge =
        patch_method_flags_exact(&vis_extra_cast, b"pub", b"()Ljava/lang/Object;", 0x1041);
    assert_refused(
        "extra cast in visibility bridge",
        &[
            (b"p/VisObjBase.class", &vis_obj_base),
            (b"p/VisExtraCast.class", &extra_cast_bridge),
        ],
        "p/VisExtraCast",
        EnvironmentPolicy::PlainJar,
        "Object pub()",
    );

    // 15. SingleClass policy refuses visibility bridge admission.
    {
        let snap = open_snapshot(vis_sub.clone());
        let mut budget = task_budget(&[]).unwrap();
        let report = recover_class_source(
            &snap,
            "p/VisSub",
            EnvironmentPolicy::SingleClass,
            &RecoveryEvidenceRequest::essential(),
            &mut budget,
        );
        assert!(
            matches!(report.execution, ExecutionReport::Complete { .. }),
            "SingleClass visibility bridge: expected Complete, got {:?}",
            report.execution
        );
        assert_eq!(report.bridge_proofs.len(), 1);
        assert!(
            !report.bridge_proofs[0].admitted && !report.bridge_proofs[0].projected,
            "SingleClass policy MUST refuse visibility bridge: {:?}",
            report.bridge_proofs[0]
        );
        assert!(
            non_comment_text(&report.text).contains("String pub()"),
            "SingleClass refused visibility bridge must remain declared:\n{}",
            report.text
        );
    }
}
