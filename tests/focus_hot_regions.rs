//! End-to-end verification of Atlas-inspired hot-region `FocusSession`, zero-false-negative
//! 256-byte `CpBloom` query pruning, directional `RegionCoverage` + `boundary -> core` promotion,
//! method-windowed lazy recovery, selective hot-region export, and JPMS `module-info.class`
//! projection.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

fn collect_class_files(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in fs::read_dir(dir).expect("read class dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_class_files(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("class") {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, fs::read(&path).expect("read class bytes")));
        }
    }
}

fn compile_java17_to_jar(
    scratch: &ScratchDir,
    subdir: &str,
    sources: &[(&str, &str)],
) -> (Vec<u8>, PathBuf) {
    let src_dir = scratch.path().join(format!("{subdir}/src"));
    let cls_dir = scratch.path().join(format!("{subdir}/classes"));
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&cls_dir).unwrap();
    let mut paths = Vec::with_capacity(sources.len());
    for (rel, body) in sources {
        let p = src_dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, body).unwrap();
        paths.push(p);
    }
    let out = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&cls_dir)
        .args(&paths)
        .output()
        .expect("javac starts");
    assert!(
        out.status.success(),
        "javac --release 17 failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut entries = Vec::new();
    collect_class_files(&cls_dir, &cls_dir, &mut entries);
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let refs: Vec<(&[u8], &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_bytes(), b.as_slice()))
        .collect();
    (store_jar(&refs), cls_dir)
}

fn build_multi_package_jar(scratch: &ScratchDir) -> Vec<u8> {
    let mut sources: Vec<(String, String)> = vec![
        (
            "pkg/Service.java".into(),
            "package pkg;\npublic interface Service { int run(int x); }\n".into(),
        ),
        (
            "pkg/Tag.java".into(),
            "package pkg;\npublic final class Tag { public static final int CODE = 7; }\n".into(),
        ),
        (
            "pkg/Beta.java".into(),
            r#"package pkg;
public class Beta {
    public static int MAGIC = 42;
    public static int compute(int x) {
        return x * 3 + MAGIC;
    }
}
"#
            .into(),
        ),
        (
            "pkg/Gamma.java".into(),
            r#"package pkg;
import java.util.List;
public class Gamma implements Service {
    public List<Tag> tags;
    @Override
    public int run(int x) {
        return x + Tag.CODE;
    }
}
"#
            .into(),
        ),
        (
            "pkg/Alpha.java".into(),
            r#"package pkg;
public class Alpha {
    public static final int NON_INLINE_SENTINEL = 0x5A17BEEF;
    public static int entry(int x) {
        String s = "TARGET_SECRET_TOKEN";
        int a = Beta.compute(x) + Beta.MAGIC + s.length();
        Service svc = new Gamma();
        return svc.run(a ^ 0x5A17BEEF);
    }
}
"#
            .into(),
        ),
        (
            "pkg/LambdaCaller.java".into(),
            r#"package pkg;
import java.util.function.IntUnaryOperator;
public class LambdaCaller {
    public static int invokeViaRef(int x) {
        IntUnaryOperator op = Beta::compute;
        return op.applyAsInt(x);
    }
}
"#
            .into(),
        ),
    ];
    for idx in 0..8 {
        sources.push((
            format!("other/Unrelated{idx}.java"),
            format!(
                "package other;\npublic class Unrelated{idx} {{\n    public static int work(int v) {{ return v + {idx}; }}\n}}\n"
            ),
        ));
    }
    let refs: Vec<(&str, &str)> = sources
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    compile_java17_to_jar(scratch, "multi_pkg", &refs).0
}

fn plain_jar_env(snapshot: &ArtifactSnapshot, release: u16) -> EnvironmentRequest {
    let mut env =
        class_source_request(snapshot, "pkg/Alpha", EnvironmentPolicy::PlainJar).environment;
    env.profile.java_release = release;
    env
}

#[test]
fn cp_bloom_focus_query_has_zero_false_negatives_and_prunes_unrelated_classes() {
    let scratch = ScratchDir::new("focus-bloom");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(env, FocusSessionConfig::default());

    let mut warm_budget = bulk_budget(&[]).unwrap();
    let warm = session
        .warm_bloom(&engine, slice::from_ref(&snapshot), &mut warm_budget)
        .expect("warm_bloom succeeds");
    assert!(matches!(warm.execution, ExecutionReport::Complete { .. }));
    assert_eq!(warm.classes_seen, 14);
    assert_eq!(warm.blooms_built, 14);
    assert_eq!(warm.bloom_bytes_total, 14 * (CP_BLOOM_BYTES as u64));

    let all_symbol_consumers = ConsumerSchema::new(
        1,
        [
            ConsumerKind::Invocation,
            ConsumerKind::Field,
            ConsumerKind::Type,
            ConsumerKind::Exception,
            ConsumerKind::Signature,
            ConsumerKind::InnerNest,
            ConsumerKind::Bootstrap,
        ],
    );
    let literal_consumers = ConsumerSchema::new(1, [ConsumerKind::Constant]);

    let queries = vec![
        (
            "class Gamma (instantiation + type consumer)",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Class {
                    owner: JvmBytes::from_unicode("pkg/Gamma"),
                },
            },
            all_symbol_consumers.clone(),
        ),
        (
            "method Beta.compute (including lambda/method-ref)",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Method {
                    owner: JvmBytes::from_unicode("pkg/Beta"),
                    name: JvmBytes::from_unicode("compute"),
                    descriptor: JvmBytes::from_unicode("(I)I"),
                },
            },
            all_symbol_consumers.clone(),
        ),
        (
            "field Beta.MAGIC",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Field {
                    owner: JvmBytes::from_unicode("pkg/Beta"),
                    name: JvmBytes::from_unicode("MAGIC"),
                    descriptor: JvmBytes::from_unicode("I"),
                },
            },
            all_symbol_consumers.clone(),
        ),
        (
            "class Tag (generic signature)",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Class {
                    owner: JvmBytes::from_unicode("pkg/Tag"),
                },
            },
            all_symbol_consumers,
        ),
        (
            "string literal TARGET_SECRET_TOKEN",
            QueryRelation::LiteralValue,
            QueryTarget::Literal {
                value: LiteralValue::String {
                    value: JvmBytes::from_unicode("TARGET_SECRET_TOKEN"),
                },
            },
            literal_consumers.clone(),
        ),
        (
            "int literal 0x5A17BEEF",
            QueryRelation::LiteralValue,
            QueryTarget::Literal {
                value: LiteralValue::Integer {
                    value: 0x5A17_BEEF_u32 as i32,
                },
            },
            literal_consumers,
        ),
    ];

    for (label, relation, target, consumers) in queries {
        let req = QueryRequest {
            relation,
            target,
            physical: PhysicalView {
                snapshot: snapshot.id().clone(),
                scope: PhysicalScope::SnapshotAll,
            },
            consumers,
            max_items: 0,
            cursor: None,
        };
        let mut direct_budget = bulk_budget(&[]).unwrap();
        let direct = engine
            .query(&snapshot, &req, &mut direct_budget)
            .expect("direct Engine::query succeeds");

        let mut focus_budget = bulk_budget(&[]).unwrap();
        let focused = session
            .focus_query(&engine, slice::from_ref(&snapshot), &req, &mut focus_budget)
            .expect("FocusSession::focus_query succeeds");

        assert!(
            matches!(focused.report.execution, ExecutionReport::Complete { .. }),
            "{label}: focus_query must complete"
        );
        assert!(
            !direct.items.is_empty(),
            "{label}: direct query should find real hits in fixture"
        );
        assert_eq!(
            focused.report.items, direct.items,
            "{label}: CpBloom-pruned query must be item-for-item identical to direct Engine::query (zero false negatives)"
        );
        assert!(
            focused.bloom_pruned_classes >= 6,
            "{label}: expected >= 6 unrelated classes pruned by CpBloom, got {}",
            focused.bloom_pruned_classes
        );
    }
}

#[test]
fn hot_region_directional_coverage_and_boundary_to_core_promotion() {
    let scratch = ScratchDir::new("focus-hot-region");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(env, FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    // 1) Outgoing-only focus on pkg/Alpha capped to 1 core class: Alpha is core, Beta/Gamma are
    //    header-only boundary classes, and other/Unrelated* stay completely untouched.
    let alpha_outgoing = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r1 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &alpha_outgoing,
            &mut budget,
        )
        .expect("first focus succeeds");
    assert!(!r1.hot_region_hit);
    assert!(!r1.promoted_from_boundary);
    let rid = r1.closure.region_id.clone().expect("region assigned");
    assert_eq!(r1.closure.core_classes.len(), 1);
    assert!(
        r1.closure.boundary_classes.len() >= 2,
        "expected Beta and Gamma on header-only boundary, got {}",
        r1.closure.boundary_classes.len()
    );
    let core_after_r1 = r1.stats.core_classes_materialized;

    // 2) Repeating the same OutgoingCalls(1) window on Alpha hits the warm hot region directly.
    let r2 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &alpha_outgoing,
            &mut budget,
        )
        .expect("warm focus succeeds");
    assert!(r2.hot_region_hit, "identical outgoing focus must hit warm");
    assert_eq!(r2.closure.region_id.as_deref(), Some(rid.as_str()));
    assert_eq!(
        r2.stats.core_classes_materialized, core_after_r1,
        "warm hit must not rematerialize classes"
    );

    // 3) Requesting INCOMING on Alpha must NOT falsely hit the OUTGOING-only hot region!
    let alpha_incoming = FocusWindow {
        strategies: vec![FocusStrategy::IncomingRefs { depth: 1 }],
        ..alpha_outgoing.clone()
    };
    let r3 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &alpha_incoming,
            &mut budget,
        )
        .expect("incoming focus succeeds");
    assert!(
        !r3.hot_region_hit,
        "INCOMING request must not falsely hit an OUTGOING-only region"
    );

    // 4) Walking across the edge to pkg/Beta (currently on the boundary) promotes Beta from
    //    boundary -> core inside the SAME hot region and discovers incoming callers (Alpha +
    //    LambdaCaller) via CpBloom.
    let beta_incoming = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Beta"),
        },
        strategies: vec![FocusStrategy::IncomingRefs { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r4 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &beta_incoming,
            &mut budget,
        )
        .expect("boundary promotion focus succeeds");
    assert!(
        r4.promoted_from_boundary,
        "focusing boundary class pkg/Beta must promote it from boundary -> core"
    );
    assert_eq!(
        r4.closure.region_id.as_deref(),
        Some(rid.as_str()),
        "promoted class must merge into the existing hot region"
    );
    let incoming_edges: Vec<&FocusEdge> = r4
        .closure
        .edges
        .iter()
        .filter(|e| e.kind == FocusEdgeKind::IncomingRef)
        .collect();
    assert!(
        incoming_edges.len() >= 2,
        "incoming focus on Beta must discover caller edges from both Alpha and LambdaCaller, got {:?}",
        incoming_edges
    );
}

#[test]
fn method_windowed_lazy_recovery_skips_unrelated_sibling_methods() {
    let scratch = ScratchDir::new("focus-windowed-method");
    let mut methods = String::new();
    for i in 0..10 {
        methods.push_str(&format!(
            "    public static int noise{i}(int x) {{ int a = x + {i}; return a * 2 - 1; }}\n"
        ));
    }
    let src = format!(
        r#"package win;
public class MultiMethod {{
    public static int targetMethod(int x) {{
        if (x < 0) {{
            return -x;
        }}
        return x * 10 + 7;
    }}
{methods}}}
"#
    );
    let (jar, _) = compile_java17_to_jar(&scratch, "win", &[("win/MultiMethod.java", &src)]);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    let window = FocusWindow {
        seed: FocusSeed::Method {
            owner: JvmBytes::from_unicode("win/MultiMethod"),
            name: JvmBytes::from_unicode("targetMethod"),
            descriptor: Some(JvmBytes::from_unicode("(I)I")),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 2,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreMethodsOnly,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let report = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut budget)
        .expect("windowed focus succeeds");
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert_eq!(
        report.method_slices.len(),
        1,
        "must recover ONLY targetMethod"
    );
    assert_eq!(report.method_slices[0].name, "targetMethod");
    assert!(
        report.skipped_sibling_methods >= 11,
        "expected >= 11 skipped sibling methods (<init> + 10 noise methods), got {}",
        report.skipped_sibling_methods
    );

    // Compare directly against Engine::recover_method for exact output equivalence.
    let resolved_env = env.build(slice::from_ref(&snapshot)).unwrap();
    let direct_req = MethodAnalysisRequest {
        environment: resolved_env,
        method: report.method_slices[0].method.clone(),
        stages: AnalysisStage::ALL.to_vec(),
    };
    let mut direct_budget = task_budget(&[]).unwrap();
    let direct = engine
        .recover_method(
            slice::from_ref(&snapshot),
            SourceTarget::JAVA_17,
            &direct_req,
            &mut direct_budget,
        )
        .expect("direct recover_method succeeds");
    assert_eq!(report.method_slices[0].text, direct.recovery().text);
}

#[test]
fn export_hot_region_writes_only_core_classes_and_compiles() {
    let scratch = ScratchDir::new("focus-export");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(env, FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    // Focus pkg/Gamma + its Hierarchy(1) & OutgoingCalls(1) -> Gamma, Service, Tag (3 classes),
    // never touching other/Unrelated0..7!
    let window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Gamma"),
        },
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::OutgoingCalls { depth: 1 },
        ],
        budget: FocusWindowBudget {
            max_core_classes: 6,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let out_dir = scratch.path().join("exported_hot_region");
    let export = session
        .export_hot_region(
            &engine,
            slice::from_ref(&snapshot),
            &window,
            &out_dir,
            &mut budget,
        )
        .expect("export_hot_region succeeds");
    assert!(matches!(
        export.report.execution,
        ExecutionReport::Complete { .. }
    ));

    let written: BTreeSet<String> = export.files_written.iter().cloned().collect();
    assert!(written.contains("sources/pkg/Gamma.java"), "{written:?}");
    assert!(written.contains("sources/pkg/Service.java"), "{written:?}");
    assert!(written.contains("sources/pkg/Tag.java"), "{written:?}");
    assert!(
        !written.iter().any(|p| p.contains("Unrelated")),
        "unrelated classes must never be written by export_hot_region: {written:?}"
    );

    // Recompile the selectively exported hot region with javac --release 17!
    let java_files: Vec<PathBuf> = export
        .files_written
        .iter()
        .map(|rel| out_dir.join(rel))
        .collect();
    let recompile_dir = scratch.path().join("recompiled");
    fs::create_dir_all(&recompile_dir).unwrap();
    let javac = Command::new(java_tool("javac"))
        .args(["--release", "17", "-d"])
        .arg(&recompile_dir)
        .args(&java_files)
        .output()
        .expect("javac starts");
    assert!(
        javac.status.success(),
        "recompiling exported hot region failed:\n{}",
        String::from_utf8_lossy(&javac.stderr)
    );
}

#[test]
fn module_info_class_projects_valid_jls_module_declaration_and_recompiles() {
    let scratch = ScratchDir::new("module-info");
    let sources = [
        (
            "module-info.java",
            r#"open module com.example.jarde.demo {
    requires java.logging;
    requires transitive java.sql;
    requires static java.desktop;
    exports com.example.api;
    exports com.example.internal to java.base;
    uses java.lang.Runnable;
    provides java.lang.Runnable with com.example.api.DemoRunner;
}
"#,
        ),
        (
            "com/example/api/DemoRunner.java",
            r#"package com.example.api;
public class DemoRunner implements Runnable {
    @Override
    public void run() {}
}
"#,
        ),
        (
            "com/example/internal/Helper.java",
            r#"package com.example.internal;
public final class Helper {
    public static int value() { return 1; }
}
"#,
        ),
    ];
    let (jar, _) = compile_java17_to_jar(&scratch, "jpms", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();

    for (tag, style) in [
        ("ergonomic", EmissionStyle::Ergonomic),
        ("canonical", EmissionStyle::Canonical),
    ] {
        let mut env = class_source_request(
            &snapshot,
            "com/example/api/DemoRunner",
            EnvironmentPolicy::PlainJar,
        )
        .environment;
        env.profile.java_release = 17;
        let req = SourceTreeRequest {
            source_target: SourceTarget::JAVA_17,
            environment: env,
            copy_resources: false,
            path_policy: SourceTreePathPolicy::DisambiguatePhysical,
            workers: 1,
            class_limits: Some(task_limits(&[]).unwrap()),
            style,
        };
        let out_dir = scratch.path().join(format!("out_{tag}"));
        let mut budget = bulk_budget(&[]).unwrap();
        let manifest = engine
            .export_source_tree(slice::from_ref(&snapshot), &req, &out_dir, &mut budget)
            .expect("export_source_tree succeeds");
        assert!(
            matches!(manifest.execution, ExecutionReport::Complete { .. }),
            "{tag}: export_source_tree must complete cleanly"
        );
        assert_eq!(manifest.units.len(), 3);
        assert!(
            manifest
                .units
                .iter()
                .all(|u| matches!(u.outcome, SourceUnitOutcome::Written)),
            "{tag}: all 3 units including module-info.class must be written: {:?}",
            manifest.units
        );

        let mod_text = fs::read_to_string(out_dir.join("sources/module-info.java"))
            .expect("module-info.java exported");
        assert!(
            mod_text.contains("open module com.example.jarde.demo"),
            "{tag}:\n{mod_text}"
        );
        assert!(mod_text.contains("requires java.logging;"), "{mod_text}");
        assert!(
            mod_text.contains("requires transitive java.sql;"),
            "{mod_text}"
        );
        assert!(
            mod_text.contains("requires static java.desktop;"),
            "{mod_text}"
        );
        assert!(mod_text.contains("exports com.example.api;"), "{mod_text}");
        assert!(
            mod_text.contains("exports com.example.internal to java.base;"),
            "{mod_text}"
        );
        assert!(mod_text.contains("uses java.lang.Runnable;"), "{mod_text}");
        assert!(
            mod_text.contains("provides java.lang.Runnable with com.example.api.DemoRunner;"),
            "{mod_text}"
        );
        assert!(
            !mod_text.contains("requires java.base;"),
            "mandated java.base must be omitted:\n{mod_text}"
        );

        let recompile_dir = scratch.path().join(format!("recompiled_{tag}"));
        fs::create_dir_all(&recompile_dir).unwrap();
        let javac = Command::new(java_tool("javac"))
            .args(["--release", "17", "-d"])
            .arg(&recompile_dir)
            .arg(out_dir.join("sources/module-info.java"))
            .arg(out_dir.join("sources/com/example/api/DemoRunner.java"))
            .arg(out_dir.join("sources/com/example/internal/Helper.java"))
            .output()
            .expect("javac starts");
        assert!(
            javac.status.success(),
            "{tag}: recompiling projected module-info.java failed:\n{}\nmodule-info.java:\n{mod_text}",
            String::from_utf8_lossy(&javac.stderr)
        );
    }

    // Java 8 source target MUST refuse module-info projection with structured `source_target_refused`
    // warning diagnostic and pure refusal comment (no `module ` or illegal `class module-info`).
    let mut java8_req = class_source_request(&snapshot, "module-info", EnvironmentPolicy::PlainJar);
    java8_req.source_target = SourceTarget::JAVA_8;
    java8_req.environment.profile.java_release = 17;
    let OperationOutcome::Performed(java8_report) = engine
        .class_source(
            slice::from_ref(&snapshot),
            &java8_req,
            &mut task_budget(&[]).unwrap(),
        )
        .expect("class_source under Java 8 target runs")
    else {
        panic!("expected Performed for module-info under Java 8 target");
    };
    assert!(
        matches!(java8_report.execution, ExecutionReport::Complete { .. }),
        "refused module-info under Java 8 must complete cleanly: {:?}",
        java8_report.execution
    );
    let expected_map = jarde_java::ClassSourceMap::bind(&java8_report.text, Vec::new())
        .expect("refusal text binds cleanly");
    assert_eq!(
        java8_report.class_map.digest(),
        expected_map.digest(),
        "ClassSourceMap must stay aligned with refused comment-only text"
    );
    assert!(java8_report.class_map.records().is_empty());
    assert!(java8_report.class_map.metadata().is_empty());
    assert!(
        java8_report.diagnostics.iter().any(|d| {
            d.code == "source_target_refused" && d.severity == DiagnosticSeverity::Warning
        }),
        "expected source_target_refused warning diagnostic, got: {:?}",
        java8_report.diagnostics
    );
    assert!(
        java8_report.text.contains(
            "// jarde: module-info projection refused: module-info requires source_target >= Java 9"
        ),
        "expected pure refusal comment, got:\n{}",
        java8_report.text
    );
    assert!(
        !java8_report.text.contains("module ") && !java8_report.text.contains("class module-info"),
        "refused module-info must not emit `module ` or `class module-info`:\n{}",
        java8_report.text
    );
    assert!(
        common::non_comment_text(&java8_report.text)
            .trim()
            .is_empty(),
        "refused module-info under Java 8 must emit comment-only text:\n{}",
        java8_report.text
    );

    // Ergonomic source-tree export under Java 8 target must also keep the pure refusal comment.
    let mut env8 = class_source_request(
        &snapshot,
        "com/example/api/DemoRunner",
        EnvironmentPolicy::PlainJar,
    )
    .environment;
    env8.profile.java_release = 17;
    let out_dir_j8 = scratch.path().join("out_java8_refused");
    let mut budget = bulk_budget(&[]).unwrap();
    let manifest_j8 = engine
        .export_source_tree(
            slice::from_ref(&snapshot),
            &SourceTreeRequest {
                source_target: SourceTarget::JAVA_8,
                environment: env8,
                copy_resources: false,
                path_policy: SourceTreePathPolicy::DisambiguatePhysical,
                workers: 1,
                class_limits: Some(task_limits(&[]).unwrap()),
                style: EmissionStyle::Ergonomic,
            },
            &out_dir_j8,
            &mut budget,
        )
        .expect("export_source_tree Java 8 succeeds");
    assert!(matches!(
        manifest_j8.execution,
        ExecutionReport::Complete { .. }
    ));
    let refused_mod_text = fs::read_to_string(out_dir_j8.join("sources/module-info.java"))
        .expect("module-info.java written with refusal comment");
    assert!(
        refused_mod_text.contains("// jarde: module-info projection refused:"),
        "{refused_mod_text}"
    );
    assert!(
        !refused_mod_text.contains("module ") && !refused_mod_text.contains("class module-info"),
        "{refused_mod_text}"
    );
}

#[test]
fn same_package_warm_session_misses_without_coverage_and_matches_fresh_session() {
    let scratch = ScratchDir::new("focus-same-package-warm");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let without_same_pkg = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let with_same_pkg = FocusWindow {
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::SamePackage,
        ],
        ..without_same_pkg.clone()
    };

    // 1) Focus without SamePackage, then with SamePackage on the SAME FocusSession.
    let mut warm_session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut warm_budget = bulk_budget(&[]).unwrap();
    let r1 = warm_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &without_same_pkg,
            &mut warm_budget,
        )
        .expect("hierarchy-only focus succeeds");
    assert!(!r1.hot_region_hit);
    assert!(
        !r1.closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_package"),
        "hierarchy-only focus must not claim same_package coverage: {:?}",
        r1.closure.coverage_labels
    );

    let r2 = warm_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &with_same_pkg,
            &mut warm_budget,
        )
        .expect("same_package focus on warm session succeeds");
    assert!(
        !r2.hot_region_hit,
        "SamePackage request must NOT falsely hit a hot region lacking SAME_PACKAGE coverage"
    );
    assert!(
        r2.closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_package"),
        "completed SamePackage closure must record same_package coverage: {:?}",
        r2.closure.coverage_labels
    );
    assert!(
        r2.closure.boundary_classes.len() >= 5,
        "expected all 5 pkg/* siblings on boundary, got {}",
        r2.closure.boundary_classes.len()
    );

    // 2) Compare against a brand-new FocusSession: boundary classes and edges must match identically.
    let mut fresh_session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh = fresh_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &with_same_pkg,
            &mut fresh_budget,
        )
        .expect("fresh same_package focus succeeds");
    assert_eq!(
        r2.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
    assert_eq!(r2.closure.edges, r_fresh.closure.edges);

    // 3) Repeating with SamePackage now hits warm.
    let r3 = warm_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &with_same_pkg,
            &mut warm_budget,
        )
        .expect("repeated same_package focus succeeds");
    assert!(r3.hot_region_hit);
    assert!(
        r3.closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_package")
    );

    // 4) Stopped SamePackage (budget exhausted mid-expansion) must NOT record SAME_PACKAGE coverage.
    let mut stopped_session = FocusSession::new(env, FocusSessionConfig::default());
    let mut tight_budget =
        bulk_budget(&[BudgetOverride::ClassHeaders { limit: 2 }]).expect("tight header budget");
    let r_stopped = stopped_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &with_same_pkg,
            &mut tight_budget,
        )
        .expect("stopped same_package returns partial report");
    assert!(
        !matches!(r_stopped.execution, ExecutionReport::Complete { .. }),
        "expected partial execution under class_headers=2, got {:?}",
        r_stopped.execution
    );
    assert!(
        !r_stopped
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_package"),
        "stopped SamePackage must not claim same_package coverage: {:?}",
        r_stopped.closure.coverage_labels
    );
    let mut full_budget = bulk_budget(&[]).unwrap();
    let r_retry = stopped_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &with_same_pkg,
            &mut full_budget,
        )
        .expect("retry after stopped same_package succeeds");
    assert!(
        !r_retry.hot_region_hit,
        "retry after stopped SamePackage must re-expand rather than hitting incomplete region"
    );
    assert_eq!(
        r_retry.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
}

#[test]
fn cold_focus_with_zero_boundary_parses_at_most_two_class_headers() {
    let scratch = ScratchDir::new("focus-cold-lazy-headers");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(env, FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    let window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::OutgoingCalls { depth: 1 },
        ],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 0,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let report = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut budget)
        .expect("cold focus succeeds");
    assert!(matches!(report.execution, ExecutionReport::Complete { .. }));
    assert_eq!(report.closure.core_classes.len(), 1);
    assert!(report.closure.boundary_classes.is_empty());
    assert!(
        budget.usage().class_headers >= 1 && budget.usage().class_headers <= 2,
        "expected 1..=2 class headers parsed on 14-class JAR, got {}",
        budget.usage().class_headers
    );
    let reported_headers = match &report.execution {
        ExecutionReport::Complete { usage } => usage.class_headers,
        other => panic!("expected Complete, got {other:?}"),
    };
    assert_eq!(
        reported_headers,
        budget.usage().class_headers,
        "report.execution.usage must reflect actual class_headers consumed during focus"
    );
    assert!(
        session.bloom_count() >= 1 && session.bloom_count() <= 2,
        "expected 1..=2 blooms materialized on 14-class JAR, got {}",
        session.bloom_count()
    );
}

#[test]
fn war_layout_nested_jar_path_mismatch_and_definition_verification() {
    let scratch = ScratchDir::new("focus-war-layout");
    let mut dep_sources: Vec<(String, String)> = vec![(
        "dep/Lib.java".into(),
        "package dep;\npublic class Lib { public static int add(int x) { return x + 7; } }\n"
            .into(),
    )];
    for idx in 0..6 {
        dep_sources.push((
            format!("dep/Unused{idx}.java"),
            format!(
                "package dep;\npublic class Unused{idx} {{ public static int f(int x) {{ return x + {idx}; }} }}\n"
            ),
        ));
    }
    let dep_refs: Vec<(&str, &str)> = dep_sources
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let (dep_jar, dep_cls_dir) = compile_java17_to_jar(&scratch, "war_dep", &dep_refs);

    // Compile web/Home.java against dep/Lib, plus pkg/Real.java and boot/Entry.java.
    let web_src_dir = scratch.path().join("war_web/src");
    let web_cls_dir = scratch.path().join("war_web/classes");
    fs::create_dir_all(web_src_dir.join("web")).unwrap();
    fs::create_dir_all(web_src_dir.join("pkg")).unwrap();
    fs::create_dir_all(web_src_dir.join("boot")).unwrap();
    fs::create_dir_all(&web_cls_dir).unwrap();
    let home_src = web_src_dir.join("web/Home.java");
    let real_src = web_src_dir.join("pkg/Real.java");
    let boot_src = web_src_dir.join("boot/Entry.java");
    fs::write(
        &home_src,
        "package web;\npublic class Home { public static int call(int x) { return dep.Lib.add(x); } }\n",
    )
    .unwrap();
    fs::write(
        &real_src,
        "package pkg;\npublic class Real { public static int value() { return 99; } }\n",
    )
    .unwrap();
    fs::write(
        &boot_src,
        "package boot;\npublic class Entry { public static int ping() { return 1; } }\n",
    )
    .unwrap();
    let javac = Command::new(java_tool("javac"))
        .args(["--release", "17", "-cp"])
        .arg(&dep_cls_dir)
        .arg("-d")
        .arg(&web_cls_dir)
        .args([&home_src, &real_src, &boot_src])
        .output()
        .expect("javac starts");
    assert!(
        javac.status.success(),
        "javac war_web failed:\n{}",
        String::from_utf8_lossy(&javac.stderr)
    );

    let home_bytes = fs::read(web_cls_dir.join("web/Home.class")).unwrap();
    let real_bytes = fs::read(web_cls_dir.join("pkg/Real.class")).unwrap();
    let boot_bytes = fs::read(web_cls_dir.join("boot/Entry.class")).unwrap();

    let war_bytes = store_jar(&[
        (b"WEB-INF/classes/web/Home.class", &home_bytes),
        // Path-mismatched entry: path claims pkg/Fake, bytecode declares pkg/Real.
        (b"WEB-INF/classes/pkg/Fake.class", &real_bytes),
        (b"pkg/FakeRoot.class", &real_bytes),
        (b"BOOT-INF/classes/boot/Entry.class", &boot_bytes),
        (b"WEB-INF/lib/dep.jar", &dep_jar),
    ]);

    let snapshot = open_snapshot(war_bytes);
    let engine = Engine::new();
    let mut tree_budget = bulk_budget(&[]).unwrap();
    let tree = engine
        .enumerate_artifact_tree(&snapshot, &mut tree_budget)
        .expect("enumerate WAR tree");
    assert_eq!(
        tree.containers.len(),
        2,
        "root WAR + nested WEB-INF/lib/dep.jar"
    );
    let root_origin = tree.containers[0].origin.clone();
    let dep_jar_origin = tree.containers[1].origin.clone();
    let tree_scope = PhysicalScope::ArtifactTree {
        root_container: root_origin.root_container.clone(),
    };
    let mut tree_env = plain_jar_env(&snapshot, 17);
    tree_env.scope = tree_scope;
    tree_env.policy = EnvironmentPolicy::ExplicitClasspath {
        roots: vec![
            LoadRoot::Container {
                origin: root_origin,
                prefix: ArchiveNameBytes(b"WEB-INF/classes/".to_vec()),
            },
            LoadRoot::Container {
                origin: dep_jar_origin,
                prefix: ArchiveNameBytes(Vec::new()),
            },
        ],
    };

    // 1) Locate & recover dep/Lib inside nested WEB-INF/lib/dep.jar without reading unrelated classes.
    let mut session = FocusSession::new(tree_env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();
    let lib_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("dep/Lib"),
        },
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::OutgoingCalls { depth: 1 },
        ],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 0,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r_lib = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &lib_window,
            &mut budget,
        )
        .expect("focus dep/Lib in nested JAR succeeds");
    assert!(
        matches!(r_lib.execution, ExecutionReport::Complete { .. }),
        "expected Complete for dep/Lib, got execution={:?} diagnostics={:?}",
        r_lib.execution,
        r_lib.diagnostics
    );
    assert_eq!(r_lib.closure.core_classes.len(), 1);
    assert_eq!(r_lib.class_slices.len(), 1);
    assert_eq!(r_lib.class_slices[0].declared_class, "dep/Lib");
    assert!(
        !r_lib.class_slices[0].has_quote && r_lib.class_slices[0].text.contains("+ 7;"),
        "expected structured Java recovery for nested dep/Lib:\n{}",
        r_lib.class_slices[0].text
    );
    assert!(
        session.bloom_count() <= 2,
        "unrelated WAR classes must stay unread, got {} blooms",
        session.bloom_count()
    );
    let real_lib_def = r_lib.closure.core_classes[0].clone();

    // 2) Focus WEB-INF/classes/web/Home -> discovers outgoing edge to nested dep/Lib.
    let home_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("web/Home"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 8,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r_home = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &home_window,
            &mut budget,
        )
        .expect("focus web/Home succeeds");
    assert!(matches!(r_home.execution, ExecutionReport::Complete { .. }));
    let home_names: BTreeSet<&str> = r_home
        .class_slices
        .iter()
        .map(|s| s.declared_class.as_str())
        .collect();
    assert!(home_names.contains("web/Home"), "{home_names:?}");
    assert!(home_names.contains("dep/Lib"), "{home_names:?}");
    assert!(
        r_home.class_slices.iter().all(|s| !s.has_quote),
        "expected structured Java recovery for web/Home and dep/Lib: {:?}",
        r_home.class_slices
    );
    assert!(
        r_home
            .closure
            .edges
            .iter()
            .any(|e| e.to == real_lib_def && e.kind == FocusEdgeKind::Calls),
        "expected outgoing Calls edge from web/Home to nested dep/Lib: {:?}",
        r_home.closure.edges
    );

    // 3) Focus BOOT-INF/classes/boot/Entry succeeds.
    let boot_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("boot/Entry"),
        },
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 0,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r_boot = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &boot_window,
            &mut budget,
        )
        .expect("focus boot/Entry succeeds");
    assert_eq!(r_boot.closure.seed_classes.len(), 1);

    // 4) Path/this_class mismatch: pkg/Fake and pkg/FakeRoot MUST return 0 seeds (never mis-bind pkg/Real).
    for fake_name in ["pkg/Fake", "pkg/FakeRoot"] {
        let fake_window = FocusWindow {
            seed: FocusSeed::ClassName {
                internal_name: JvmBytes::from_unicode(fake_name),
            },
            strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
            budget: FocusWindowBudget {
                max_core_classes: 1,
                max_boundary_classes: 0,
                max_depth: 1,
            },
            recovery: FocusRecoveryMode::None,
            source_target: SourceTarget::JAVA_17,
            style: EmissionStyle::Ergonomic,
        };
        let r_fake = session
            .focus(
                &engine,
                slice::from_ref(&snapshot),
                &fake_window,
                &mut budget,
            )
            .expect("path-mismatched seed completes");
        assert!(
            r_fake.closure.seed_classes.is_empty(),
            "{fake_name} must not mis-bind pkg/Real: {:?}",
            r_fake.closure.seed_classes
        );
        assert!(
            r_fake
                .diagnostics
                .iter()
                .any(|d| d.code == "focus_seed_not_found"),
            "{fake_name}: expected focus_seed_not_found diagnostic"
        );
    }

    // 5) ClassDefinition digest, variant, and scope verification.
    let mut bad_digest_def = real_lib_def.clone();
    bad_digest_def.class_bytes.digest = Digest("0".repeat(64));
    let mut bad_variant_def = real_lib_def.clone();
    bad_variant_def.variant = PhysicalVariant::MultiRelease { version: 17 };

    for (label, bad_def) in [
        ("wrong digest", bad_digest_def),
        ("wrong variant", bad_variant_def),
    ] {
        let mut fresh = FocusSession::new(tree_env.clone(), FocusSessionConfig::default());
        let w = FocusWindow {
            seed: FocusSeed::ClassDefinition {
                definition: bad_def,
            },
            strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
            budget: FocusWindowBudget {
                max_core_classes: 1,
                max_boundary_classes: 0,
                max_depth: 1,
            },
            recovery: FocusRecoveryMode::None,
            source_target: SourceTarget::JAVA_17,
            style: EmissionStyle::Ergonomic,
        };
        let r = fresh
            .focus(&engine, slice::from_ref(&snapshot), &w, &mut budget)
            .expect("bad definition completes");
        assert!(
            r.closure.seed_classes.is_empty(),
            "{label}: ClassDefinition must be rejected"
        );
    }

    // Out-of-scope ClassDefinition: root-only SnapshotAll excludes nested WEB-INF/lib/dep.jar.
    let root_only_env = plain_jar_env(&snapshot, 17);
    let mut root_only_session = FocusSession::new(root_only_env, FocusSessionConfig::default());
    let def_window = FocusWindow {
        seed: FocusSeed::ClassDefinition {
            definition: real_lib_def.clone(),
        },
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 0,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r_out_of_scope = root_only_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &def_window,
            &mut budget,
        )
        .expect("out-of-scope definition completes");
    assert!(
        r_out_of_scope.closure.seed_classes.is_empty(),
        "nested JAR definition must be rejected outside ArtifactTree scope"
    );

    // Exact in-scope ClassDefinition succeeds.
    let mut exact_session = FocusSession::new(tree_env, FocusSessionConfig::default());
    let r_exact = exact_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &def_window,
            &mut budget,
        )
        .expect("exact in-scope definition succeeds");
    assert_eq!(r_exact.closure.seed_classes, vec![real_lib_def]);
}

#[test]
fn bloom_warmed_complete_auto_warms_after_partial_focus_on_both_query_and_incoming() {
    let scratch = ScratchDir::new("focus-bloom-warmed-complete");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    // Site 1: focus_query after partial focus (1 bloom already present, must still warm all 14).
    let mut session_query = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();
    let seed_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 0,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    session_query
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &seed_window,
            &mut budget,
        )
        .expect("initial single-class focus succeeds");
    assert_eq!(session_query.bloom_count(), 1);

    let req = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("pkg/Beta"),
                name: JvmBytes::from_unicode("compute"),
                descriptor: JvmBytes::from_unicode("(I)I"),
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
                ConsumerKind::Field,
                ConsumerKind::Type,
                ConsumerKind::Exception,
                ConsumerKind::Signature,
                ConsumerKind::InnerNest,
                ConsumerKind::Bootstrap,
            ],
        ),
        max_items: 0,
        cursor: None,
    };
    let mut direct_budget = bulk_budget(&[]).unwrap();
    let direct = engine
        .query(&snapshot, &req, &mut direct_budget)
        .expect("direct Engine::query succeeds");
    let focused = session_query
        .focus_query(&engine, slice::from_ref(&snapshot), &req, &mut budget)
        .expect("focus_query after partial focus succeeds");
    assert!(focused.bloom_used);
    assert_eq!(
        session_query.bloom_count(),
        14,
        "auto_warm_bloom_on_query must warm all 14 classes even when 1 bloom already existed"
    );
    assert!(
        focused.bloom_pruned_classes >= 6,
        "expected >= 6 pruned classes after warming, got {}",
        focused.bloom_pruned_classes
    );
    assert_eq!(focused.report.items, direct.items);

    // Site 2: collect_incoming_neighbors in focus (seed itself warms 1 bloom before incoming scan).
    let mut session_incoming = FocusSession::new(env, FocusSessionConfig::default());
    let mut inc_budget = bulk_budget(&[]).unwrap();
    let inc_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Beta"),
        },
        strategies: vec![FocusStrategy::IncomingRefs { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r_inc = session_incoming
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &inc_window,
            &mut inc_budget,
        )
        .expect("incoming focus succeeds");
    assert_eq!(
        session_incoming.bloom_count(),
        14,
        "IncomingRefs auto-warm must warm all 14 classes even after seed loaded 1 bloom"
    );
    assert!(
        r_inc.stats.bloom_pruned_classes >= 6,
        "expected >= 6 pruned classes during IncomingRefs, got {}",
        r_inc.stats.bloom_pruned_classes
    );
    let incoming_edges: Vec<&FocusEdge> = r_inc
        .closure
        .edges
        .iter()
        .filter(|e| e.kind == FocusEdgeKind::IncomingRef)
        .collect();
    assert!(
        incoming_edges.len() >= 2,
        "expected callers from both Alpha and LambdaCaller, got {:?}",
        incoming_edges
    );
}

#[test]
fn incoming_refs_backfills_confirmed_names_without_unknown_java_files() {
    let scratch = ScratchDir::new("focus-incoming-backfill");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(
        env,
        FocusSessionConfig {
            auto_warm_bloom_on_query: false,
            ..FocusSessionConfig::default()
        },
    );
    let mut budget = bulk_budget(&[]).unwrap();

    let window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Beta"),
        },
        strategies: vec![FocusStrategy::IncomingRefs { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let out_dir = scratch.path().join("exported_incoming");
    let export = session
        .export_hot_region(
            &engine,
            slice::from_ref(&snapshot),
            &window,
            &out_dir,
            &mut budget,
        )
        .expect("export_hot_region with IncomingRefs succeeds");
    assert!(matches!(
        export.report.execution,
        ExecutionReport::Complete { .. }
    ));

    let written: BTreeSet<String> = export.files_written.iter().cloned().collect();
    assert!(written.contains("sources/pkg/Beta.java"), "{written:?}");
    assert!(written.contains("sources/pkg/Alpha.java"), "{written:?}");
    assert!(
        written.contains("sources/pkg/LambdaCaller.java"),
        "{written:?}"
    );
    assert!(
        !written.iter().any(|p| p.contains("Unknown")),
        "IncomingRefs callers must never export as Unknown.java: {written:?}"
    );
    for slice in &export.report.class_slices {
        assert_ne!(slice.declared_class, "Unknown");
    }

    // Warm hot-region fast path must also preserve exact declared class names.
    let warm = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut budget)
        .expect("warm focus after export succeeds");
    assert!(warm.hot_region_hit);
    let warm_names: BTreeSet<&str> = warm
        .class_slices
        .iter()
        .map(|s| s.declared_class.as_str())
        .collect();
    assert!(warm_names.contains("pkg/Beta"), "{warm_names:?}");
    assert!(warm_names.contains("pkg/Alpha"), "{warm_names:?}");
    assert!(warm_names.contains("pkg/LambdaCaller"), "{warm_names:?}");
    assert!(!warm_names.contains("Unknown"), "{warm_names:?}");
}

#[test]
fn b1_partial_inventory_rebuilds_on_retry_and_never_stamps_coverage() {
    let scratch = ScratchDir::new("focus-b1-partial-inventory");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(env, FocusSessionConfig::default());

    // Entries in `build_multi_package_jar` are sorted alphabetically, so `other/Unrelated0` and
    // `other/Unrelated1` are the first two candidates in the JAR.
    let window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("other/Unrelated0"),
        },
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::SamePackage,
        ],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    // 1a) ResultItems=2 stops `list_class_candidates` with a 0-candidate partial inventory:
    //     session must NOT permanently pin this partial inventory!
    let mut tiny =
        bulk_budget(&[BudgetOverride::ResultItems { limit: 2 }]).expect("tiny result_items");
    let r_zero = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut tiny)
        .expect("0-candidate partial inventory returns partial report");
    assert!(
        !matches!(r_zero.execution, ExecutionReport::Complete { .. }),
        "expected partial execution under result_items=2, got {:?}",
        r_zero.execution
    );
    assert!(r_zero.closure.core_classes.is_empty());

    // 1b) ResultItems=16 lets `enumerate` read all 14 entries and `list_class_candidates` publish
    //     exactly 2 candidates (`other/Unrelated0` and `other/Unrelated1`) before stopping with
    //     `!listing_complete`. Before B1, this partial 2-class inventory stayed permanently cached
    //     for the rest of the session!
    let mut tight =
        bulk_budget(&[BudgetOverride::ResultItems { limit: 16 }]).expect("tight result_items");
    let r_partial = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut tight)
        .expect("partial inventory focus returns partial report");
    assert!(
        !matches!(r_partial.execution, ExecutionReport::Complete { .. }),
        "expected partial execution under result_items=16, got {:?}",
        r_partial.execution
    );
    assert!(
        !r_partial
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_package" || l == "hierarchy"),
        "partial inventory must NOT stamp directional coverage bits: {:?}",
        r_partial.closure.coverage_labels
    );

    // 2) Full-budget retry in the SAME session must rebuild the complete 14-class inventory,
    //    miss any incomplete hot region, and discover all 7 same-package siblings.
    let mut full = bulk_budget(&[]).unwrap();
    let r_retry = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut full)
        .expect("full retry after partial inventory succeeds");
    assert!(
        !r_retry.hot_region_hit,
        "retry after partial inventory must not false-hit SamePackage"
    );
    assert!(matches!(
        r_retry.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        r_retry
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_package"),
        "{:?}",
        r_retry.closure.coverage_labels
    );
    assert!(
        r_retry
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "hierarchy"),
        "{:?}",
        r_retry.closure.coverage_labels
    );
    assert_eq!(
        r_retry.closure.boundary_classes.len(),
        7,
        "expected all 7 other/Unrelated1..7 siblings after inventory rebuild, got {}",
        r_retry.closure.boundary_classes.len()
    );

    // 3) Partial inventory where expansion still runs (broken nested JAR in ArtifactTree):
    //    even after expanding core + boundary, `!inventory_complete` must forbid stamping ANY
    //    directional coverage bit (`hierarchy`, `same_package`).
    let (_, cls_dir) = compile_java17_to_jar(
        &scratch,
        "b1_broken_war",
        &[
            ("pkg/A.java", "package pkg;\npublic class A {}\n"),
            ("pkg/B.java", "package pkg;\npublic class B {}\n"),
        ],
    );
    let a_bytes = fs::read(cls_dir.join("pkg/A.class")).unwrap();
    let b_bytes = fs::read(cls_dir.join("pkg/B.class")).unwrap();
    let broken_war = store_jar(&[
        (b"WEB-INF/classes/pkg/A.class", &a_bytes),
        (b"WEB-INF/classes/pkg/B.class", &b_bytes),
        (b"WEB-INF/lib/broken.jar", b"NOT_A_ZIP_ARCHIVE"),
    ]);
    let war_snap = open_snapshot(broken_war);
    let mut war_env = plain_jar_env(&war_snap, 17);
    war_env.scope = PhysicalScope::ArtifactTree {
        root_container: ContainerId("root".to_owned()),
    };
    let mut war_session = FocusSession::new(war_env, FocusSessionConfig::default());
    let war_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/A"),
        },
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::SamePackage,
        ],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 8,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let mut war_budget = bulk_budget(&[]).unwrap();
    let r_war = war_session
        .focus(
            &engine,
            slice::from_ref(&war_snap),
            &war_window,
            &mut war_budget,
        )
        .expect("broken nested JAR war focus completes with partial report");
    assert!(
        !matches!(r_war.execution, ExecutionReport::Complete { .. }),
        "broken nested JAR must keep inventory non-Complete: {:?}",
        r_war.execution
    );
    assert_eq!(r_war.closure.core_classes.len(), 1);
    assert_eq!(r_war.closure.boundary_classes.len(), 1);
    assert!(
        !r_war
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_package" || l == "hierarchy"),
        "non-complete inventory must NEVER stamp directional coverage bits even after expansion: {:?}",
        r_war.closure.coverage_labels
    );
}

#[test]
fn b2_stopped_outgoing_calls_defers_coverage_and_recovers_all_callees_on_retry() {
    let scratch = ScratchDir::new("focus-b2-stopped-outgoing");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    // 1) ClassHeaders=2 lets Alpha + 1 callee confirm, then stops mid-OutgoingCalls.
    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut tight =
        bulk_budget(&[BudgetOverride::ClassHeaders { limit: 2 }]).expect("tight class_headers");
    let r_stopped = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut tight)
        .expect("stopped outgoing focus returns partial report");
    assert!(
        !matches!(r_stopped.execution, ExecutionReport::Complete { .. }),
        "expected partial execution under class_headers=2, got {:?}",
        r_stopped.execution
    );
    assert!(
        !r_stopped
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "outgoing"),
        "stopped OutgoingCalls must NOT stamp outgoing coverage: {:?}",
        r_stopped.closure.coverage_labels
    );
    assert!(
        r_stopped.closure.boundary_classes.len() < 3,
        "stopped run should only confirm a strict prefix of callees, got {}",
        r_stopped.closure.boundary_classes.len()
    );

    // 2) Full-budget retry in the SAME session must miss warm and discover all callees identically
    //    to a brand-new session (Beta, Gamma, Service).
    let mut full = bulk_budget(&[]).unwrap();
    let r_retry = session
        .focus(&engine, slice::from_ref(&snapshot), &window, &mut full)
        .expect("full retry succeeds");
    assert!(
        !r_retry.hot_region_hit,
        "retry after stopped OutgoingCalls must not false-hit warm"
    );
    assert!(matches!(
        r_retry.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        r_retry
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "outgoing")
    );
    assert!(
        r_retry.closure.boundary_classes.len() >= 3,
        "expected Beta, Gamma, and Service on boundary, got {}",
        r_retry.closure.boundary_classes.len()
    );

    let mut fresh = FocusSession::new(env, FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh = fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &window,
            &mut fresh_budget,
        )
        .expect("fresh outgoing focus succeeds");
    assert_eq!(
        r_retry.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
    assert_eq!(r_retry.closure.edges, r_fresh.closure.edges);
}

#[test]
fn b3_stopped_incoming_refs_propagates_execution_and_defers_coverage() {
    let scratch = ScratchDir::new("focus-b3-stopped-incoming");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let inc_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Beta"),
        },
        strategies: vec![FocusStrategy::IncomingRefs { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    // Case A: auto-warm stops under tight ClassHeaders=2 inside collect_incoming_neighbors.
    let mut session_warm = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut tight_headers =
        bulk_budget(&[BudgetOverride::ClassHeaders { limit: 2 }]).expect("tight class_headers");
    let r_warm_stopped = session_warm
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &inc_window,
            &mut tight_headers,
        )
        .expect("stopped incoming focus returns partial report");
    assert!(
        !matches!(r_warm_stopped.execution, ExecutionReport::Complete { .. }),
        "stopped warm_bloom inside IncomingRefs must propagate non-Complete execution: {:?}",
        r_warm_stopped.execution
    );
    assert!(
        !r_warm_stopped
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "incoming"),
        "stopped IncomingRefs must NOT stamp incoming coverage: {:?}",
        r_warm_stopped.closure.coverage_labels
    );
    let mut full = bulk_budget(&[]).unwrap();
    let r_warm_retry = session_warm
        .focus(&engine, slice::from_ref(&snapshot), &inc_window, &mut full)
        .expect("full retry succeeds");
    assert!(
        !r_warm_retry.hot_region_hit,
        "retry after stopped IncomingRefs must not false-hit warm"
    );
    assert!(matches!(
        r_warm_retry.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        r_warm_retry
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "incoming")
    );
    assert!(
        r_warm_retry
            .closure
            .edges
            .iter()
            .filter(|e| e.kind == FocusEdgeKind::IncomingRef)
            .count()
            >= 2
    );

    // Case B: direct scan_candidates_with_prefilter (auto_warm disabled) stops on tight ClassBytes.
    let mut session_scan = FocusSession::new(
        env,
        FocusSessionConfig {
            auto_warm_bloom_on_query: false,
            ..FocusSessionConfig::default()
        },
    );
    // Warm inventory + seed header first so the tight budget stops inside scan_candidates_with_prefilter.
    let seed_only = FocusWindow {
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        ..inc_window.clone()
    };
    let mut prep_budget = bulk_budget(&[]).unwrap();
    session_scan
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &seed_only,
            &mut prep_budget,
        )
        .expect("prep focus succeeds");

    let mut tight_scan =
        bulk_budget(&[BudgetOverride::ClassBytes { limit: 128 }]).expect("tight class_bytes");
    let r_scan_stopped = session_scan
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &inc_window,
            &mut tight_scan,
        )
        .expect("stopped incoming scan returns partial report");
    assert!(
        !matches!(r_scan_stopped.execution, ExecutionReport::Complete { .. }),
        "stopped scan_candidates_with_prefilter must propagate non-Complete execution: {:?}",
        r_scan_stopped.execution
    );
    assert!(
        !r_scan_stopped
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "incoming"),
        "stopped scan_candidates_with_prefilter must NOT stamp incoming coverage: {:?}",
        r_scan_stopped.closure.coverage_labels
    );

    let mut full2 = bulk_budget(&[]).unwrap();
    let r_scan_retry = session_scan
        .focus(&engine, slice::from_ref(&snapshot), &inc_window, &mut full2)
        .expect("full retry after stopped scan succeeds");
    assert!(!r_scan_retry.hot_region_hit);
    assert!(matches!(
        r_scan_retry.execution,
        ExecutionReport::Complete { .. }
    ));
    assert!(
        r_scan_retry
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "incoming")
    );
    assert!(
        r_scan_retry
            .closure
            .edges
            .iter()
            .filter(|e| e.kind == FocusEdgeKind::IncomingRef)
            .count()
            >= 2
    );
}

#[test]
fn b4_multi_release_overflow_seed_is_not_registered_in_hot_region_core() {
    let scratch = ScratchDir::new("focus-b4-mr-overflow-seed");
    let (_, base_cls_dir) = compile_java17_to_jar(
        &scratch,
        "mr_base",
        &[(
            "foo/Bar.java",
            "package foo;\npublic class Bar { public static int version() { return 8; } }\n",
        )],
    );
    let (_, mr17_cls_dir) = compile_java17_to_jar(
        &scratch,
        "mr_17",
        &[(
            "foo/Bar.java",
            "package foo;\npublic class Bar { public static int version() { return 17; } }\n",
        )],
    );
    let base_bytes = fs::read(base_cls_dir.join("foo/Bar.class")).unwrap();
    let mr17_bytes = fs::read(mr17_cls_dir.join("foo/Bar.class")).unwrap();
    let mr_jar = store_jar(&[
        (
            b"META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\nMulti-Release: true\n",
        ),
        (b"foo/Bar.class", &base_bytes),
        (b"META-INF/versions/17/foo/Bar.class", &mr17_bytes),
    ]);

    let snapshot = open_snapshot(mr_jar);
    let engine = Engine::new();
    let mut env = plain_jar_env(&snapshot, 17);
    env.profile.multi_release = MultiReleasePolicy::Disabled;

    let name_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("foo/Bar"),
        },
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 8,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();
    let r1 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &name_window,
            &mut budget,
        )
        .expect("MR focus with max_core=1 succeeds");
    assert_eq!(r1.closure.seed_classes.len(), 2, "base + MR17 matched");
    assert_eq!(
        r1.closure.core_classes.len(),
        1,
        "only 1 variant expanded under max_core_classes=1"
    );
    let def_base = r1
        .closure
        .seed_classes
        .iter()
        .find(|d| d.variant == PhysicalVariant::Base)
        .expect("base variant")
        .clone();
    let def_mr17 = r1
        .closure
        .seed_classes
        .iter()
        .find(|d| d.variant == PhysicalVariant::MultiRelease { version: 17 })
        .expect("MR17 variant")
        .clone();
    assert_eq!(r1.closure.core_classes, vec![def_base.clone()]);
    assert_eq!(r1.class_slices.len(), 1);

    // 1) Warm CoreClasses hit on `def_base` MUST succeed (unrecovered `def_mr17` did not pollute core).
    let base_def_window = FocusWindow {
        seed: FocusSeed::ClassDefinition {
            definition: def_base,
        },
        ..name_window.clone()
    };
    let r_base_warm = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &base_def_window,
            &mut budget,
        )
        .expect("warm focus on def_base succeeds");
    assert!(
        r_base_warm.hot_region_hit,
        "expanded def_base must hit warm with CoreClasses"
    );
    assert_eq!(r_base_warm.class_slices.len(), 1);

    // 2) Focus on unexpanded `def_mr17` MUST NOT false-hit warm!
    let mr17_def_window = FocusWindow {
        seed: FocusSeed::ClassDefinition {
            definition: def_mr17,
        },
        recovery: FocusRecoveryMode::None,
        ..name_window
    };
    let r_mr17 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &mr17_def_window,
            &mut budget,
        )
        .expect("focus on unexpanded def_mr17 succeeds");
    assert!(
        !r_mr17.hot_region_hit,
        "unexpanded overflow seed def_mr17 must NOT false-hit warm"
    );
}

#[test]
fn corrupted_class_entry_in_jar_and_zero_pinned_containers_keep_zero_false_negatives() {
    let scratch = ScratchDir::new("focus-corrupt-and-zero-lru");
    let (_, cls_dir) = compile_java17_to_jar(
        &scratch,
        "valid_part",
        &[
            (
                "pkg/Beta.java",
                "package pkg;\npublic class Beta { public static int compute(int x) { return x + 1; } }\n",
            ),
            (
                "pkg/Alpha.java",
                "package pkg;\npublic class Alpha { public static int run(int x) { return Beta.compute(x); } }\n",
            ),
            (
                "other/Unrelated.java",
                "package other;\npublic class Unrelated { public static int id(int x) { return x; } }\n",
            ),
        ],
    );
    let alpha = fs::read(cls_dir.join("pkg/Alpha.class")).unwrap();
    let beta = fs::read(cls_dir.join("pkg/Beta.class")).unwrap();
    let unrelated = fs::read(cls_dir.join("other/Unrelated.class")).unwrap();
    let jar = store_jar(&[
        (b"other/Unrelated.class", &unrelated),
        (b"pkg/Alpha.class", &alpha),
        (b"pkg/Beta.class", &beta),
        (b"zz/Corrupt.class", b"NOT_A_VALID_CLASSFILE"),
    ]);

    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);
    let mut session = FocusSession::new(
        env,
        FocusSessionConfig {
            max_pinned_containers: 0,
            ..FocusSessionConfig::default()
        },
    );
    let mut budget = bulk_budget(&[]).unwrap();

    // 1) warm_bloom gracefully skips corrupted entry while warming all 3 valid classes.
    let warm = session
        .warm_bloom(&engine, slice::from_ref(&snapshot), &mut budget)
        .expect("warm_bloom succeeds with corrupt sibling");
    assert!(matches!(warm.execution, ExecutionReport::Complete { .. }));
    assert_eq!(warm.classes_seen, 4);
    assert_eq!(warm.blooms_built, 3);

    // 2) focus_query matches direct Engine::query item-for-item (zero false negatives on valid classes).
    let req = QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("pkg/Beta"),
                name: JvmBytes::from_unicode("compute"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: ConsumerSchema::new(1, [ConsumerKind::Invocation]),
        max_items: 0,
        cursor: None,
    };
    let mut direct_budget = bulk_budget(&[]).unwrap();
    let direct = engine
        .query(&snapshot, &req, &mut direct_budget)
        .expect("direct query runs");
    let focused = session
        .focus_query(&engine, slice::from_ref(&snapshot), &req, &mut budget)
        .expect("focus_query runs");
    assert!(focused.bloom_used);
    assert!(!direct.items.is_empty());
    assert_eq!(focused.report.items, direct.items);
    assert!(focused.bloom_pruned_classes >= 1);

    // 3) Focusing valid pkg/Alpha with max_pinned_containers=0 succeeds cleanly; corrupted seed
    //    returns 0 seeds without crashing.
    let valid_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 2,
            max_boundary_classes: 8,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r_valid = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &valid_window,
            &mut budget,
        )
        .expect("valid focus with max_pinned_containers=0 succeeds");
    assert!(matches!(
        r_valid.execution,
        ExecutionReport::Complete { .. }
    ));
    assert_eq!(r_valid.closure.core_classes.len(), 2);

    let corrupt_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("zz/Corrupt"),
        },
        ..valid_window
    };
    let r_corrupt = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &corrupt_window,
            &mut budget,
        )
        .expect("corrupt seed returns clean empty closure");
    assert!(r_corrupt.closure.seed_classes.is_empty());
}

#[test]
fn cap_growth_invalidates_truncated_warm_region_and_matches_fresh_session() {
    let scratch = ScratchDir::new("focus-cap-growth");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    // 1) Core + boundary cap growth: (1, 0) -> (16, 64).
    let small_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::OutgoingCalls { depth: 1 },
        ],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 0,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let wide_window = FocusWindow {
        budget: FocusWindowBudget {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        ..small_window.clone()
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut small_budget = bulk_budget(&[]).unwrap();
    let r_small = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &small_window,
            &mut small_budget,
        )
        .expect("small cap focus succeeds");
    assert!(!r_small.hot_region_hit);
    assert!(matches!(
        r_small.execution,
        ExecutionReport::Complete { .. }
    ));
    assert_eq!(r_small.closure.core_classes.len(), 1);
    assert!(r_small.closure.boundary_classes.is_empty());
    assert!(
        small_budget.usage().class_headers <= 2,
        "truncated (1, 0) focus must still preserve lazy <= 2 header parses, got {}",
        small_budget.usage().class_headers
    );

    let mut wide_budget = bulk_budget(&[]).unwrap();
    let r_wide = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &wide_window,
            &mut wide_budget,
        )
        .expect("wide cap focus succeeds");
    assert!(
        !r_wide.hot_region_hit,
        "expanding cap (1, 0) -> (16, 64) must NOT falsely reuse truncated warm region"
    );
    assert!(matches!(r_wide.execution, ExecutionReport::Complete { .. }));
    assert!(
        r_wide.closure.core_classes.len() >= 4,
        "expected Alpha + Beta + Gamma + Service in core, got {}",
        r_wide.closure.core_classes.len()
    );

    let mut fresh = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh = fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &wide_window,
            &mut fresh_budget,
        )
        .expect("fresh wide focus succeeds");
    assert_eq!(r_wide.closure.core_classes, r_fresh.closure.core_classes);
    assert_eq!(
        r_wide.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
    assert_eq!(r_wide.closure.edges, r_fresh.closure.edges);

    // Repeating (16, 64) after natural exhaustion now hits warm cleanly.
    let r_wide_warm = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &wide_window,
            &mut wide_budget,
        )
        .expect("warm wide focus succeeds");
    assert!(r_wide_warm.hot_region_hit);
    assert_eq!(
        r_wide_warm.closure.core_classes,
        r_fresh.closure.core_classes
    );
    assert_eq!(
        r_wide_warm.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
    assert_eq!(r_wide_warm.closure.edges, r_fresh.closure.edges);

    // 2) Boundary-only cap growth on SamePackage: (1, 1) -> (1, 32).
    let same_pkg_small = FocusWindow {
        strategies: vec![FocusStrategy::SamePackage],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 1,
            max_depth: 1,
        },
        ..small_window
    };
    let same_pkg_wide = FocusWindow {
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        ..same_pkg_small.clone()
    };
    let mut sp_session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut sp_budget = bulk_budget(&[]).unwrap();
    let sp1 = sp_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &same_pkg_small,
            &mut sp_budget,
        )
        .expect("small SamePackage succeeds");
    assert_eq!(sp1.closure.boundary_classes.len(), 1);

    let sp2 = sp_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &same_pkg_wide,
            &mut sp_budget,
        )
        .expect("wide SamePackage succeeds");
    assert!(
        !sp2.hot_region_hit,
        "boundary cap growth (1, 1) -> (1, 32) must invalidate boundary-truncated SamePackage region"
    );
    let mut sp_fresh = FocusSession::new(env, FocusSessionConfig::default());
    let mut sp_fresh_budget = bulk_budget(&[]).unwrap();
    let sp_ref = sp_fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &same_pkg_wide,
            &mut sp_fresh_budget,
        )
        .expect("fresh wide SamePackage succeeds");
    assert!(sp_ref.closure.boundary_classes.len() >= 5);
    assert_eq!(
        sp2.closure.boundary_classes,
        sp_ref.closure.boundary_classes
    );
    assert_eq!(sp2.closure.edges, sp_ref.closure.edges);
}

#[test]
fn untruncated_small_closure_with_boundary_stays_warm_hit_on_larger_cap() {
    let scratch = ScratchDir::new("focus-untruncated-warm");
    let sources = [
        (
            "chain/C.java",
            "package chain;\npublic class C { public static int tail(int x) { return x + 1; } }\n",
        ),
        (
            "chain/B.java",
            "package chain;\npublic class B { public static int mid(int x) { return C.tail(x); } }\n",
        ),
        (
            "chain/A.java",
            "package chain;\npublic class A { public static int start(int x) { return B.mid(x); } }\n",
        ),
    ];
    let (jar, _) = compile_java17_to_jar(&scratch, "chain", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let base_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("chain/A"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 4,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let larger_window = FocusWindow {
        budget: FocusWindowBudget {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        ..base_window.clone()
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();
    let r1 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &base_window,
            &mut budget,
        )
        .expect("initial small closure focus succeeds");
    assert!(!r1.hot_region_hit);
    assert!(matches!(r1.execution, ExecutionReport::Complete { .. }));
    assert_eq!(r1.closure.core_classes.len(), 2, "core must hold A and B");
    assert_eq!(
        r1.closure.boundary_classes.len(),
        1,
        "depth-1 frontier must hold C on boundary"
    );

    let r2 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &larger_window,
            &mut budget,
        )
        .expect("larger cap focus succeeds");
    assert!(
        r2.hot_region_hit,
        "untruncated depth-1 closure with frontier boundary must stay warm hit under larger cap"
    );

    let mut fresh = FocusSession::new(env, FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh = fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &larger_window,
            &mut fresh_budget,
        )
        .expect("fresh larger cap focus succeeds");
    assert_eq!(r2.closure.core_classes, r_fresh.closure.core_classes);
    assert_eq!(
        r2.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
    assert_eq!(r2.closure.edges, r_fresh.closure.edges);
}

#[test]
fn shrinking_cap_obeys_smaller_budget_without_downgrading_warm_region() {
    let scratch = ScratchDir::new("focus-shrinking-cap");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let make_window = |max_core: usize, max_boundary: usize| FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: max_core,
            max_boundary_classes: max_boundary,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let w_full = make_window(16, 64);
    let w_tiny = make_window(1, 0);
    let w_mid = make_window(2, 1);

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    // 1) Full untruncated closure (16, 64).
    let r_full = session
        .focus(&engine, slice::from_ref(&snapshot), &w_full, &mut budget)
        .expect("full focus succeeds");
    assert!(!r_full.hot_region_hit);
    assert_eq!(r_full.closure.core_classes.len(), 4);
    assert!(!r_full.closure.boundary_classes.is_empty());

    // 2) Shrinking cap to (1, 0) must miss warm and match a fresh session with (1, 0).
    let r_tiny = session
        .focus(&engine, slice::from_ref(&snapshot), &w_tiny, &mut budget)
        .expect("tiny cap focus succeeds");
    assert!(
        !r_tiny.hot_region_hit,
        "shrinking cap (16, 64) -> (1, 0) must miss warm"
    );
    assert_eq!(r_tiny.closure.core_classes.len(), 1);
    assert!(r_tiny.closure.boundary_classes.is_empty());

    let mut fresh_tiny = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh_tiny = fresh_tiny
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &w_tiny,
            &mut fresh_budget,
        )
        .expect("fresh tiny focus succeeds");
    assert_eq!(
        r_tiny.closure.core_classes,
        r_fresh_tiny.closure.core_classes
    );
    assert_eq!(
        r_tiny.closure.boundary_classes,
        r_fresh_tiny.closure.boundary_classes
    );
    assert_eq!(r_tiny.closure.edges, r_fresh_tiny.closure.edges);

    // 3) Shrinking cap to (2, 1) must miss warm and match a fresh session with (2, 1).
    let r_mid = session
        .focus(&engine, slice::from_ref(&snapshot), &w_mid, &mut budget)
        .expect("mid cap focus succeeds");
    assert!(
        !r_mid.hot_region_hit,
        "shrinking cap (16, 64) -> (2, 1) must miss warm"
    );
    assert_eq!(r_mid.closure.core_classes.len(), 2);
    assert_eq!(r_mid.closure.boundary_classes.len(), 1);

    let mut fresh_mid = FocusSession::new(env, FocusSessionConfig::default());
    let r_fresh_mid = fresh_mid
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &w_mid,
            &mut fresh_budget,
        )
        .expect("fresh mid focus succeeds");
    assert_eq!(r_mid.closure.core_classes, r_fresh_mid.closure.core_classes);
    assert_eq!(
        r_mid.closure.boundary_classes,
        r_fresh_mid.closure.boundary_classes
    );
    assert_eq!(r_mid.closure.edges, r_fresh_mid.closure.edges);

    // 4) Returning to (16, 64) must STILL hit warm without having been downgraded by (1, 0)/(2, 1).
    let r_full_again = session
        .focus(&engine, slice::from_ref(&snapshot), &w_full, &mut budget)
        .expect("follow-up full focus succeeds");
    assert!(
        r_full_again.hot_region_hit,
        "shrinking sub-closures must not downgrade the superset warm region"
    );
    assert_eq!(
        r_full_again.closure.core_classes,
        r_full.closure.core_classes
    );
    assert_eq!(
        r_full_again.closure.boundary_classes,
        r_full.closure.boundary_classes
    );
    assert_eq!(r_full_again.closure.edges, r_full.closure.edges);
}

#[test]
fn orthogonal_direction_after_capped_run_does_not_erase_truncation() {
    let scratch = ScratchDir::new("focus-orthogonal-cap");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let out_small = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 0,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let in_small = FocusWindow {
        strategies: vec![FocusStrategy::IncomingRefs { depth: 1 }],
        ..out_small.clone()
    };
    let out_wide = FocusWindow {
        budget: FocusWindowBudget {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        ..out_small.clone()
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    let r1 = session
        .focus(&engine, slice::from_ref(&snapshot), &out_small, &mut budget)
        .expect("capped outgoing focus succeeds");
    assert!(!r1.hot_region_hit);
    assert_eq!(r1.closure.core_classes.len(), 1);

    let r2 = session
        .focus(&engine, slice::from_ref(&snapshot), &in_small, &mut budget)
        .expect("orthogonal incoming focus succeeds");
    assert!(!r2.hot_region_hit);

    let r3 = session
        .focus(&engine, slice::from_ref(&snapshot), &out_wide, &mut budget)
        .expect("wide outgoing focus succeeds");
    assert!(
        !r3.hot_region_hit,
        "orthogonal IncomingRefs run must not erase OutgoingCalls CappedAt(1) state"
    );

    let mut fresh = FocusSession::new(env, FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh = fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &out_wide,
            &mut fresh_budget,
        )
        .expect("fresh wide outgoing focus succeeds");
    assert_eq!(r3.closure.core_classes, r_fresh.closure.core_classes);
    assert_eq!(
        r3.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
    assert_eq!(r3.closure.edges, r_fresh.closure.edges);
}

#[test]
fn promoted_boundary_seed_after_capped_run_does_not_erase_truncation() {
    let scratch = ScratchDir::new("focus-promoted-cap");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let alpha_small = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let beta_wide = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Beta"),
        },
        budget: FocusWindowBudget {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        ..alpha_small.clone()
    };
    let alpha_wide = FocusWindow {
        budget: FocusWindowBudget {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        ..alpha_small.clone()
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    let r1 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &alpha_small,
            &mut budget,
        )
        .expect("capped Alpha focus succeeds");
    assert!(!r1.hot_region_hit);
    assert_eq!(r1.closure.core_classes.len(), 1);
    assert!(r1.closure.boundary_classes.len() >= 3);

    let r2 = session
        .focus(&engine, slice::from_ref(&snapshot), &beta_wide, &mut budget)
        .expect("promoted Beta focus succeeds");
    assert!(!r2.hot_region_hit);
    assert!(
        r2.promoted_from_boundary,
        "Beta must promote from Alpha's boundary into the same hot region"
    );
    assert_eq!(r2.closure.region_id, r1.closure.region_id);

    let r3 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &alpha_wide,
            &mut budget,
        )
        .expect("wide Alpha focus succeeds");
    assert!(
        !r3.hot_region_hit,
        "promoted Beta's uncapped run must not erase Alpha's prior CappedAt(1) state"
    );

    let mut fresh = FocusSession::new(env, FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh = fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &alpha_wide,
            &mut fresh_budget,
        )
        .expect("fresh wide Alpha focus succeeds");
    assert_eq!(r3.closure.core_classes, r_fresh.closure.core_classes);
    assert_eq!(
        r3.closure.boundary_classes,
        r_fresh.closure.boundary_classes
    );
    assert_eq!(r3.closure.edges, r_fresh.closure.edges);
}

#[test]
fn high_fan_in_incoming_refs_truncation_withholds_incoming_coverage() {
    let scratch = ScratchDir::new("focus-high-fan-in");
    let mut sources: Vec<(String, String)> = vec![(
        "fan/Target.java".into(),
        "package fan;\npublic class Target { public static int ping() { return 1; } }\n".into(),
    )];
    // 30 callers * 10 invocations each = 300 Invocation xref items (> 256 per-page cap).
    for idx in 0..30 {
        let mut body = String::from("int sum = 0;\n");
        for _ in 0..10 {
            body.push_str("        sum += Target.ping();\n");
        }
        body.push_str("        return sum;\n");
        sources.push((
            format!("fan/Caller{idx:02}.java"),
            format!(
                "package fan;\npublic class Caller{idx:02} {{\n    public static int run() {{\n        {body}    }}\n}}\n"
            ),
        ));
    }
    let refs: Vec<(&str, &str)> = sources
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let (jar, _) = compile_java17_to_jar(&scratch, "fan_in", &refs);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let inc_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("fan/Target"),
        },
        strategies: vec![FocusStrategy::IncomingRefs { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 64,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let mut session = FocusSession::new(env, FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();
    let r1 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &inc_window,
            &mut budget,
        )
        .expect("high-fan-in IncomingRefs succeeds");
    assert!(matches!(r1.execution, ExecutionReport::Complete { .. }));
    assert!(
        r1.closure.core_classes.len() < 31,
        "expected 256-item pagination cutoff before discovering all 30 callers, got {} core classes",
        r1.closure.core_classes.len()
    );
    assert!(
        !r1.closure.coverage_labels.iter().any(|l| l == "incoming"),
        "truncated IncomingRefs must NOT stamp incoming coverage: {:?}",
        r1.closure.coverage_labels
    );
    assert_eq!(
        r1.closure.coverage_bits & RegionCoverage::INCOMING.bits(),
        0,
        "INCOMING bit must remain unset when scan.has_more is true"
    );

    let r2 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &inc_window,
            &mut budget,
        )
        .expect("repeat high-fan-in IncomingRefs succeeds");
    assert!(
        !r2.hot_region_hit,
        "subsequent IncomingRefs must NOT false-hit warm after pagination truncation"
    );
    assert!(
        !r2.closure.coverage_labels.iter().any(|l| l == "incoming"),
        "repeated truncated IncomingRefs must still withhold incoming coverage: {:?}",
        r2.closure.coverage_labels
    );
}

#[test]
fn budget_interrupted_core_classes_recovery_never_pollutes_cache() {
    let scratch = ScratchDir::new("focus-interrupted-core-classes");
    let jar = build_multi_package_jar(&scratch);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    // Case A: single core class interrupted mid-recovery (`OperationOutcome::Performed` with
    // non-Complete execution and `declaration.is_some()`).
    let single_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::Hierarchy { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 8,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let mut session_a = FocusSession::new(env.clone(), FocusSessionConfig::default());
    // pkg/Alpha has 2 methods (<init> + entry); MethodBodies=1 stops mid-class_source!
    let mut tight_a =
        bulk_budget(&[BudgetOverride::MethodBodies { limit: 1 }]).expect("tight method_bodies");
    let r1_a = session_a
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &single_window,
            &mut tight_a,
        )
        .expect("interrupted CoreClasses returns partial report");
    assert!(
        !matches!(r1_a.execution, ExecutionReport::Complete { .. }),
        "expected non-Complete execution under MethodBodies=1, got {:?}",
        r1_a.execution
    );
    assert!(
        !r1_a
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "decompiled"),
        "interrupted CoreClasses must NOT stamp decompiled coverage: {:?}",
        r1_a.closure.coverage_labels
    );

    let mut full_a = bulk_budget(&[]).unwrap();
    let r2_a = session_a
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &single_window,
            &mut full_a,
        )
        .expect("full-budget CoreClasses retry succeeds");
    assert!(
        !r2_a.hot_region_hit,
        "retry after interrupted CoreClasses must NOT hit warm"
    );
    assert!(matches!(r2_a.execution, ExecutionReport::Complete { .. }));
    assert!(
        r2_a.closure
            .coverage_labels
            .iter()
            .any(|l| l == "decompiled"),
        "complete retry must stamp decompiled coverage: {:?}",
        r2_a.closure.coverage_labels
    );

    let mut fresh_a = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh_a = fresh_a
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &single_window,
            &mut fresh_budget,
        )
        .expect("fresh single CoreClasses succeeds");
    assert!(
        !r1_a.class_slices.is_empty(),
        "MethodBodies=1 on 2-method Alpha should return a partial Performed slice"
    );
    assert_ne!(
        r1_a.class_slices[0].text, r_fresh_a.class_slices[0].text,
        "partial class slice under tight budget must differ from complete fresh recovery"
    );
    assert_eq!(
        r2_a.class_slices, r_fresh_a.class_slices,
        "retry after interrupted class recovery must match fresh session byte-for-byte"
    );

    // Case B: multi-class core (Alpha, Beta, Gamma, Service) interrupted partway through classes.
    let multi_window = FocusWindow {
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        ..single_window
    };
    let mut session_b = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut tight_b =
        bulk_budget(&[BudgetOverride::MethodBodies { limit: 3 }]).expect("tight multi budget");
    let r1_b = session_b
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &multi_window,
            &mut tight_b,
        )
        .expect("interrupted multi CoreClasses returns partial report");
    assert!(
        !matches!(r1_b.execution, ExecutionReport::Complete { .. }),
        "expected non-Complete multi-class execution under MethodBodies=3, got {:?}",
        r1_b.execution
    );
    assert!(
        !r1_b
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "decompiled"),
        "interrupted multi CoreClasses must NOT stamp decompiled coverage: {:?}",
        r1_b.closure.coverage_labels
    );

    let mut full_b = bulk_budget(&[]).unwrap();
    let r2_b = session_b
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &multi_window,
            &mut full_b,
        )
        .expect("full-budget multi CoreClasses retry succeeds");
    assert!(!r2_b.hot_region_hit);
    assert!(matches!(r2_b.execution, ExecutionReport::Complete { .. }));
    assert!(
        r2_b.closure
            .coverage_labels
            .iter()
            .any(|l| l == "decompiled")
    );
    let mut fresh_b = FocusSession::new(env, FocusSessionConfig::default());
    let r_fresh_b = fresh_b
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &multi_window,
            &mut fresh_budget,
        )
        .expect("fresh multi CoreClasses succeeds");
    assert_eq!(r2_b.class_slices.len(), 4);
    assert_eq!(r2_b.class_slices, r_fresh_b.class_slices);
}

#[test]
fn budget_interrupted_core_methods_only_recovery_merges_execution_and_never_pollutes_cache() {
    let scratch = ScratchDir::new("focus-interrupted-core-methods");
    let src = r#"package win;
public class TargetMethods {
    public static int compute(int x) {
        int acc = 0;
        for (int i = 0; i < x; i++) {
            if ((i & 1) == 0) {
                acc += i * 3 + 1;
            } else {
                acc -= i;
            }
        }
        return acc;
    }
    public static int helper(int y) {
        return y + 1;
    }
}
"#;
    let (jar, _) = compile_java17_to_jar(&scratch, "win", &[("win/TargetMethods.java", src)]);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let method_window = FocusWindow {
        seed: FocusSeed::Method {
            owner: JvmBytes::from_unicode("win/TargetMethods"),
            name: JvmBytes::from_unicode("compute"),
            descriptor: Some(JvmBytes::from_unicode("(I)I")),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 2,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreMethodsOnly,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    // Test both analysis-phase stop (`AnalysisSteps=1`) and recovery-emission stop (`OutputBytes=1`).
    for (label, tight_override, expected_dim) in [
        (
            "analysis_steps=1",
            BudgetOverride::AnalysisSteps { limit: 1 },
            BudgetDimension::AnalysisSteps,
        ),
        (
            "output_bytes=1",
            BudgetOverride::OutputBytes { limit: 1 },
            BudgetDimension::OutputBytes,
        ),
    ] {
        let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
        let mut tight = bulk_budget(&[tight_override]).expect("tight method budget");
        let r1 = session
            .focus(
                &engine,
                slice::from_ref(&snapshot),
                &method_window,
                &mut tight,
            )
            .expect("interrupted CoreMethodsOnly returns partial report");
        assert!(
            matches!(
                r1.execution,
                ExecutionReport::Partial {
                    reason: TerminationReason::BudgetExceeded { dimension },
                    ..
                } if dimension == expected_dim
            ),
            "{label}: interrupted CoreMethodsOnly MUST merge analysis/recovery execution as Partial({expected_dim:?}), got {:?}",
            r1.execution
        );
        assert!(
            !r1.closure.coverage_labels.iter().any(|l| l == "decompiled"),
            "{label}: interrupted CoreMethodsOnly must NOT stamp decompiled: {:?}",
            r1.closure.coverage_labels
        );

        let mut full = bulk_budget(&[]).unwrap();
        let r2 = session
            .focus(
                &engine,
                slice::from_ref(&snapshot),
                &method_window,
                &mut full,
            )
            .expect("full-budget CoreMethodsOnly retry succeeds");
        assert!(
            !r2.hot_region_hit,
            "{label}: retry after interrupted CoreMethodsOnly must NOT hit warm"
        );
        assert!(
            matches!(r2.execution, ExecutionReport::Complete { .. }),
            "{label}: full retry must be Complete, got {:?}",
            r2.execution
        );
        assert!(
            r2.closure.coverage_labels.iter().any(|l| l == "decompiled"),
            "{label}: full retry must stamp decompiled: {:?}",
            r2.closure.coverage_labels
        );
        assert_eq!(r2.method_slices.len(), 1);
        assert_eq!(r2.method_slices[0].name, "compute");

        // Compare directly against Engine::recover_method for exact output equivalence.
        let resolved_env = env.build(slice::from_ref(&snapshot)).unwrap();
        let direct_req = MethodAnalysisRequest {
            environment: resolved_env,
            method: r2.method_slices[0].method.clone(),
            stages: AnalysisStage::ALL.to_vec(),
        };
        let mut direct_budget = task_budget(&[]).unwrap();
        let direct = engine
            .recover_method(
                slice::from_ref(&snapshot),
                SourceTarget::JAVA_17,
                &direct_req,
                &mut direct_budget,
            )
            .expect("direct Engine::recover_method succeeds");
        assert!(matches!(
            direct.analysis().execution,
            ExecutionReport::Complete { .. }
        ));
        assert!(matches!(
            direct.recovery().execution,
            ExecutionReport::Complete { .. }
        ));
        assert_eq!(
            r2.method_slices[0].text,
            direct.recovery().text,
            "{label}: retry after interrupted method recovery must match direct Engine::recover_method"
        );
    }

    // Missing cached headers (`max_header_entries = 1` across multi-class core) must treat
    // CoreMethodsOnly fast path as a warm miss instead of returning a truncated method list.
    let multi_jar = build_multi_package_jar(&scratch);
    let multi_snap = open_snapshot(multi_jar);
    let multi_env = plain_jar_env(&multi_snap, 17);
    let mut small_header_session = FocusSession::new(
        multi_env,
        FocusSessionConfig {
            max_header_entries: 1,
            ..FocusSessionConfig::default()
        },
    );
    let multi_methods_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("pkg/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 32,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreMethodsOnly,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let mut b1 = bulk_budget(&[]).unwrap();
    let m1 = small_header_session
        .focus(
            &engine,
            slice::from_ref(&multi_snap),
            &multi_methods_window,
            &mut b1,
        )
        .expect("initial multi-class CoreMethodsOnly succeeds");
    assert_eq!(m1.closure.core_classes.len(), 4);
    assert!(m1.method_slices.len() >= 4);

    let mut b2 = bulk_budget(&[]).unwrap();
    let m2 = small_header_session
        .focus(
            &engine,
            slice::from_ref(&multi_snap),
            &multi_methods_window,
            &mut b2,
        )
        .expect("repeat multi-class CoreMethodsOnly succeeds");
    assert!(
        !m2.hot_region_hit,
        "missing core class headers in session cache must cause warm miss for CoreMethodsOnly"
    );
    assert_eq!(
        m2.method_slices, m1.method_slices,
        "warm miss must still deliver the complete method slice set for all 4 core classes"
    );
}

#[test]
fn cyclic_seed_merge_never_erases_prior_seed_cap_on_promotion_or_same_core() {
    let scratch = ScratchDir::new("focus-cyclic-seed-cap");
    let sources = [
        (
            "cyc/Gamma.java",
            "package cyc;\npublic class Gamma { public static int g(int x) { return x + 1; } }\n",
        ),
        (
            "cyc/Delta.java",
            "package cyc;\npublic class Delta { public static int d(int x) { return x + 2; } }\n",
        ),
        (
            "cyc/Beta.java",
            "package cyc;\npublic class Beta {\n    public static int ping(int x) { return x > 0 ? Alpha.entry(0) : 7; }\n}\n",
        ),
        (
            "cyc/Alpha.java",
            "package cyc;\npublic class Alpha {\n    public static int entry(int x) { return Beta.ping(x) + Gamma.g(x) + Delta.d(x); }\n}\n",
        ),
    ];
    let (jar, _) = compile_java17_to_jar(&scratch, "cyclic", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let make_window = |name: &str, max_core: usize| FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode(name),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: max_core,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    let alpha_cap1 = make_window("cyc/Alpha", 1);
    let alpha_cap2 = make_window("cyc/Alpha", 2);
    let beta_cap16 = make_window("cyc/Beta", 16);
    let alpha_cap16 = make_window("cyc/Alpha", 16);

    let mut fresh = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh_alpha = fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &alpha_cap16,
            &mut fresh_budget,
        )
        .expect("fresh wide Alpha focus succeeds");
    assert_eq!(
        r_fresh_alpha.closure.core_classes.len(),
        4,
        "Alpha OutgoingCalls(1) cap 16 must include Alpha, Beta, Gamma, Delta in core"
    );

    // Variant 1: Cyclic boundary promotion — Alpha (1, 64) -> Beta (16, 64) -> Alpha (16, 64).
    // Beta pulls Alpha into core at depth 1 (prev_core ⊂ new_core), but must NOT erase Alpha's CappedAt(1)!
    let mut session1 = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut b1 = bulk_budget(&[]).unwrap();
    let v1_r1 = session1
        .focus(&engine, slice::from_ref(&snapshot), &alpha_cap1, &mut b1)
        .expect("v1 capped Alpha focus succeeds");
    assert!(!v1_r1.hot_region_hit);
    assert_eq!(v1_r1.closure.core_classes.len(), 1);
    assert_eq!(v1_r1.closure.boundary_classes.len(), 3);

    let v1_r2 = session1
        .focus(&engine, slice::from_ref(&snapshot), &beta_cap16, &mut b1)
        .expect("v1 Beta focus succeeds");
    assert!(!v1_r2.hot_region_hit);
    assert!(v1_r2.promoted_from_boundary);
    assert_eq!(v1_r2.closure.region_id, v1_r1.closure.region_id);
    assert_eq!(
        v1_r2.closure.core_classes.len(),
        2,
        "Beta depth-1 pulls Alpha into core"
    );
    assert!(
        v1_r2
            .closure
            .core_classes
            .contains(&v1_r1.closure.core_classes[0]),
        "Beta must have pulled Alpha into its depth-1 core"
    );

    let v1_r3 = session1
        .focus(&engine, slice::from_ref(&snapshot), &alpha_cap16, &mut b1)
        .expect("v1 wide Alpha focus succeeds");
    assert!(
        !v1_r3.hot_region_hit,
        "cyclic Beta pulling Alpha in at depth 1 must NOT erase Alpha's CappedAt(1)"
    );
    assert_eq!(
        v1_r3.closure.core_classes,
        r_fresh_alpha.closure.core_classes
    );
    assert_eq!(
        v1_r3.closure.boundary_classes,
        r_fresh_alpha.closure.boundary_classes
    );
    assert_eq!(v1_r3.closure.edges, r_fresh_alpha.closure.edges);

    // Variant 2: Same-core re-run from Beta — Alpha (2, 64) -> Beta (16, 64) -> Alpha (16, 64).
    // Alpha cap 2 yields core {Alpha, Beta}; Beta cap 16 yields the EXACT SAME core {Alpha, Beta}
    // but from a different seed, so it must NOT join away Alpha's CappedAt(2)!
    let mut session2 = FocusSession::new(env, FocusSessionConfig::default());
    let mut b2 = bulk_budget(&[]).unwrap();
    let v2_r1 = session2
        .focus(&engine, slice::from_ref(&snapshot), &alpha_cap2, &mut b2)
        .expect("v2 cap-2 Alpha focus succeeds");
    assert!(!v2_r1.hot_region_hit);
    assert_eq!(v2_r1.closure.core_classes.len(), 2);
    assert_eq!(v2_r1.closure.boundary_classes.len(), 2);

    let v2_r2 = session2
        .focus(&engine, slice::from_ref(&snapshot), &beta_cap16, &mut b2)
        .expect("v2 Beta focus succeeds");
    assert!(!v2_r2.hot_region_hit);
    assert_eq!(
        v2_r2.closure.core_classes, v2_r1.closure.core_classes,
        "Beta cap 16 must exercise the exact same-core ({{Alpha, Beta}}) merge path"
    );

    let v2_r3 = session2
        .focus(&engine, slice::from_ref(&snapshot), &alpha_cap16, &mut b2)
        .expect("v2 wide Alpha focus succeeds");
    assert!(
        !v2_r3.hot_region_hit,
        "same-core Beta re-run must NOT join away Alpha's CappedAt(2)"
    );
    assert_eq!(
        v2_r3.closure.core_classes,
        r_fresh_alpha.closure.core_classes
    );
    assert_eq!(
        v2_r3.closure.boundary_classes,
        r_fresh_alpha.closure.boundary_classes
    );
    assert_eq!(v2_r3.closure.edges, r_fresh_alpha.closure.edges);
}

#[test]
fn budget_stopped_expansion_does_not_corrupt_existing_warm_region() {
    let scratch = ScratchDir::new("focus-stopped-expansion-corrupt");
    let sources = [
        (
            "deep/D.java",
            "package deep;\npublic class D { public static int d(int x) { return x + 1; } }\n",
        ),
        (
            "deep/E.java",
            "package deep;\npublic class E { public static int e(int x) { return x + 2; } }\n",
        ),
        (
            "deep/C.java",
            "package deep;\npublic class C { public static int c(int x) { return D.d(x) + E.e(x); } }\n",
        ),
        (
            "deep/B.java",
            "package deep;\npublic class B { public static int b(int x) { return C.c(x); } }\n",
        ),
        (
            "deep/A.java",
            "package deep;\npublic class A { public static int a(int x) { return B.b(x); } }\n",
        ),
    ];
    let (jar, _) = compile_java17_to_jar(&scratch, "deep_chain", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let a_depth1 = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("deep/A"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let a_depth2 = FocusWindow {
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 2 }],
        budget: FocusWindowBudget {
            max_core_classes: 16,
            max_boundary_classes: 64,
            max_depth: 2,
        },
        ..a_depth1.clone()
    };
    let c_depth1 = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("deep/C"),
        },
        ..a_depth1.clone()
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut full_budget = bulk_budget(&[]).unwrap();

    // Run 1: Establish clean Exhausted warm region hr_0 with core={A, B}, boundary={C}.
    let r1 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &a_depth1,
            &mut full_budget,
        )
        .expect("initial depth-1 focus succeeds");
    assert!(!r1.hot_region_hit);
    assert!(matches!(r1.execution, ExecutionReport::Complete { .. }));
    assert_eq!(r1.closure.core_classes.len(), 2, "core must hold A and B");
    assert_eq!(r1.closure.boundary_classes.len(), 1, "boundary must hold C");
    let c_def = r1.closure.boundary_classes[0].clone();

    // Run 2: Depth-2 expansion from A under tight ClassHeaders=1 stops mid-C (after confirming D,
    // before E). Must NOT mutate hr_0!
    let mut tight_budget =
        bulk_budget(&[BudgetOverride::ClassHeaders { limit: 1 }]).expect("tight class_headers");
    let r2 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &a_depth2,
            &mut tight_budget,
        )
        .expect("stopped depth-2 focus returns partial report");
    assert!(
        matches!(
            r2.execution,
            ExecutionReport::Partial {
                reason: TerminationReason::BudgetExceeded {
                    dimension: BudgetDimension::ClassHeaders,
                },
                ..
            }
        ),
        "expected BudgetExceeded(ClassHeaders) mid-C, got {:?}",
        r2.execution
    );
    assert!(
        r2.closure.region_id.is_none(),
        "stopped expansion must not observe/mutate hot-region state"
    );
    let c_hit_after_stop = session
        .tracker()
        .boundary_hit(&c_def)
        .expect("C still sits on hr_0 boundary");
    assert!(
        !c_hit_after_stop.in_core,
        "stopped depth-2 expansion must NOT promote half-expanded C into hr_0 core"
    );

    // Run 3b: Depth-1 focus on A must still hit intact hr_0 with {A, B} + {C} (NOT {A, B, C} + {D}).
    let r3b = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &a_depth1,
            &mut full_budget,
        )
        .expect("follow-up depth-1 focus on A succeeds");
    assert!(
        r3b.hot_region_hit,
        "intact hr_0 must remain a warm hit for A depth-1"
    );
    assert_eq!(r3b.closure.core_classes, r1.closure.core_classes);
    assert_eq!(r3b.closure.boundary_classes, r1.closure.boundary_classes);
    assert_eq!(r3b.closure.edges, r1.closure.edges);

    // Run 3a: Depth-1 focus on C must miss warm, promote C, and match fresh session ({C, D, E}).
    let r3a = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &c_depth1,
            &mut full_budget,
        )
        .expect("depth-1 focus on C succeeds");
    assert!(
        !r3a.hot_region_hit,
        "half-expanded C from stopped Run 2 must NOT cause a false warm hit"
    );
    assert!(r3a.promoted_from_boundary);
    assert_eq!(r3a.closure.core_classes.len(), 3, "core must hold C, D, E");

    let mut fresh = FocusSession::new(env, FocusSessionConfig::default());
    let mut fresh_budget = bulk_budget(&[]).unwrap();
    let r_fresh_c = fresh
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &c_depth1,
            &mut fresh_budget,
        )
        .expect("fresh depth-1 focus on C succeeds");
    assert_eq!(r3a.closure.core_classes, r_fresh_c.closure.core_classes);
    assert_eq!(
        r3a.closure.boundary_classes,
        r_fresh_c.closure.boundary_classes
    );
    assert_eq!(r3a.closure.edges, r_fresh_c.closure.edges);
}

#[test]
fn same_class_and_external_symbols_self_contained_method_and_opt_in_default() {
    let scratch = ScratchDir::new("focus-same-class-ext");
    let src = r#"package sc;
public class SelfContained {
    private int counter;
    private static int staticTag = 7;

    public String process(int n) {
        this.counter = helper(n) + staticTag;
        StringBuilder sb = new StringBuilder();
        sb.append(this.counter);
        sb.append(':');
        sb.append(Integer.toHexString(n));
        return sb.toString();
    }

    private int helper(int x) {
        return x * 2 + staticTag;
    }

    public int siblingOnly(int v) {
        siblingHelper();
        return Math.abs(v);
    }

    private void siblingHelper() {}
}
"#;
    let (jar, _) = compile_java17_to_jar(&scratch, "sc", &[("sc/SelfContained.java", src)]);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    // 1) Opt-in ONLY `[SameClassRefs, ExternalSymbols]` (WITHOUT `OutgoingCalls`) on a specific method.
    let method_seed = FocusSeed::Method {
        owner: JvmBytes::from_unicode("sc/SelfContained"),
        name: JvmBytes::from_unicode("process"),
        descriptor: Some(JvmBytes::from_unicode("(I)Ljava/lang/String;")),
    };
    let opt_in_only = FocusWindow {
        seed: method_seed.clone(),
        strategies: vec![FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();
    let r_opt = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &opt_in_only,
            &mut budget,
        )
        .expect("opt-in only focus succeeds");
    assert!(matches!(r_opt.execution, ExecutionReport::Complete { .. }));
    assert_eq!(r_opt.closure.core_classes.len(), 1);
    assert!(r_opt.closure.boundary_classes.is_empty());

    let self_def = &r_opt.closure.core_classes[0];
    // Deterministic deduplicated order for both edges and external symbols.
    assert!(
        r_opt.closure.edges.windows(2).all(|w| w[0] < w[1]),
        "edges must be strictly sorted and deduplicated: {:?}",
        r_opt.closure.edges
    );
    assert!(
        r_opt
            .closure
            .external_symbols
            .windows(2)
            .all(|w| w[0] < w[1]),
        "external_symbols must be strictly sorted and deduplicated: {:?}",
        r_opt.closure.external_symbols
    );

    // Same-class Calls & ReferencesField edges exist for `process`, with NO ReferencesType self-loop
    // and NO sibling method leaks.
    assert!(
        r_opt.closure.edges.iter().any(|e| {
            e.from == *self_def
                && e.to == *self_def
                && e.kind == FocusEdgeKind::Calls
                && e.member.as_deref() == Some("helper:(I)I")
        }),
        "expected same-class call edge to helper:(I)I, got {:?}",
        r_opt.closure.edges
    );
    assert!(
        r_opt.closure.edges.iter().any(|e| {
            e.from == *self_def
                && e.to == *self_def
                && e.kind == FocusEdgeKind::ReferencesField
                && e.member.as_deref() == Some("counter:I")
        }),
        "expected same-class field edge to counter:I, got {:?}",
        r_opt.closure.edges
    );
    assert!(
        r_opt.closure.edges.iter().any(|e| {
            e.from == *self_def
                && e.to == *self_def
                && e.kind == FocusEdgeKind::ReferencesField
                && e.member.as_deref() == Some("staticTag:I")
        }),
        "expected same-class field edge to staticTag:I, got {:?}",
        r_opt.closure.edges
    );
    assert!(
        !r_opt
            .closure
            .edges
            .iter()
            .any(|e| e.from == e.to && e.kind == FocusEdgeKind::ReferencesType),
        "SameClassRefs must NOT generate meaningless ReferencesType self-loops: {:?}",
        r_opt.closure.edges
    );
    assert!(
        !r_opt
            .closure
            .edges
            .iter()
            .any(|e| e.member.as_deref() == Some("siblingHelper:()V")),
        "method-windowed SameClassRefs must NOT leak sibling method edges: {:?}",
        r_opt.closure.edges
    );

    // External symbols include StringBuilder + Integer, exclude snapshot-internal SelfContained and
    // sibling-only Math.
    assert!(
        r_opt.closure.external_symbols.iter().any(|s| {
            s.from == *self_def
                && s.target_class == "java/lang/StringBuilder"
                && s.kind == FocusEdgeKind::Calls
                && s.member.as_deref() == Some("toString:()Ljava/lang/String;")
        }),
        "expected StringBuilder.toString external symbol, got {:?}",
        r_opt.closure.external_symbols
    );
    assert!(
        r_opt.closure.external_symbols.iter().any(|s| {
            s.from == *self_def
                && s.target_class == "java/lang/Integer"
                && s.kind == FocusEdgeKind::Calls
                && s.member.as_deref() == Some("toHexString:(I)Ljava/lang/String;")
        }),
        "expected Integer.toHexString external symbol, got {:?}",
        r_opt.closure.external_symbols
    );
    assert!(
        !r_opt
            .closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "sc/SelfContained" || s.target_class == "java/lang/Math"),
        "external_symbols must exclude in-snapshot classes and sibling-only externals: {:?}",
        r_opt.closure.external_symbols
    );

    // 2) Combining `[OutgoingCalls(1), SameClassRefs, ExternalSymbols]` decodes the method once and
    //    produces identical edges & external symbols while charging the exact same class/bytecode reads.
    let combined = FocusWindow {
        strategies: vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
            FocusStrategy::ExternalSymbols,
        ],
        ..opt_in_only.clone()
    };
    let outgoing_only = FocusWindow {
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        ..opt_in_only.clone()
    };
    let mut s_comb = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut b_comb = bulk_budget(&[]).unwrap();
    let r_comb = s_comb
        .focus(&engine, slice::from_ref(&snapshot), &combined, &mut b_comb)
        .expect("combined focus succeeds");
    assert_eq!(r_comb.closure.edges, r_opt.closure.edges);
    assert_eq!(
        r_comb.closure.external_symbols,
        r_opt.closure.external_symbols
    );

    let mut s_out = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut b_out = bulk_budget(&[]).unwrap();
    let r_out = s_out
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &outgoing_only,
            &mut b_out,
        )
        .expect("outgoing-only focus succeeds");
    assert_eq!(
        b_comb.usage().class_headers,
        b_out.usage().class_headers,
        "merged scan must not re-read headers"
    );
    assert_eq!(
        b_comb.usage().class_bytes,
        b_out.usage().class_bytes,
        "merged scan must decode the focused method only once"
    );
    assert!(b_comb.usage().code_bytes > 0);
    assert_eq!(
        b_comb.usage().code_bytes,
        b_out.usage().code_bytes,
        "merged scan must decode the focused method's bytecode only once"
    );
    assert!(
        r_out.closure.edges.is_empty(),
        "default OutgoingCalls must exclude same-class self-edges: {:?}",
        r_out.closure.edges
    );
    assert!(
        r_out.closure.external_symbols.is_empty(),
        "default OutgoingCalls must leave external_symbols empty: {:?}",
        r_out.closure.external_symbols
    );

    // 3) Default class-level foreground strategy has zero self-edges, empty external_symbols, and
    //    no opt-in coverage labels.
    let mut s_def = FocusSession::new(env, FocusSessionConfig::default());
    let mut b_def = bulk_budget(&[]).unwrap();
    let fg = FocusWindow::foreground(
        FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("sc/SelfContained"),
        },
        SourceTarget::JAVA_17,
    );
    let r_def = s_def
        .focus(&engine, slice::from_ref(&snapshot), &fg, &mut b_def)
        .expect("default foreground focus succeeds");
    assert!(
        !r_def.closure.edges.iter().any(|e| e.from == e.to),
        "default foreground must not include self-edges"
    );
    assert!(r_def.closure.external_symbols.is_empty());
    assert!(
        !r_def
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_class_refs" || l == "external_symbols"),
        "{:?}",
        r_def.closure.coverage_labels
    );
}

#[test]
fn warm_region_built_without_opt_in_strategies_misses_and_backfills_on_opt_in() {
    let scratch = ScratchDir::new("focus-backfill-opt-in");
    let sources = [
        (
            "bf/Alpha.java",
            r#"package bf;
public class Alpha {
    private int count;
    public String run(int x) {
        this.count = localStep(x);
        return Dep.format(this.count) + Integer.toString(x);
    }
    private int localStep(int x) { return x + 1; }
}
"#,
        ),
        (
            "bf/Dep.java",
            r#"package bf;
public class Dep {
    private static String prefix = "v:";
    public static String format(int n) {
        return prefix + innerFormat(n);
    }
    private static String innerFormat(int n) {
        return Long.toHexString(n);
    }
}
"#,
        ),
    ];
    let (jar, _) = compile_java17_to_jar(&scratch, "bf", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let base_window = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("bf/Alpha"),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 8,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let with_same = FocusWindow {
        strategies: vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
        ],
        ..base_window.clone()
    };
    let with_both = FocusWindow {
        strategies: vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
            FocusStrategy::ExternalSymbols,
        ],
        ..base_window.clone()
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    // 1) Warm region built with default OutgoingCalls(1) only.
    let r1 = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &base_window,
            &mut budget,
        )
        .expect("default warm-up succeeds");
    assert!(!r1.hot_region_hit);
    assert!(!r1.closure.edges.iter().any(|e| e.from == e.to));
    assert!(r1.closure.external_symbols.is_empty());

    // 2) Adding SameClassRefs MUST NOT falsely hit the old region and MUST match a cold start.
    let r2 = session
        .focus(&engine, slice::from_ref(&snapshot), &with_same, &mut budget)
        .expect("SameClassRefs backfill succeeds");
    assert!(
        !r2.hot_region_hit,
        "SameClassRefs must NOT falsely hit a warm region lacking SAME_CLASS_REFS coverage"
    );
    assert!(
        r2.closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_class_refs")
    );
    assert!(
        !r2.closure
            .coverage_labels
            .iter()
            .any(|l| l == "external_symbols")
    );

    let mut cold_same_session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut cold_budget = bulk_budget(&[]).unwrap();
    let cold_same = cold_same_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &with_same,
            &mut cold_budget,
        )
        .expect("cold SameClassRefs succeeds");
    assert_eq!(r2.closure.core_classes, cold_same.closure.core_classes);
    assert_eq!(
        r2.closure.boundary_classes,
        cold_same.closure.boundary_classes
    );
    assert_eq!(r2.closure.edges, cold_same.closure.edges);
    assert_eq!(
        r2.closure.external_symbols,
        cold_same.closure.external_symbols
    );
    assert!(r2.closure.edges.iter().any(|e| e.from == e.to));

    // Repeating SameClassRefs now hits warm.
    let r2_warm = session
        .focus(&engine, slice::from_ref(&snapshot), &with_same, &mut budget)
        .expect("warm SameClassRefs succeeds");
    assert!(r2_warm.hot_region_hit);
    assert_eq!(r2_warm.closure.edges, cold_same.closure.edges);

    // 3) Adding ExternalSymbols MUST miss and backfill identically to cold start.
    let r3 = session
        .focus(&engine, slice::from_ref(&snapshot), &with_both, &mut budget)
        .expect("ExternalSymbols backfill succeeds");
    assert!(
        !r3.hot_region_hit,
        "ExternalSymbols must NOT falsely hit a warm region lacking EXTERNAL_SYMBOLS coverage"
    );
    assert!(
        r3.closure
            .coverage_labels
            .iter()
            .any(|l| l == "external_symbols")
    );

    let mut cold_both_session = FocusSession::new(env, FocusSessionConfig::default());
    let mut cold_budget2 = bulk_budget(&[]).unwrap();
    let cold_both = cold_both_session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &with_both,
            &mut cold_budget2,
        )
        .expect("cold SameClassRefs+ExternalSymbols succeeds");
    assert_eq!(r3.closure.core_classes, cold_both.closure.core_classes);
    assert_eq!(
        r3.closure.boundary_classes,
        cold_both.closure.boundary_classes
    );
    assert_eq!(r3.closure.edges, cold_both.closure.edges);
    assert_eq!(
        r3.closure.external_symbols,
        cold_both.closure.external_symbols
    );
    assert!(
        r3.closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/Integer")
    );
    assert!(
        r3.closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/Long")
    );

    let r3_warm = session
        .focus(&engine, slice::from_ref(&snapshot), &with_both, &mut budget)
        .expect("warm both succeeds");
    assert!(r3_warm.hot_region_hit);
    assert_eq!(r3_warm.closure.edges, cold_both.closure.edges);
    assert_eq!(
        r3_warm.closure.external_symbols,
        cold_both.closure.external_symbols
    );
}

#[test]
fn method_and_class_seeds_maintain_bidirectional_isolation_for_opt_in_layers() {
    let scratch = ScratchDir::new("focus-method-class-isolation");
    let src = r#"package iso;
public class DualMethod {
    private int f1;
    private int f2;

    public String m1(int x) {
        this.f1 = helper1(x);
        return new StringBuilder().append(this.f1).toString();
    }

    public int m2(int y) {
        this.f2 = helper2(y);
        return Math.max(this.f2, y);
    }

    private int helper1(int a) { return a + 1; }
    private int helper2(int b) { return b * 2; }
}
"#;
    let (jar, _) = compile_java17_to_jar(&scratch, "iso", &[("iso/DualMethod.java", src)]);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let mk_method = |name: &str, desc: &str, strategies: Vec<FocusStrategy>| FocusWindow {
        seed: FocusSeed::Method {
            owner: JvmBytes::from_unicode("iso/DualMethod"),
            name: JvmBytes::from_unicode(name),
            descriptor: Some(JvmBytes::from_unicode(desc)),
        },
        strategies,
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let class_win = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("iso/DualMethod"),
        },
        strategies: vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
            FocusStrategy::ExternalSymbols,
        ],
        budget: FocusWindowBudget {
            max_core_classes: 4,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };

    // Direction 1: Method(m1) -> Method(m2) & Method(m1) -> Class(DualMethod)
    let mut s1 = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut b1 = bulk_budget(&[]).unwrap();
    let m1_win = mk_method(
        "m1",
        "(I)Ljava/lang/String;",
        vec![FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
    );
    let m2_win = mk_method(
        "m2",
        "(I)I",
        vec![FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
    );

    let r_m1 = s1
        .focus(&engine, slice::from_ref(&snapshot), &m1_win, &mut b1)
        .expect("m1 focus succeeds");
    assert!(!r_m1.hot_region_hit);
    assert!(
        r_m1.closure
            .edges
            .iter()
            .any(|e| e.member.as_deref() == Some("helper1:(I)I"))
    );
    assert!(
        !r_m1
            .closure
            .edges
            .iter()
            .any(|e| e.member.as_deref() == Some("helper2:(I)I"))
    );
    assert!(
        r_m1.closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/StringBuilder")
    );
    assert!(
        !r_m1
            .closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/Math")
    );
    // Tracker must NOT mark class-level same_class_refs or external_symbols coverage from a method seed.
    let def = &r_m1.closure.core_classes[0];
    if let Some(hit) = s1.tracker().boundary_hit(def) {
        assert!(!hit.coverage.contains(RegionCoverage::SAME_CLASS_REFS));
        assert!(!hit.coverage.contains(RegionCoverage::EXTERNAL_SYMBOLS));
    }

    // Querying sibling Method(m2) must NOT falsely warm-hit or leak m1's edges/symbols.
    let r_m2 = s1
        .focus(&engine, slice::from_ref(&snapshot), &m2_win, &mut b1)
        .expect("m2 focus succeeds");
    assert!(!r_m2.hot_region_hit);
    assert!(
        r_m2.closure
            .edges
            .iter()
            .any(|e| e.member.as_deref() == Some("helper2:(I)I"))
    );
    assert!(
        !r_m2
            .closure
            .edges
            .iter()
            .any(|e| e.member.as_deref() == Some("helper1:(I)I"))
    );
    assert!(
        r_m2.closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/Math")
    );
    assert!(
        !r_m2
            .closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/StringBuilder")
    );

    // Querying Class(DualMethod) after Method seeds must NOT falsely warm-hit; it must scan the whole class.
    let class_opt_only = FocusWindow {
        strategies: vec![FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
        ..class_win.clone()
    };
    let r_cls_after_m = s1
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &class_opt_only,
            &mut b1,
        )
        .expect("class focus after method seeds succeeds");
    assert!(
        !r_cls_after_m.hot_region_hit,
        "Class query must NOT falsely warm-hit after method-scoped SameClassRefs/ExternalSymbols"
    );
    assert!(
        r_cls_after_m
            .closure
            .edges
            .iter()
            .any(|e| e.member.as_deref() == Some("helper1:(I)I"))
            && r_cls_after_m
                .closure
                .edges
                .iter()
                .any(|e| e.member.as_deref() == Some("helper2:(I)I"))
    );
    assert!(
        r_cls_after_m
            .closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/StringBuilder")
            && r_cls_after_m
                .closure
                .external_symbols
                .iter()
                .any(|s| s.target_class == "java/lang/Math")
    );

    // Direction 2: Class(DualMethod) -> Method(m1) must NOT leak m2's edges or external symbols!
    let mut s2 = FocusSession::new(env, FocusSessionConfig::default());
    let mut b2 = bulk_budget(&[]).unwrap();
    let r_cls = s2
        .focus(&engine, slice::from_ref(&snapshot), &class_win, &mut b2)
        .expect("class warm-up succeeds");
    assert!(!r_cls.hot_region_hit);
    assert!(
        r_cls
            .closure
            .edges
            .iter()
            .any(|e| e.member.as_deref() == Some("helper2:(I)I"))
    );
    assert!(
        r_cls
            .closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/Math")
    );

    for strats in [
        vec![FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
        vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
            FocusStrategy::ExternalSymbols,
        ],
    ] {
        let win = mk_method("m1", "(I)Ljava/lang/String;", strats);
        let r_m1_after_cls = s2
            .focus(&engine, slice::from_ref(&snapshot), &win, &mut b2)
            .expect("m1 after class warm-up succeeds");
        assert!(
            !r_m1_after_cls.hot_region_hit,
            "Method query must bypass class-level hot region to avoid leaking sibling method edges/symbols"
        );
        assert_eq!(r_m1_after_cls.closure.edges, r_m1.closure.edges);
        assert_eq!(
            r_m1_after_cls.closure.external_symbols,
            r_m1.closure.external_symbols
        );
        assert!(
            !r_m1_after_cls
                .closure
                .edges
                .iter()
                .any(|e| e.member.as_deref() == Some("helper2:(I)I")
                    || e.member.as_deref() == Some("f2:I")),
            "m2 edges leaked into m1: {:?}",
            r_m1_after_cls.closure.edges
        );
        assert!(
            !r_m1_after_cls
                .closure
                .external_symbols
                .iter()
                .any(|s| s.target_class == "java/lang/Math"),
            "m2 external symbols leaked into m1: {:?}",
            r_m1_after_cls.closure.external_symbols
        );
    }

    // Original class-level warm region must stay intact and still warm-hit for the class query.
    let r_cls_warm = s2
        .focus(&engine, slice::from_ref(&snapshot), &class_win, &mut b2)
        .expect("class warm hit still intact");
    assert!(r_cls_warm.hot_region_hit);
    assert_eq!(r_cls_warm.closure.edges, r_cls.closure.edges);
    assert_eq!(
        r_cls_warm.closure.external_symbols,
        r_cls.closure.external_symbols
    );
}

#[test]
fn core_expansion_invalidates_all_core_same_class_and_external_coverage() {
    let scratch = ScratchDir::new("focus-core-growth-invalidation");
    let sources = [
        (
            "grow/ClassA.java",
            r#"package grow;
public class ClassA {
    public String start(int x) {
        return Integer.toHexString(helperA(x)) + ClassB.work(x);
    }
    private int helperA(int x) { return x + 3; }
}
"#,
        ),
        (
            "grow/ClassB.java",
            r#"package grow;
public class ClassB {
    private static int bCount = 5;
    public static String work(int y) {
        return Long.toHexString(helperB(y) + bCount);
    }
    private static int helperB(int y) { return y * 4; }
}
"#,
        ),
    ];
    let (jar, _) = compile_java17_to_jar(&scratch, "grow", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    // 1) Scan {ClassA} with SameClassRefs + ExternalSymbols only.
    let w_a_opt = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("grow/ClassA"),
        },
        strategies: vec![FocusStrategy::SameClassRefs, FocusStrategy::ExternalSymbols],
        budget: FocusWindowBudget {
            max_core_classes: 8,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let r1 = session
        .focus(&engine, slice::from_ref(&snapshot), &w_a_opt, &mut budget)
        .expect("step 1 succeeds");
    assert_eq!(r1.closure.core_classes.len(), 1);
    assert!(
        r1.closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_class_refs")
    );
    assert!(
        r1.closure
            .coverage_labels
            .iter()
            .any(|l| l == "external_symbols")
    );

    // 2) Expand core to {ClassA, ClassB} via OutgoingCalls(1) WITHOUT SameClassRefs/ExternalSymbols.
    let w_a_out = FocusWindow {
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        ..w_a_opt.clone()
    };
    let r2 = session
        .focus(&engine, slice::from_ref(&snapshot), &w_a_out, &mut budget)
        .expect("step 2 succeeds");
    assert!(!r2.hot_region_hit);
    assert_eq!(r2.closure.core_classes.len(), 2);

    // 3) Query {ClassA} with OutgoingCalls(1) + SameClassRefs + ExternalSymbols: MUST miss warm and
    //    scan ClassB as well!
    let w_a_all = FocusWindow {
        strategies: vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
            FocusStrategy::ExternalSymbols,
        ],
        ..w_a_opt
    };
    let r3 = session
        .focus(&engine, slice::from_ref(&snapshot), &w_a_all, &mut budget)
        .expect("step 3 succeeds");
    assert!(
        !r3.hot_region_hit,
        "core growth without opt-in strategies must invalidate same_class_refs/external_symbols coverage"
    );
    assert!(
        r3.closure
            .edges
            .iter()
            .any(|e| e.from == e.to && e.member.as_deref() == Some("helperA:(I)I")),
        "missing ClassA self-edge: {:?}",
        r3.closure.edges
    );
    assert!(
        r3.closure
            .edges
            .iter()
            .any(|e| e.from == e.to && e.member.as_deref() == Some("helperB:(I)I")),
        "missing ClassB self-edge after core expansion: {:?}",
        r3.closure.edges
    );
    assert!(
        r3.closure
            .edges
            .iter()
            .any(|e| e.from == e.to && e.member.as_deref() == Some("bCount:I")),
        "missing ClassB field self-edge after core expansion: {:?}",
        r3.closure.edges
    );
    assert!(
        r3.closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/Long"),
        "missing ClassB external symbol java/lang/Long: {:?}",
        r3.closure.external_symbols
    );

    let mut cold = FocusSession::new(env, FocusSessionConfig::default());
    let mut cold_budget = bulk_budget(&[]).unwrap();
    let r_cold = cold
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &w_a_all,
            &mut cold_budget,
        )
        .expect("cold comparison succeeds");
    assert_eq!(r3.closure.core_classes, r_cold.closure.core_classes);
    assert_eq!(r3.closure.boundary_classes, r_cold.closure.boundary_classes);
    assert_eq!(r3.closure.edges, r_cold.closure.edges);
    assert_eq!(r3.closure.external_symbols, r_cold.closure.external_symbols);
}

#[test]
fn warm_hit_reverse_trimming_strips_unrequested_self_edges_externals_and_coverage_bits() {
    let scratch = ScratchDir::new("focus-warm-reverse-trim");
    let sources = [
        (
            "trim/Main.java",
            r#"package trim;
public class Main {
    private int flag;
    public String go(int x) {
        this.flag = bump(x);
        return Helper.wrap(this.flag) + Integer.toString(x);
    }
    private int bump(int x) { return x + 1; }
}
"#,
        ),
        (
            "trim/Helper.java",
            r#"package trim;
public class Helper {
    public static String wrap(int v) { return inner(v); }
    private static String inner(int v) { return Long.toString(v); }
}
"#,
        ),
    ];
    let (jar, _) = compile_java17_to_jar(&scratch, "trim", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    let w_full = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("trim/Main"),
        },
        strategies: vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
            FocusStrategy::ExternalSymbols,
        ],
        budget: FocusWindowBudget {
            max_core_classes: 8,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let w_default = FocusWindow {
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        ..w_full.clone()
    };
    let w_same_only = FocusWindow {
        strategies: vec![
            FocusStrategy::OutgoingCalls { depth: 1 },
            FocusStrategy::SameClassRefs,
        ],
        ..w_full.clone()
    };

    let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
    let mut budget = bulk_budget(&[]).unwrap();

    // 1) Warm up with full strategies.
    let r_full = session
        .focus(&engine, slice::from_ref(&snapshot), &w_full, &mut budget)
        .expect("full warm-up succeeds");
    assert!(!r_full.hot_region_hit);
    assert!(r_full.closure.edges.iter().any(|e| e.from == e.to));
    assert!(!r_full.closure.external_symbols.is_empty());
    assert_ne!(
        r_full.closure.coverage_bits & RegionCoverage::SAME_CLASS_REFS.bits(),
        0
    );
    assert_ne!(
        r_full.closure.coverage_bits & RegionCoverage::EXTERNAL_SYMBOLS.bits(),
        0
    );

    // 2) Query default strategy on the warm region: warm hit, self-edges & externals trimmed,
    //    and unrequested coverage bits/labels stripped.
    let r_trimmed = session
        .focus(&engine, slice::from_ref(&snapshot), &w_default, &mut budget)
        .expect("default query warm hit succeeds");
    assert!(r_trimmed.hot_region_hit);
    assert!(
        !r_trimmed.closure.edges.iter().any(|e| e.from == e.to),
        "warm-hit reverse trimming must strip from==to self-edges: {:?}",
        r_trimmed.closure.edges
    );
    assert!(
        r_trimmed.closure.external_symbols.is_empty(),
        "warm-hit reverse trimming must clear external_symbols: {:?}",
        r_trimmed.closure.external_symbols
    );
    assert_eq!(
        r_trimmed.closure.coverage_bits & RegionCoverage::SAME_CLASS_REFS.bits(),
        0
    );
    assert_eq!(
        r_trimmed.closure.coverage_bits & RegionCoverage::EXTERNAL_SYMBOLS.bits(),
        0
    );
    assert!(
        !r_trimmed
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_class_refs" || l == "external_symbols"),
        "{:?}",
        r_trimmed.closure.coverage_labels
    );

    // Verify trimmed edges match a cold default run.
    let mut cold = FocusSession::new(env, FocusSessionConfig::default());
    let mut cold_budget = bulk_budget(&[]).unwrap();
    let r_cold_default = cold
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &w_default,
            &mut cold_budget,
        )
        .expect("cold default succeeds");
    assert_eq!(r_trimmed.closure.edges, r_cold_default.closure.edges);

    // 3) Query SameClassRefs only: retains self-edges and same_class_refs bit, trims external_symbols.
    let r_same = session
        .focus(
            &engine,
            slice::from_ref(&snapshot),
            &w_same_only,
            &mut budget,
        )
        .expect("same-only warm hit succeeds");
    assert!(r_same.hot_region_hit);
    assert!(r_same.closure.edges.iter().any(|e| e.from == e.to));
    assert!(r_same.closure.external_symbols.is_empty());
    assert_ne!(
        r_same.closure.coverage_bits & RegionCoverage::SAME_CLASS_REFS.bits(),
        0
    );
    assert_eq!(
        r_same.closure.coverage_bits & RegionCoverage::EXTERNAL_SYMBOLS.bits(),
        0
    );
    assert!(
        r_same
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "same_class_refs")
    );
    assert!(
        !r_same
            .closure
            .coverage_labels
            .iter()
            .any(|l| l == "external_symbols")
    );

    // 4) Underlying warm region stays intact for subsequent full queries.
    let r_full_again = session
        .focus(&engine, slice::from_ref(&snapshot), &w_full, &mut budget)
        .expect("full warm hit succeeds");
    assert!(r_full_again.hot_region_hit);
    assert_eq!(r_full_again.closure.edges, r_full.closure.edges);
    assert_eq!(
        r_full_again.closure.external_symbols,
        r_full.closure.external_symbols
    );
}

#[test]
fn external_symbols_normalizes_array_descriptors_and_excludes_in_snapshot_and_primitive_arrays() {
    let scratch = ScratchDir::new("focus-array-externals");
    let sources = [
        (
            "arr/Inner.java",
            "package arr;\npublic class Inner { public int v; }\n",
        ),
        (
            "arr/Holder.java",
            r#"package arr;
public class Holder {
    public Object exercise(Object rawInner, Object rawBytes, Object rawStrings) {
        Inner[] inners = (Inner[]) rawInner;
        Inner[] clonedInners = inners.clone();
        Inner[][] innerGrid = new Inner[1][2];

        byte[] bytes = (byte[]) rawBytes;
        byte[] clonedBytes = bytes.clone();
        int[][] intGrid = new int[2][2];

        String[] strings = (String[]) rawStrings;
        String[] clonedStrings = strings.clone();
        String[][] strGrid = new String[1][2];

        return clonedInners.length + innerGrid.length + clonedBytes.length
            + intGrid.length + clonedStrings.length + strGrid.length + "";
    }
}
"#,
        ),
    ];
    let (jar, cls_dir) = compile_java17_to_jar(&scratch, "arr", &sources);
    let snapshot = open_snapshot(jar);
    let engine = Engine::new();
    let env = plain_jar_env(&snapshot, 17);

    for (label, seed) in [
        (
            "class_seed",
            FocusSeed::ClassName {
                internal_name: JvmBytes::from_unicode("arr/Holder"),
            },
        ),
        (
            "method_seed",
            FocusSeed::Method {
                owner: JvmBytes::from_unicode("arr/Holder"),
                name: JvmBytes::from_unicode("exercise"),
                descriptor: Some(JvmBytes::from_unicode(
                    "(Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                )),
            },
        ),
    ] {
        let mut session = FocusSession::new(env.clone(), FocusSessionConfig::default());
        let mut budget = bulk_budget(&[]).unwrap();
        let win = FocusWindow {
            seed,
            strategies: vec![FocusStrategy::ExternalSymbols],
            budget: FocusWindowBudget {
                max_core_classes: 4,
                max_boundary_classes: 16,
                max_depth: 1,
            },
            recovery: FocusRecoveryMode::None,
            source_target: SourceTarget::JAVA_17,
            style: EmissionStyle::Ergonomic,
        };
        let rep = session
            .focus(&engine, slice::from_ref(&snapshot), &win, &mut budget)
            .expect("array external focus succeeds");
        assert!(matches!(rep.execution, ExecutionReport::Complete { .. }));
        assert!(
            !rep.closure
                .external_symbols
                .iter()
                .any(|s| s.target_class.starts_with('[')),
            "{label}: raw array descriptor must be normalized or skipped: {:?}",
            rep.closure.external_symbols
        );
        assert!(
            !rep.closure
                .external_symbols
                .iter()
                .any(|s| s.target_class == "arr/Inner" || s.target_class == "arr/Holder"),
            "{label}: in-snapshot array `[Larr/Inner;` must NOT be reported as external: {:?}",
            rep.closure.external_symbols
        );
        assert!(
            !rep.closure.external_symbols.iter().any(|s| matches!(
                s.target_class.as_str(),
                "B" | "I" | "C" | "J" | "Z" | "S" | "F" | "D"
            )),
            "{label}: primitive arrays must NOT be reported as external symbols: {:?}",
            rep.closure.external_symbols
        );
        assert!(
            rep.closure
                .external_symbols
                .iter()
                .any(|s| s.target_class == "java/lang/String"
                    && s.kind == FocusEdgeKind::ReferencesType),
            "{label}: external array `[Ljava/lang/String;` must normalize to `java/lang/String`: {:?}",
            rep.closure.external_symbols
        );
        assert!(
            rep.closure.external_symbols.iter().any(|s| {
                s.target_class == "java/lang/String"
                    && s.kind == FocusEdgeKind::Calls
                    && s.member.as_deref() == Some("clone:()Ljava/lang/Object;")
            }),
            "{label}: `[Ljava/lang/String;.clone()` must normalize to `java/lang/String` Calls: {:?}",
            rep.closure.external_symbols
        );
    }

    // StandaloneClass snapshot: confirm external symbol detection still reports external classes
    // instead of treating every name as in-snapshot due to `standalone_indices`.
    let holder_bytes = fs::read(cls_dir.join("arr/Holder.class")).expect("read Holder.class");
    let solo_snap = open_snapshot(holder_bytes);
    let mut solo_env =
        class_source_request(&solo_snap, "arr/Holder", EnvironmentPolicy::SingleClass).environment;
    solo_env.profile.java_release = 17;
    let mut solo_session = FocusSession::new(solo_env, FocusSessionConfig::default());
    let mut solo_budget = bulk_budget(&[]).unwrap();
    let solo_win = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("arr/Holder"),
        },
        strategies: vec![FocusStrategy::ExternalSymbols],
        budget: FocusWindowBudget::default(),
        recovery: FocusRecoveryMode::None,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let solo_rep = solo_session
        .focus(
            &engine,
            slice::from_ref(&solo_snap),
            &solo_win,
            &mut solo_budget,
        )
        .expect("standalone focus succeeds");
    assert!(
        solo_rep
            .closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "java/lang/String"),
        "StandaloneClass must still detect external symbols: {:?}",
        solo_rep.closure.external_symbols
    );
    assert!(
        !solo_rep
            .closure
            .external_symbols
            .iter()
            .any(|s| s.target_class == "arr/Holder"),
        "StandaloneClass must not report itself as external: {:?}",
        solo_rep.closure.external_symbols
    );
}

/// Real-JAR release benchmark (run manually via:
/// `cargo test --release --locked --all-features --test focus_hot_regions -- --ignored --nocapture real_jar_focus_benchmark`).
#[test]
#[ignore = "real third-party JAR benchmark; run manually with --release -- --ignored --nocapture"]
fn real_jar_focus_benchmark() {
    use std::time::Instant;

    let jadx_jar = PathBuf::from(std::env::var("JARDE_BENCH_JADX_JAR").unwrap_or_else(|_| {
        "/Users/lordcasser/workspace/testzone/jadx/jadx-core/build/libs/jadx-core-dev.jar".into()
    }));
    let lang3_jar = PathBuf::from(std::env::var("JARDE_BENCH_LANG3_JAR").unwrap_or_else(|_| {
        "/Users/lordcasser/.m2/repository/org/apache/commons/commons-lang3/3.14.0/commons-lang3-3.14.0.jar".into()
    }));
    assert!(jadx_jar.is_file(), "missing {}", jadx_jar.display());
    assert!(lang3_jar.is_file(), "missing {}", lang3_jar.display());

    let engine = Engine::new();

    // --- Part 1: jadx-core-dev.jar (760 classes) CpBloom & HotRegion ---
    let jadx_bytes = fs::read(&jadx_jar).unwrap();
    let mut open_budget = bulk_budget(&[]).unwrap();
    let jadx_snap = engine
        .open(ArtifactInput::Bytes(jadx_bytes.into()), &mut open_budget)
        .unwrap();
    let mut jadx_env = plain_jar_env(&jadx_snap, 17);
    jadx_env.profile.java_release = 17;
    let mut session = FocusSession::new(jadx_env, FocusSessionConfig::default());

    let t0 = Instant::now();
    let mut warm_budget = bulk_budget(&[]).unwrap();
    let warm = session
        .warm_bloom(&engine, slice::from_ref(&jadx_snap), &mut warm_budget)
        .unwrap();
    let warm_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[JADX-760] warm_bloom: classes={} built={} total_bytes={} ({:.1} KB) elapsed={:.2}ms",
        warm.classes_seen,
        warm.blooms_built,
        warm.bloom_bytes_total,
        warm.bloom_bytes_total as f64 / 1024.0,
        warm_ms
    );

    let sym_consumers = ConsumerSchema::new(
        1,
        [
            ConsumerKind::Invocation,
            ConsumerKind::Field,
            ConsumerKind::Type,
            ConsumerKind::Exception,
            ConsumerKind::Signature,
            ConsumerKind::InnerNest,
            ConsumerKind::Bootstrap,
        ],
    );
    let lit_consumers = ConsumerSchema::new(1, [ConsumerKind::Constant]);

    let bench_queries = vec![
        (
            "class jadx/core/dex/visitors/regions/maker/SwitchRegionMaker",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Class {
                    owner: JvmBytes::from_unicode(
                        "jadx/core/dex/visitors/regions/maker/SwitchRegionMaker",
                    ),
                },
            },
            sym_consumers.clone(),
        ),
        (
            "class jadx/api/JadxDecompiler",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Class {
                    owner: JvmBytes::from_unicode("jadx/api/JadxDecompiler"),
                },
            },
            sym_consumers.clone(),
        ),
        (
            "class jadx/core/dex/visitors/regions/maker/SynchronizedRegionMaker",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Class {
                    owner: JvmBytes::from_unicode(
                        "jadx/core/dex/visitors/regions/maker/SynchronizedRegionMaker",
                    ),
                },
            },
            sym_consumers.clone(),
        ),
        (
            "class jadx/core/dex/visitors/regions/maker/RegionMaker",
            QueryRelation::MentionsSymbol,
            QueryTarget::Symbol {
                value: SymbolRef::Class {
                    owner: JvmBytes::from_unicode(
                        "jadx/core/dex/visitors/regions/maker/RegionMaker",
                    ),
                },
            },
            sym_consumers,
        ),
        (
            "string literal \"jadx\"",
            QueryRelation::LiteralValue,
            QueryTarget::Literal {
                value: LiteralValue::String {
                    value: JvmBytes::from_unicode("jadx"),
                },
            },
            lit_consumers,
        ),
    ];

    let mut total_direct_ms = 0.0;
    let mut total_bloom_ms = 0.0;
    let mut total_checked = 0u64;
    let mut total_pruned = 0u64;
    for (label, relation, target, consumers) in bench_queries {
        let req = QueryRequest {
            relation,
            target,
            physical: PhysicalView {
                snapshot: jadx_snap.id().clone(),
                scope: PhysicalScope::SnapshotAll,
            },
            consumers,
            max_items: 0,
            cursor: None,
        };
        let t_d = Instant::now();
        let mut b_d = bulk_budget(&[]).unwrap();
        let direct = engine.query(&jadx_snap, &req, &mut b_d).unwrap();
        let d_ms = t_d.elapsed().as_secs_f64() * 1000.0;

        let t_b = Instant::now();
        let mut b_b = bulk_budget(&[]).unwrap();
        let focused = session
            .focus_query(&engine, slice::from_ref(&jadx_snap), &req, &mut b_b)
            .unwrap();
        let b_ms = t_b.elapsed().as_secs_f64() * 1000.0;

        assert_eq!(
            focused.report.items, direct.items,
            "ZERO false negatives violated for {label}"
        );
        let checked = focused.bloom_pruned_classes + focused.bloom_passed_classes;
        let prune_pct = if checked > 0 {
            (focused.bloom_pruned_classes as f64 * 100.0) / (checked as f64)
        } else {
            0.0
        };
        total_direct_ms += d_ms;
        total_bloom_ms += b_ms;
        total_checked += checked;
        total_pruned += focused.bloom_pruned_classes;
        println!(
            "[JADX-QUERY] {label}: hits={} direct={:.2}ms bloom={:.2}ms speedup={:.2}x pruned={}/{} ({:.1}%)",
            direct.items.len(),
            d_ms,
            b_ms,
            d_ms / b_ms.max(0.001),
            focused.bloom_pruned_classes,
            checked,
            prune_pct
        );
    }
    println!(
        "[JADX-QUERY-TOTAL] 5 queries: direct={:.2}ms bloom={:.2}ms speedup={:.2}x avg_pruned={}/{} ({:.1}%)",
        total_direct_ms,
        total_bloom_ms,
        total_direct_ms / total_bloom_ms.max(0.001),
        total_pruned,
        total_checked,
        (total_pruned as f64 * 100.0) / (total_checked.max(1) as f64)
    );

    // Hot-region focus: cold vs warm hit vs boundary promotion on jadx/api/JadxDecompiler
    let mut focus_budget = bulk_budget(&[]).unwrap();
    let w_fg = FocusWindow {
        seed: FocusSeed::ClassName {
            internal_name: JvmBytes::from_unicode("jadx/api/JadxDecompiler"),
        },
        strategies: vec![
            FocusStrategy::Hierarchy { depth: 1 },
            FocusStrategy::OutgoingCalls { depth: 1 },
        ],
        budget: FocusWindowBudget {
            max_core_classes: 8,
            max_boundary_classes: 64,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreClasses,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let t_cold = Instant::now();
    let r_cold = session
        .focus(
            &engine,
            slice::from_ref(&jadx_snap),
            &w_fg,
            &mut focus_budget,
        )
        .unwrap();
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;

    let t_warm = Instant::now();
    let r_warm = session
        .focus(
            &engine,
            slice::from_ref(&jadx_snap),
            &w_fg,
            &mut focus_budget,
        )
        .unwrap();
    let warm_hit_ms = t_warm.elapsed().as_secs_f64() * 1000.0;
    assert!(r_warm.hot_region_hit);

    println!(
        "[JADX-HOT-REGION] JadxDecompiler(core={}, boundary={}, edges={}, recovered_classes={}): cold={:.2}ms warm_hit={:.4}ms speedup={:.0}x",
        r_cold.closure.core_classes.len(),
        r_cold.closure.boundary_classes.len(),
        r_cold.closure.edges.len(),
        r_cold.class_slices.len(),
        cold_ms,
        warm_hit_ms,
        cold_ms / warm_hit_ms.max(0.0001)
    );

    // Boundary -> core promotion test on first boundary class of JadxDecompiler
    if let Some(boundary_def) = r_cold.closure.boundary_classes.first().cloned() {
        let w_promote = FocusWindow {
            seed: FocusSeed::ClassDefinition {
                definition: boundary_def,
            },
            strategies: vec![
                FocusStrategy::Hierarchy { depth: 1 },
                FocusStrategy::OutgoingCalls { depth: 1 },
            ],
            budget: FocusWindowBudget {
                max_core_classes: 4,
                max_boundary_classes: 32,
                max_depth: 1,
            },
            recovery: FocusRecoveryMode::None,
            source_target: SourceTarget::JAVA_17,
            style: EmissionStyle::Ergonomic,
        };
        let t_p = Instant::now();
        let r_p = session
            .focus(
                &engine,
                slice::from_ref(&jadx_snap),
                &w_promote,
                &mut focus_budget,
            )
            .unwrap();
        let p_ms = t_p.elapsed().as_secs_f64() * 1000.0;
        println!(
            "[JADX-PROMOTE] boundary->core promoted={} region={:?} core={} boundary={} elapsed={:.2}ms",
            r_p.promoted_from_boundary,
            r_p.closure.region_id,
            r_p.closure.core_classes.len(),
            r_p.closure.boundary_classes.len(),
            p_ms
        );
    }

    // --- Part 2: commons-lang3 ArrayUtils (377 methods) method-windowed vs full class_source ---
    let lang3_bytes = fs::read(&lang3_jar).unwrap();
    let mut b_open2 = bulk_budget(&[]).unwrap();
    let lang3_snap = engine
        .open(ArtifactInput::Bytes(lang3_bytes.into()), &mut b_open2)
        .unwrap();
    let lang3_env = plain_jar_env(&lang3_snap, 17);

    let t_full = Instant::now();
    let mut b_full = bulk_budget(&[]).unwrap();
    let cs_req = ClassSourceRequest {
        source_target: SourceTarget::JAVA_17,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("org/apache/commons/lang3/ArrayUtils"),
        },
        environment: lang3_env.clone(),
    };
    let full_res = engine
        .class_source(slice::from_ref(&lang3_snap), &cs_req, &mut b_full)
        .unwrap();
    let full_ms = t_full.elapsed().as_secs_f64() * 1000.0;
    let full_len = match full_res {
        OperationOutcome::Performed(rep) => rep.text.len(),
        _ => panic!("expected performed ArrayUtils class_source"),
    };

    let mut lang3_session = FocusSession::new(lang3_env, FocusSessionConfig::default());
    let w_method = FocusWindow {
        seed: FocusSeed::Method {
            owner: JvmBytes::from_unicode("org/apache/commons/lang3/ArrayUtils"),
            name: JvmBytes::from_unicode("indexOf"),
            descriptor: Some(JvmBytes::from_unicode(
                "([Ljava/lang/Object;Ljava/lang/Object;I)I",
            )),
        },
        strategies: vec![FocusStrategy::OutgoingCalls { depth: 1 }],
        budget: FocusWindowBudget {
            max_core_classes: 1,
            max_boundary_classes: 16,
            max_depth: 1,
        },
        recovery: FocusRecoveryMode::CoreMethodsOnly,
        source_target: SourceTarget::JAVA_17,
        style: EmissionStyle::Ergonomic,
    };
    let t_win = Instant::now();
    let mut b_win = bulk_budget(&[]).unwrap();
    let r_win = lang3_session
        .focus(&engine, slice::from_ref(&lang3_snap), &w_method, &mut b_win)
        .unwrap();
    let win_ms = t_win.elapsed().as_secs_f64() * 1000.0;

    let t_win_warm = Instant::now();
    let r_win_warm = lang3_session
        .focus(&engine, slice::from_ref(&lang3_snap), &w_method, &mut b_win)
        .unwrap();
    let win_warm_ms = t_win_warm.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(r_win.method_slices.len(), 1);
    assert!(r_win.skipped_sibling_methods >= 350);
    println!(
        "[LANG3-ARRAYUTILS] full_class_source(377 methods, {} chars)={:.2}ms vs method_window(1 method, skipped={} siblings): cold={:.2}ms ({:.1}x) warm={:.4}ms",
        full_len,
        full_ms,
        r_win.skipped_sibling_methods,
        win_ms,
        full_ms / win_ms.max(0.001),
        win_warm_ms
    );
    println!(
        "[LANG3-ARRAYUTILS-WARM] hot_region_hit={} slices={}",
        r_win_warm.hot_region_hit,
        r_win_warm.method_slices.len()
    );
}
