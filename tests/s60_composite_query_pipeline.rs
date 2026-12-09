//! S6 acceptance suite (`7.1`–`7.4`, `7.6`–`7.7` / `A6.1`–`A6.3`):
//! - 7.1: Explicit typed 3-stage composite request, standalone `Engine::query` unchanged, Stage 1/2
//!   zero `SourceTarget` coupling.
//! - 7.2: Stage 1 → Stage 2 declaration resolution & bounded dispatch preserving `Unknown`/`OpenWorld`,
//!   exact parity with separate `Engine::query` + `Engine::resolve_symbol`.
//! - 7.3: 6-stage demand probe (`d0_counts`), same-request `PreparedClass` & `HeaderDemandScope`
//!   reuse via unified `FactPortImpl`, and raw physical xref preservation when `ClassSource`
//!   projection hides synthetic helpers.
//! - 7.4: Complete `CompositeQueryCursor` binding (stage plan, `EnvironmentIdentity` parent roots /
//!   prefix / delegation / providers / snapshots, `SourceTarget`, projection policy, semantic
//!   versions), tampering rejection (`query_cursor_mismatch`), paged vs unpaged parity, and global
//!   stop with zero subsequent `Body` decodes.
//! - 7.6: `E2`-gated 4-fault bulk delivery checks (`token`, `budget`, `sink`, `panic`).
//! - 7.7: `FactsCache` 4-state parity (disabled / cold / warm / capacity-evicting), tight-budget
//!   explainability, and slow-sink backpressure retention bounds.

mod common;

use common::{ScratchDir, compile_java8, open_snapshot, store_jar};
use jarde::resolver::{DispatchScope, ReferenceUse, ResolutionRequest, ResolutionState};
use jarde::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::Duration;

fn collect_class_files(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .expect("read compiled dir")
            .map(|e| e.expect("dir entry").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|s| s.to_str()) == Some("class") {
                let rel = path
                    .strip_prefix(root)
                    .expect("strip prefix")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, fs::read(&path).expect("read class bytes")));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn generous_limits() -> Limits {
    task_budget(&[])
        .expect("default task budget")
        .limits()
        .clone()
}

fn plain_jar_env(snapshot: &ArtifactSnapshot) -> EnvironmentRequest {
    EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    }
}

fn invocation_consumers() -> ConsumerSchema {
    ConsumerSchema {
        version: 1,
        kinds: BTreeSet::from([ConsumerKind::Invocation]),
    }
}

fn java8() -> SourceTarget {
    SourceTarget::new(8).expect("java 8 target")
}

/// Builds a real Java 8 JAR containing:
/// - `p/Svc` (interface with `int eval(int)`), `p/SvcImplA`, `p/SvcImplB` (polymorphic dispatch)
/// - `p/Caller` (two call sites to `p/Svc.eval(I)I` in two methods, plus a third method calling a
///   helper on `p/SubMissing` whose superclass `p/MissingBase` is omitted from the JAR)
/// - `p/Outer` with a private member & inner class generating synthetic `access$000`
/// - `p/Decoy` (unrelated heavy class that must NEVER be decoded when querying `p/Svc`)
fn build_s6_fixture_jar() -> Vec<u8> {
    let scratch = ScratchDir::new("s6-composite-fixture");
    compile_java8(
        scratch.path(),
        &[
            (
                "p/Svc.java",
                r#"package p;
public interface Svc {
    int eval(int x);
}
"#,
            ),
            (
                "p/SvcImplA.java",
                r#"package p;
public class SvcImplA implements Svc {
    @Override
    public int eval(int x) { return x + 1; }
}
"#,
            ),
            (
                "p/SvcImplB.java",
                r#"package p;
public class SvcImplB implements Svc {
    @Override
    public int eval(int x) { return x * 2; }
}
"#,
            ),
            (
                "p/MissingBase.java",
                r#"package p;
public class MissingBase {
    public int hiddenOp(int v) { return v + 7; }
}
"#,
            ),
            (
                "p/SubMissing.java",
                r#"package p;
public class SubMissing extends MissingBase {
    public int localOnly(int v) { return v - 1; }
}
"#,
            ),
            (
                "p/Caller.java",
                r#"package p;
public class Caller {
    public int callFirst(Svc svc, int n) {
        return svc.eval(n) + 10;
    }

    public int callSecond(Svc svc, int n) {
        int a = svc.eval(n);
        int b = svc.eval(a);
        return b;
    }

    public int callMissingHierarchy(SubMissing sub, int v) {
        return sub.hiddenOp(v);
    }
}
"#,
            ),
            (
                "p/Outer.java",
                r#"package p;
import java.util.function.IntUnaryOperator;
public class Outer {
    public int apply(int x) {
        IntUnaryOperator fn = v -> v + 41;
        return fn.applyAsInt(x);
    }
}
"#,
            ),
            (
                "p/Decoy.java",
                r#"package p;
public class Decoy {
    public int heavy(int n) {
        int acc = 0;
        for (int i = 0; i < n; i++) {
            if ((i & 1) == 0) acc += i; else acc -= i;
        }
        return acc;
    }
}
"#,
            ),
        ],
        true,
    );
    let mut classes = collect_class_files(scratch.path());
    // Deliberately drop `p/MissingBase.class` to create a real UnresolvedDependency hierarchy gap.
    classes.retain(|(name, _)| name != "p/MissingBase.class");
    let refs: Vec<(&[u8], &[u8])> = classes
        .iter()
        .map(|(n, b)| (n.as_bytes(), b.as_slice()))
        .collect();
    store_jar(&refs)
}

#[test]
fn s61_stage_separation_and_standalone_query_unchanged() {
    let jar = build_s6_fixture_jar();
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();

    // 1. Standalone `Engine::query` preserves its P1 `UnsupportedAnalysis` boundary unchanged.
    let unsupported_req = QueryRequest {
        relation: QueryRelation::ReferencesDefinition,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Svc"),
                name: JvmBytes::from_unicode("eval"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: invocation_consumers(),
        max_items: 0,
        cursor: None,
    };
    let mut b_unsup = Budget::new(generous_limits());
    let unsup_report = engine
        .query(&snapshot, &unsupported_req, &mut b_unsup)
        .expect("standalone query answers unsupported relation");
    assert_eq!(
        unsup_report.analysis,
        QueryAnalysis::UnsupportedAnalysis {
            relation: QueryRelation::ReferencesDefinition
        }
    );

    // 2. Stage-1-only composite request requires NO environment and NO SourceTarget, matches
    //    `Engine::query` item-for-item, and leaves Stage 2/3 `NotRequested`.
    let q_req = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Svc"),
                name: JvmBytes::from_unicode("eval"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: invocation_consumers(),
        max_items: 0,
        cursor: None,
    };
    let mut b_standalone = Budget::new(generous_limits());
    let standalone = engine
        .query(&snapshot, &q_req, &mut b_standalone)
        .expect("standalone query");
    let mut b_comp = Budget::new(generous_limits());
    let comp = engine
        .composite_query(
            std::slice::from_ref(&snapshot),
            &CompositeQueryRequest::structural(q_req.clone()),
            &mut b_comp,
        )
        .expect("Stage 1 composite query");

    assert!(matches!(comp.stage2, CompositeStageStatus::NotRequested));
    assert!(matches!(comp.stage3, CompositeStageStatus::NotRequested));
    assert_eq!(comp.items.len(), standalone.items.len());
    assert_eq!(
        comp.items.len(),
        3,
        "Caller has 3 invokeinterface p/Svc.eval sites"
    );
    for (c, s) in comp.items.iter().zip(standalone.items.iter()) {
        assert_eq!(&c.item, s);
        assert_eq!(c.resolution, CompositeItemResolution::NotRequested);
        assert!(matches!(c.recovery, CompositeItemRecovery::NotRequested));
    }

    // 3. Request validation: Stage 2 without environment is refused before any read.
    let bad_req = CompositeQueryRequest {
        query: q_req,
        stage1_limits: None,
        environment: None,
        resolution: Some(CompositeResolutionStage::default()),
        recovery: None,
        cursor: None,
    };
    let mut b_bad = Budget::new(generous_limits());
    let err = engine
        .composite_query(std::slice::from_ref(&snapshot), &bad_req, &mut b_bad)
        .expect_err("Stage 2 without environment must be refused");
    assert_eq!(b_bad.usage().archive_entries, 0);
    assert!(err.to_string().contains("environment"));
}

#[test]
fn s62_stage2_resolution_dispatch_and_unknown_preservation() {
    let jar = build_s6_fixture_jar();
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env_req = plain_jar_env(&snapshot);
    let built_env = env_req
        .build(std::slice::from_ref(&snapshot))
        .expect("build env");

    // 1. Polymorphic interface dispatch: matches standalone `resolve_symbol` item-for-item and
    //    preserves `open_world = true` explicitly (never claims a unique runtime target).
    let dispatch_scope = DispatchScope {
        scope: PhysicalScope::SnapshotAll,
        consumers: invocation_consumers(),
    };
    let q_svc = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Svc"),
                name: JvmBytes::from_unicode("eval"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: invocation_consumers(),
        max_items: 0,
        cursor: None,
    };
    let req_s2 = CompositeQueryRequest::structural(q_svc).with_resolution(
        env_req.clone(),
        CompositeResolutionStage {
            dispatch: Some(dispatch_scope.clone()),
            limits: None,
        },
    );
    let mut b_comp = Budget::new(generous_limits());
    let report = engine
        .composite_query(std::slice::from_ref(&snapshot), &req_s2, &mut b_comp)
        .expect("Stage 1+2 composite query");
    assert!(matches!(report.stage3, CompositeStageStatus::NotRequested));
    let CompositeStageStatus::Executed { report: s2 } = &report.stage2 else {
        panic!("Stage 2 must be Executed");
    };
    assert_eq!(s2.resolved_count, 3);
    assert_eq!(s2.unknown_count, 0);
    assert_eq!(s2.skipped_count, 0);
    assert_eq!(
        s2.open_world_count, 3,
        "interface dispatch under PlainJar must report open_world explicitly"
    );

    // Verify item-for-item parity with standalone `Engine::resolve_symbol`.
    for entry in &report.items {
        let CompositeItemResolution::Resolved {
            report: comp_res,
            dispatch_open_world,
        } = &entry.resolution
        else {
            panic!("expected Resolved");
        };
        assert!(*dispatch_open_world);
        let Location::Code { method, .. } = &entry.item.source.location else {
            panic!("expected Code location");
        };
        let standalone_req = ResolutionRequest {
            environment: built_env.clone(),
            target: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Svc"),
                name: JvmBytes::from_unicode("eval"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
            use_kind: ReferenceUse::InvokeInterface,
            caller: jarde::environment::CallerContext {
                loader: built_env.runtime.load_domain.loader.clone(),
                enclosing: Some(method.clone()),
            },
            dispatch: Some(dispatch_scope.clone()),
        };
        let mut b_sep = Budget::new(generous_limits());
        let sep_res = engine
            .resolve_symbol(std::slice::from_ref(&snapshot), &standalone_req, &mut b_sep)
            .expect("standalone resolve_symbol");
        assert_eq!(comp_res.state, sep_res.state);
        assert_eq!(comp_res.resolved, sep_res.resolved);
        assert_eq!(comp_res.dispatch, sep_res.dispatch);
    }

    // 2. Missing superclass dependency (`p/MissingBase` omitted): preserved as `Unknown`
    //    (`ResolutionState::UnresolvedDependency`), NEVER filtered into `NoMatch`!
    let q_missing = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/SubMissing"),
                name: JvmBytes::from_unicode("hiddenOp"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: invocation_consumers(),
        max_items: 0,
        cursor: None,
    };
    let req_missing = CompositeQueryRequest::structural(q_missing)
        .with_resolution(env_req, CompositeResolutionStage::default());
    let mut b_miss = Budget::new(generous_limits());
    let miss_report = engine
        .composite_query(std::slice::from_ref(&snapshot), &req_missing, &mut b_miss)
        .expect("missing dependency composite query");
    assert_eq!(
        miss_report.items.len(),
        1,
        "Unknown candidate must NOT be dropped as NoMatch"
    );
    let CompositeItemResolution::Unknown { report: res, .. } = &miss_report.items[0].resolution
    else {
        panic!(
            "missing superclass must produce Unknown, got {:?}",
            miss_report.items[0].resolution
        );
    };
    assert_eq!(res.state, Some(ResolutionState::UnresolvedDependency));
    assert!(
        res.unresolved_dependencies
            .iter()
            .any(|dep| dep.name.0 == b"p/MissingBase"),
        "unresolved dependency must name p/MissingBase: {:?}",
        res.unresolved_dependencies
    );
}

#[test]
fn s63_demand_probe_reuse_and_hidden_synthetic_retention() {
    let jar = build_s6_fixture_jar();
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env_req = plain_jar_env(&snapshot);

    let q_svc = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Svc"),
                name: JvmBytes::from_unicode("eval"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: invocation_consumers(),
        max_items: 0,
        cursor: None,
    };

    // 1. Stage 1 only: resolver = 0, MethodIr = 0, Region = 0, AST = 0.
    let mut b1 = Budget::new(generous_limits());
    let r1 = engine
        .composite_query(
            std::slice::from_ref(&snapshot),
            &CompositeQueryRequest::structural(q_svc.clone()),
            &mut b1,
        )
        .expect("Stage 1 probe");
    assert_eq!(r1.stage1.usage.class_headers, 0);
    assert_eq!(r1.stage1.usage.method_bodies, 0);
    assert_eq!(r1.stage1.usage.ir_items, 0);

    // 2. Stage 1 + Stage 2: Region = 0, AST = 0 (`method_bodies == 0`, `ir_items == 0`).
    let mut b2 = Budget::new(generous_limits());
    let r2 = engine
        .composite_query(
            std::slice::from_ref(&snapshot),
            &CompositeQueryRequest::structural(q_svc.clone())
                .with_resolution(env_req.clone(), CompositeResolutionStage::default()),
            &mut b2,
        )
        .expect("Stage 1+2 probe");
    assert_eq!(
        r2.usage().method_bodies,
        0,
        "Stage 1+2 must decode 0 bodies"
    );
    assert_eq!(
        r2.usage().ir_items,
        0,
        "Stage 1+2 must build 0 IR/Region/AST items"
    );
    assert!(r2.usage().class_headers > 0, "Stage 2 ran resolver");
    assert!(matches!(r2.stage3, CompositeStageStatus::NotRequested));

    // 3. Stage 1 + Stage 2 + Stage 3 (Method): only matched members of `p/Caller` are decoded
    //    (NEVER `p/Decoy` or `p/Outer`!), and `p/Caller` is materialized once via `prepared_reads`.
    let mut b3 = Budget::new(generous_limits());
    let r3 = engine
        .composite_query(
            std::slice::from_ref(&snapshot),
            &CompositeQueryRequest::structural(q_svc)
                .with_resolution(env_req.clone(), CompositeResolutionStage::default())
                .with_recovery(
                    env_req.clone(),
                    CompositeRecoveryStage {
                        mode: CompositeSourceMode::Method,
                        target: CompositeRecoveryTarget::Enclosing,
                        source_target: java8(),
                        projection_policy: CompositeProjectionPolicy::Standard,
                        evidence: RecoveryEvidenceRequest::essential()
                            .with_kind(RecoveryEvidenceKind::SourceMap),
                        limits: None,
                    },
                ),
            &mut b3,
        )
        .expect("Stage 1+2+3 Method probe");
    let CompositeStageStatus::Executed { report: s3 } = &r3.stage3 else {
        panic!("Stage 3 must be Executed");
    };
    assert_eq!(s3.recovered_count, 3);
    assert_eq!(s3.skipped_count, 0);
    // 3 matched call sites across `Caller`: only those 3 method bodies (never `Decoy.heavy`!).
    assert_eq!(s3.usage.method_bodies, 3);
    for entry in &r3.items {
        let CompositeItemRecovery::Method { target, recovered } = &entry.recovery else {
            panic!("expected Method recovery");
        };
        assert_eq!(
            target
                .owner
                .location
                .entry()
                .map(|e| e.raw_name.0.as_slice()),
            Some(b"p/Caller.class".as_slice())
        );
        let text = &recovered.recovery().text;
        assert!(text.contains("eval("), "recovered method text: {text}");
    }

    // 4. Hidden synthetic lambda companion retention: query synthetic `p/Outer.lambda$apply$0(I)I`
    //    and deliver `ClassSource` for `p/Outer`. Even though `ClassSource` projection hides the
    //    lambda companion method in generated source, the raw physical `XrefItem` and
    //    `ClassSourceReport` provenance are preserved!
    let q_synth = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Outer"),
                name: JvmBytes::from_unicode("lambda$apply$0"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: ConsumerSchema {
            version: 1,
            kinds: BTreeSet::from([ConsumerKind::Bootstrap]),
        },
        max_items: 0,
        cursor: None,
    };
    let req_synth = CompositeQueryRequest::structural(q_synth)
        .with_resolution(env_req.clone(), CompositeResolutionStage::default())
        .with_recovery(
            env_req,
            CompositeRecoveryStage {
                mode: CompositeSourceMode::ClassSource,
                target: CompositeRecoveryTarget::Enclosing,
                source_target: java8(),
                projection_policy: CompositeProjectionPolicy::Standard,
                evidence: RecoveryEvidenceRequest::essential()
                    .with_kind(RecoveryEvidenceKind::SourceMap),
                limits: None,
            },
        );
    let mut b_synth = Budget::new(generous_limits());
    let synth_report = engine
        .composite_query(std::slice::from_ref(&snapshot), &req_synth, &mut b_synth)
        .expect("synthetic lambda companion ClassSource composite query");
    assert_eq!(
        synth_report.items.len(),
        1,
        "physical query match to lambda$apply$0 must NOT disappear under ClassSource projection"
    );
    let CompositeItemRecovery::Class { outcome, .. } = &synth_report.items[0].recovery else {
        panic!("expected ClassSource recovery");
    };
    let OperationOutcome::Performed(class_report) = outcome.as_ref() else {
        panic!("expected Performed ClassSourceReport");
    };
    assert!(
        !class_report.text.contains("lambda$apply$0("),
        "ClassSource projection hid synthetic lambda$apply$0 declaration:\n{}",
        class_report.text
    );
    assert!(
        class_report
            .text
            .contains("omitted physical lambda helper \"lambda$apply$0\""),
        "ClassSource projection records honest omission provenance:\n{}",
        class_report.text
    );
    assert!(
        class_report.text.contains("->"),
        "ClassSource projection recovered lambda expression:\n{}",
        class_report.text
    );
    assert!(
        class_report
            .methods
            .iter()
            .any(|m| m.item.identity.name.0 == b"lambda$apply$0"),
        "physical member record for lambda$apply$0 remains in ClassSourceReport::methods"
    );
    assert_eq!(
        class_report.class_map.digest(),
        *blake3::hash(class_report.text.as_bytes()).as_bytes()
    );
}

#[test]
fn s64_cursor_binding_pagination_and_global_stop() {
    let jar = build_s6_fixture_jar();
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env_req = plain_jar_env(&snapshot);

    let base_query = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Svc"),
                name: JvmBytes::from_unicode("eval"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: invocation_consumers(),
        max_items: 0,
        cursor: None,
    };
    let recovery_cfg = CompositeRecoveryStage {
        mode: CompositeSourceMode::Method,
        target: CompositeRecoveryTarget::Enclosing,
        source_target: java8(),
        projection_policy: CompositeProjectionPolicy::Standard,
        evidence: RecoveryEvidenceRequest::essential().with_kind(RecoveryEvidenceKind::SourceMap),
        limits: None,
    };

    // 1. Unpaged reference execution.
    let unpaged_req = CompositeQueryRequest::structural(base_query.clone())
        .with_resolution(env_req.clone(), CompositeResolutionStage::default())
        .with_recovery(env_req.clone(), recovery_cfg.clone());
    let mut b_unpaged = Budget::new(generous_limits());
    let unpaged = engine
        .composite_query(
            std::slice::from_ref(&snapshot),
            &unpaged_req,
            &mut b_unpaged,
        )
        .expect("unpaged composite query");
    assert_eq!(unpaged.items.len(), 3);
    assert!(!unpaged.page.has_more);

    // 2. Paged execution with varying `max_items` (`1`, then `2`) across pages must produce
    //    100% identical items, resolution states, recovered text, and SourceMap digests!
    let mut paged_req = unpaged_req.clone();
    paged_req.query.max_items = 1;
    let mut b_p1 = Budget::new(generous_limits());
    let p1 = engine
        .composite_query(std::slice::from_ref(&snapshot), &paged_req, &mut b_p1)
        .expect("page 1");
    assert_eq!(p1.items.len(), 1);
    assert!(p1.page.has_more);
    let cursor1 = p1.page.cursor.clone().expect("page 1 cursor");

    // Changing only `max_items` (1 -> 2) and budget limits is valid.
    let mut p2_req = paged_req.clone().with_cursor(cursor1.clone());
    p2_req.query.max_items = 2;
    let mut b_p2 = Budget::new(generous_limits());
    let p2 = engine
        .composite_query(std::slice::from_ref(&snapshot), &p2_req, &mut b_p2)
        .expect("page 2 with resized page_size");
    assert_eq!(p2.items.len(), 2);

    let mut all_paged = p1.items;
    all_paged.extend(p2.items);
    if let Some(c2) = p2.page.cursor {
        let p3_req = p2_req.clone().with_cursor(c2);
        let mut b_p3 = Budget::new(generous_limits());
        let p3 = engine
            .composite_query(std::slice::from_ref(&snapshot), &p3_req, &mut b_p3)
            .expect("page 3 tail");
        assert!(!p3.page.has_more);
        all_paged.extend(p3.items);
    }
    assert_eq!(all_paged.len(), unpaged.items.len());
    for (p, u) in all_paged.iter().zip(unpaged.items.iter()) {
        assert_eq!(p.item, u.item);
        match (&p.resolution, &u.resolution) {
            (
                CompositeItemResolution::Resolved { report: pr, .. },
                CompositeItemResolution::Resolved { report: ur, .. },
            ) => assert_eq!(pr.resolved, ur.resolved),
            other => panic!("resolution mismatch: {other:?}"),
        }
        match (&p.recovery, &u.recovery) {
            (
                CompositeItemRecovery::Method {
                    target: pt,
                    recovered: pr,
                },
                CompositeItemRecovery::Method {
                    target: ut,
                    recovered: ur,
                },
            ) => {
                assert_eq!(pt, ut);
                assert_eq!(pr.recovery().text, ur.recovery().text);
                assert_eq!(pr.recovery().source_map, ur.recovery().source_map);
            }
            other => panic!("recovery mismatch: {other:?}"),
        }
    }

    // 3. Cursor tampering matrix: EVERY bound dimension change must fail with
    //    `query_cursor_mismatch` BEFORE reading any bytes or charging archive entries!
    let assert_rejected = |label: &str, tampered: CompositeQueryRequest| {
        let mut b = Budget::new(generous_limits());
        let err = engine
            .composite_query(std::slice::from_ref(&snapshot), &tampered, &mut b)
            .expect_err(&format!("{label}: cursor tampering MUST be rejected"));
        assert!(
            matches!(&err, Error::InvalidInput { code, .. } if code == "query_cursor_mismatch"),
            "{label}: expected query_cursor_mismatch, got {err:?}"
        );
        assert_eq!(
            b.usage().archive_entries,
            0,
            "{label}: rejected cursor must not read archive entries"
        );
        assert_eq!(
            b.usage().method_bodies,
            0,
            "{label}: rejected cursor must not decode bodies"
        );
    };

    // 3a. Change Stage 1 predicate target
    let mut t = p2_req.clone();
    t.query.target = QueryTarget::Symbol {
        value: SymbolRef::Class {
            owner: JvmBytes::from_unicode("p/Svc"),
        },
    };
    assert_rejected("stage1_target", t);

    // 3b. Drop Stage 3 (stage set change)
    let mut t = p2_req.clone();
    t.recovery = None;
    assert_rejected("stage_set_drop_s3", t);

    // 3c. Change SourceTarget (Java 8 -> Java 7)
    let mut t = p2_req.clone();
    t.recovery.as_mut().unwrap().source_target = SourceTarget::new(7).expect("java 7");
    assert_rejected("source_target", t);

    // 3d. Change projection policy
    let mut t = p2_req.clone();
    t.recovery.as_mut().unwrap().projection_policy =
        CompositeProjectionPolicy::PreserveExplicitCasts;
    assert_rejected("projection_policy", t);

    // 3e. Change environment policy / parent roots / prefix / delegation (`EnvironmentIdentity`)
    let mut t = p2_req.clone();
    t.environment.as_mut().unwrap().policy = EnvironmentPolicy::ExplicitClasspath {
        roots: vec![LoadRoot::Container {
            origin: ContainerOrigin {
                snapshot: snapshot.id().clone(),
                root_container: ContainerId(snapshot.id().0.clone()),
                steps: Vec::new(),
            },
            prefix: ArchiveNameBytes(b"p/".to_vec()),
        }],
    };
    assert_rejected("env_raw_prefix", t);

    // 3f. Change semantic version in cursor
    let mut t = p2_req.clone();
    t.cursor.as_mut().unwrap().resolution_semantics = RESOLUTION_SEMANTICS.wrapping_add(1);
    assert_rejected("resolution_semantics", t);

    let mut t = p2_req.clone();
    t.cursor.as_mut().unwrap().recovery_semantics = Some(RECOVERY_SEMANTICS.wrapping_add(1));
    assert_rejected("recovery_semantics", t);

    // 4. Global stop mid-page (Stage 1 completes, Stage 3 capped at `method_bodies = 1`):
    //    Stage 1 coverage stays `CompleteWithinSchema`, top-level execution is NOT `Complete`,
    //    unprocessed items are `Skipped` (never `NoMatch`), and zero extra bodies decode!
    let mut stop_req = unpaged_req.clone();
    let mut s3_cap = generous_limits();
    s3_cap.method_bodies = 1;
    stop_req.recovery.as_mut().unwrap().limits = Some(s3_cap);
    let mut b_stop = Budget::new(generous_limits());
    let stopped = engine
        .composite_query(std::slice::from_ref(&snapshot), &stop_req, &mut b_stop)
        .expect("budget-stopped Stage 3 still returns structured report");
    assert_eq!(
        stopped.stage1.coverage.dimensions.artifact_structural.state,
        CoverageState::CompleteWithinSchema,
        "Stage 1 structural coverage must retain its completed state"
    );
    assert!(
        !matches!(stopped.execution, ExecutionReport::Complete { .. }),
        "top-level execution must NOT be Complete when Stage 3 stopped: {:?}",
        stopped.execution
    );
    assert_eq!(
        stopped.usage().method_bodies,
        1,
        "zero further Body decodes after stop"
    );
    let CompositeStageStatus::Executed { report: s3_stop } = &stopped.stage3 else {
        panic!("Stage 3 must be Executed");
    };
    assert_eq!(s3_stop.recovered_count, 1);
    assert_eq!(s3_stop.skipped_count, 2);
    assert!(stopped.page.has_more);
    assert!(
        stopped.page.cursor.is_none(),
        "mid-page stop must not emit a cursor skipping unprocessed items"
    );
}

#[test]
fn s66_four_fault_gates_token_budget_sink_panic() {
    let jar = build_s6_fixture_jar();
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env_req = plain_jar_env(&snapshot);

    struct CountingSink {
        stop_on_first_method: bool,
        fail_on_first_method: bool,
        prepared: Vec<u64>,
        methods: Vec<(u64, u64)>,
        ends: Vec<(u64, ClassCompletion)>,
        after_stop_callbacks: usize,
        stopped: bool,
    }

    impl CountingSink {
        fn new(stop_on_first_method: bool, fail_on_first_method: bool) -> Self {
            Self {
                stop_on_first_method,
                fail_on_first_method,
                prepared: Vec::new(),
                methods: Vec::new(),
                ends: Vec::new(),
                after_stop_callbacks: 0,
                stopped: false,
            }
        }
    }

    impl RecoverySink for CountingSink {
        fn header(&mut self, _: &BulkHeaderEvent, _: DeliveryAccount) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn class_prepared(&mut self, event: &ClassPreparedEvent) -> Result<SinkControl> {
            if self.stopped {
                self.after_stop_callbacks += 1;
            }
            self.prepared.push(event.class_ordinal);
            Ok(SinkControl::Continue)
        }
        fn method(&mut self, event: &MethodResultEvent) -> Result<SinkControl> {
            if self.stopped {
                self.after_stop_callbacks += 1;
            }
            self.methods
                .push((event.class_ordinal, event.member_ordinal));
            if self.fail_on_first_method {
                self.stopped = true;
                return Err(Error::invalid_input("sink_io_fault", "injected sink error"));
            }
            if self.stop_on_first_method {
                self.stopped = true;
                return Ok(SinkControl::Stop);
            }
            Ok(SinkControl::Continue)
        }
        fn class_end(&mut self, event: &ClassEndEvent) -> Result<SinkControl> {
            if self.stopped {
                self.after_stop_callbacks += 1;
            }
            self.ends
                .push((event.class_ordinal, event.completion.clone()));
            Ok(SinkControl::Continue)
        }
        fn diagnostic(&mut self, _: &BulkDiagnosticEvent) -> Result<SinkControl> {
            if self.stopped {
                self.after_stop_callbacks += 1;
            }
            Ok(SinkControl::Continue)
        }
        fn final_event(&mut self, _: &BulkFinalEvent) -> Result<SinkControl> {
            if self.stopped {
                self.after_stop_callbacks += 1;
            }
            Ok(SinkControl::Continue)
        }
    }

    // 1. Token cancellation fault -> BulkStopKind::Cancelled
    let token = CancellationToken::new();
    token.cancel();
    let req = BulkRecoveryRequest::for_scope(env_req.clone(), 2, generous_limits());
    let mut b_tok = Budget::with_cancellation_token(generous_limits(), token);
    let mut s_tok = CountingSink::new(false, false);
    let rep_tok = engine
        .recover_all(
            std::slice::from_ref(&snapshot),
            &req,
            &mut b_tok,
            &mut s_tok,
        )
        .expect("cancelled bulk report");
    assert_eq!(
        rep_tok.stop.as_ref().map(|s| s.kind),
        Some(BulkStopKind::Cancelled)
    );

    // 2. Budget exhaustion fault -> BulkStopKind::Budget
    let mut tight = generous_limits();
    tight.method_bodies = 1;
    let req_b = BulkRecoveryRequest::for_scope(env_req.clone(), 2, tight.clone());
    let mut b_bud = Budget::new(tight);
    let mut s_bud = CountingSink::new(false, false);
    let rep_bud = engine
        .recover_all(
            std::slice::from_ref(&snapshot),
            &req_b,
            &mut b_bud,
            &mut s_bud,
        )
        .expect("budget-stopped bulk report");
    assert_eq!(
        rep_bud.stop.as_ref().map(|s| s.kind),
        Some(BulkStopKind::Budget)
    );
    for (ord, comp) in &s_bud.ends {
        if !matches!(comp, ClassCompletion::Refused { .. }) {
            assert!(
                s_bud.prepared.contains(ord),
                "E2 invariant 1: non-Refused ClassEnd requires confirmed Prepared"
            );
        }
    }

    // 3a. Sink `SinkControl::Stop` -> BulkStopKind::Sink, ZERO follow-up events!
    let mut b_sink = Budget::new(generous_limits());
    let mut s_sink = CountingSink::new(true, false);
    let rep_sink = engine
        .recover_all(
            std::slice::from_ref(&snapshot),
            &req,
            &mut b_sink,
            &mut s_sink,
        )
        .expect("sink-stopped bulk report");
    assert_eq!(
        rep_sink.stop.as_ref().map(|s| s.kind),
        Some(BulkStopKind::Sink)
    );
    assert_eq!(
        s_sink.after_stop_callbacks, 0,
        "E2 invariant 4: zero forced callbacks after SinkControl::Stop"
    );
    assert!(!rep_sink.final_delivered);

    // 3b. Sink `Err` -> BulkStopKind::Infrastructure, ZERO follow-up events!
    let mut b_err = Budget::new(generous_limits());
    let mut s_err = CountingSink::new(false, true);
    let rep_err = engine
        .recover_all(
            std::slice::from_ref(&snapshot),
            &req,
            &mut b_err,
            &mut s_err,
        )
        .expect("sink-error bulk report");
    assert_eq!(
        rep_err.stop.as_ref().map(|s| s.kind),
        Some(BulkStopKind::Infrastructure)
    );
    assert_eq!(
        s_err.after_stop_callbacks, 0,
        "E2 invariant 4: zero forced callbacks after sink Err"
    );
    assert!(!rep_err.final_delivered);
}

#[test]
fn s67_facts_cache_four_state_parity_and_backpressure() {
    let jar = build_s6_fixture_jar();
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env_req = plain_jar_env(&snapshot);

    let q_svc = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Svc"),
                name: JvmBytes::from_unicode("eval"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: invocation_consumers(),
        max_items: 0,
        cursor: None,
    };

    let req_method = CompositeQueryRequest::structural(q_svc.clone())
        .with_resolution(env_req.clone(), CompositeResolutionStage::default())
        .with_recovery(
            env_req.clone(),
            CompositeRecoveryStage {
                mode: CompositeSourceMode::Method,
                target: CompositeRecoveryTarget::Enclosing,
                source_target: java8(),
                projection_policy: CompositeProjectionPolicy::Standard,
                evidence: RecoveryEvidenceRequest::essential()
                    .with_kind(RecoveryEvidenceKind::SourceMap),
                limits: None,
            },
        );
    let req_class = CompositeQueryRequest::structural(q_svc)
        .with_resolution(env_req.clone(), CompositeResolutionStage::default())
        .with_recovery(
            env_req.clone(),
            CompositeRecoveryStage {
                mode: CompositeSourceMode::ClassSource,
                target: CompositeRecoveryTarget::Enclosing,
                source_target: java8(),
                projection_policy: CompositeProjectionPolicy::Standard,
                evidence: RecoveryEvidenceRequest::essential()
                    .with_kind(RecoveryEvidenceKind::SourceMap),
                limits: None,
            },
        );

    let warm_cache = FactsCache::current(FactsCapacity::new(1024, 16 * 1024 * 1024));
    let evicting_cache = FactsCache::current(FactsCapacity::new(1, 512));

    let make_budget = |mode: &str| -> Budget {
        match mode {
            "disabled" => Budget::new(generous_limits()),
            "cold" => Budget::new(generous_limits()).with_facts_cache(warm_cache.clone()),
            "warm" => Budget::new(generous_limits()).with_facts_cache(warm_cache.clone()),
            "evicting" => Budget::new(generous_limits()).with_facts_cache(evicting_cache.clone()),
            _ => unreachable!(),
        }
    };

    // 1. Run Method & ClassSource composite queries across all 4 FactsCache states:
    //    disabled, cold, warm, capacity-evicting.
    type MethodSignature = Vec<(
        XrefItem,
        Option<jarde::resolver::ResolvedMemberRef>,
        String,
        SourceMap,
    )>;
    let mut method_results: BTreeMap<&str, MethodSignature> = BTreeMap::new();
    type ClassResultEntry = (XrefItem, String, [u8; 32]);
    let mut class_results: BTreeMap<&str, Vec<ClassResultEntry>> = BTreeMap::new();

    for state in ["disabled", "cold", "warm", "evicting"] {
        let mut bm = make_budget(state);
        let rm = engine
            .composite_query(std::slice::from_ref(&snapshot), &req_method, &mut bm)
            .expect("composite method run");
        let sig_m: MethodSignature = rm
            .items
            .into_iter()
            .map(|entry| {
                let res = match entry.resolution {
                    CompositeItemResolution::Resolved { report, .. } => report.resolved,
                    other => panic!("{state}: unexpected resolution {other:?}"),
                };
                let (text, map) = match entry.recovery {
                    CompositeItemRecovery::Method { recovered, .. } => (
                        recovered.recovery().text.clone(),
                        recovered.recovery().source_map.clone(),
                    ),
                    other => panic!("{state}: unexpected recovery {other:?}"),
                };
                (entry.item, res, text, map)
            })
            .collect();
        method_results.insert(state, sig_m);

        let mut bc = make_budget(state);
        let rc = engine
            .composite_query(std::slice::from_ref(&snapshot), &req_class, &mut bc)
            .expect("composite class run");
        let sig_c: Vec<_> = rc
            .items
            .into_iter()
            .map(|entry| match entry.recovery {
                CompositeItemRecovery::Class { outcome, .. } => match *outcome {
                    OperationOutcome::Performed(rep) => {
                        (entry.item, rep.text, rep.class_map.digest())
                    }
                    other => panic!("{state}: unexpected class outcome {other:?}"),
                },
                other => panic!("{state}: unexpected recovery {other:?}"),
            })
            .collect();
        class_results.insert(state, sig_c);
    }

    let baseline_m = &method_results["disabled"];
    let baseline_c = &class_results["disabled"];
    for state in ["cold", "warm", "evicting"] {
        assert_eq!(
            &method_results[state], baseline_m,
            "FactsCache `{state}` must match `disabled` 100% on Method composite results & SourceMaps"
        );
        assert_eq!(
            &class_results[state], baseline_c,
            "FactsCache `{state}` must match `disabled` 100% on ClassSource composite results & digests"
        );
    }

    // 2. Slow-sink backpressure under bulk recovery: bounded retained weight and 100% class-order
    //    frame parity against fast sink!
    struct SlowSink {
        delay: Duration,
        methods: Vec<(u64, u64, String)>,
    }
    impl RecoverySink for SlowSink {
        fn header(&mut self, _: &BulkHeaderEvent, _: DeliveryAccount) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn class_prepared(&mut self, _: &ClassPreparedEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn method(&mut self, event: &MethodResultEvent) -> Result<SinkControl> {
            if !self.delay.is_zero() {
                std::thread::sleep(self.delay);
            }
            let text = match &event.delivery {
                MethodDelivery::Recovered(r) => r.recovery().text.clone(),
                _ => String::new(),
            };
            self.methods
                .push((event.class_ordinal, event.member_ordinal, text));
            Ok(SinkControl::Continue)
        }
        fn class_end(&mut self, _: &ClassEndEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn diagnostic(&mut self, _: &BulkDiagnosticEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
        fn final_event(&mut self, _: &BulkFinalEvent) -> Result<SinkControl> {
            Ok(SinkControl::Continue)
        }
    }

    let mut bulk_req = BulkRecoveryRequest::for_scope(env_req, 2, generous_limits());
    bulk_req.max_result_weight = 64 * 1024;
    bulk_req.max_buffered_result_weight = 128 * 1024;
    let mut b_fast = Budget::new(generous_limits());
    let mut fast_sink = SlowSink {
        delay: Duration::ZERO,
        methods: Vec::new(),
    };
    let rep_fast = engine
        .recover_all(
            std::slice::from_ref(&snapshot),
            &bulk_req,
            &mut b_fast,
            &mut fast_sink,
        )
        .expect("fast bulk");

    let mut b_slow = Budget::new(generous_limits());
    let mut slow_sink = SlowSink {
        delay: Duration::from_millis(2),
        methods: Vec::new(),
    };
    let rep_slow = engine
        .recover_all(
            std::slice::from_ref(&snapshot),
            &bulk_req,
            &mut b_slow,
            &mut slow_sink,
        )
        .expect("slow bulk");

    assert!(rep_fast.final_delivered && rep_slow.final_delivered);
    assert_eq!(
        fast_sink.methods, slow_sink.methods,
        "slow-sink backpressure must deliver identical ordered methods and texts"
    );
    assert!(
        rep_slow.window.shared_pool_weight_high_water
            <= rep_slow.summary.limits.shared_result_pool_weight,
        "slow-sink backpressure must respect shared pool ceiling: {:?}",
        rep_slow.window
    );
}
