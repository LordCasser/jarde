//! S6-7.5 CLI thin-adapter parity gate for `jarde-cli composite` and `--request composite_query`.
//!
//! Verifies that the CLI produces the exact library `CompositeQueryReport` document field-for-field
//! (per-stage `coverage`, top-level `execution`, `skipped`, `composite_schema`, pagination cursor,
//! and exit status), rejects `--source-target` without `--recover-mode`, and rejects tampered
//! cursors before reading any input bytes.

use jarde::*;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_jarde-cli")
}

fn fixture_jar() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("jarde-cli-composite-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let src_dir = dir.join("src");
    fs::create_dir_all(src_dir.join("p")).expect("create pkg dir");
    fs::write(
        src_dir.join("p/Api.java"),
        "package p; public interface Api { int work(int v); }\n",
    )
    .unwrap();
    fs::write(
        src_dir.join("p/Impl.java"),
        "package p; public class Impl implements Api { public int work(int v) { return v + 1; } }\n",
    )
    .unwrap();
    fs::write(
        src_dir.join("p/User.java"),
        "package p; public class User { public int a(Api api, int x) { return api.work(x); } public int b(Api api, int x) { return api.work(x + 2); } }\n",
    )
    .unwrap();
    let out_dir = dir.join("classes");
    fs::create_dir_all(&out_dir).unwrap();
    let javac = Command::new("javac")
        .args(["--release", "8", "-d"])
        .arg(&out_dir)
        .arg(src_dir.join("p/Api.java"))
        .arg(src_dir.join("p/Impl.java"))
        .arg(src_dir.join("p/User.java"))
        .output()
        .expect("javac");
    assert!(
        javac.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&javac.stderr)
    );
    let jar_path = dir.join("sample.jar");
    let jar = Command::new("jar")
        .args(["cf"])
        .arg(&jar_path)
        .arg("-C")
        .arg(&out_dir)
        .arg(".")
        .output()
        .expect("jar");
    assert!(
        jar.status.success(),
        "jar failed: {}",
        String::from_utf8_lossy(&jar.stderr)
    );
    jar_path
}

fn strip_elapsed(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("elapsed_millis");
            for v in map.values_mut() {
                strip_elapsed(v);
            }
        }
        Value::Array(items) => {
            for v in items {
                strip_elapsed(v);
            }
        }
        _ => {}
    }
}

#[test]
fn composite_cli_matches_library_field_for_field_and_enforces_cursor_and_source_target_rules() {
    let jar_path = fixture_jar();

    // 1. `--source-target` without `--recover-mode` is a usage refusal (exit 2).
    let bad = Command::new(cli_bin())
        .args([
            "composite",
            "--input",
            jar_path.to_str().unwrap(),
            "--class-name",
            "p/Api",
            "--member",
            "method",
            "--member-name",
            "work",
            "--descriptor",
            "(I)I",
            "--consumer",
            "invocation",
            "--source-target",
            "8",
        ])
        .output()
        .expect("run cli");
    assert_eq!(bad.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("cli_source_target_without_recovery"),
        "stderr: {}",
        String::from_utf8_lossy(&bad.stderr)
    );

    // 2. Full 3-stage CLI invocation (`--resolve --dispatch --recover-mode method --evidence source_map --max-items 1`)
    //    matches `Engine::composite_query` field-for-field!
    let out1 = Command::new(cli_bin())
        .args([
            "composite",
            "--input",
            jar_path.to_str().unwrap(),
            "--format",
            "json",
            "--class-name",
            "p/Api",
            "--member",
            "method",
            "--member-name",
            "work",
            "--descriptor",
            "(I)I",
            "--consumer",
            "invocation",
            "--max-items",
            "1",
            "--resolve",
            "--dispatch",
            "--recover-mode",
            "method",
            "--evidence",
            "source_map",
            "--policy",
            "plain-jar",
        ])
        .output()
        .expect("run cli page 1");
    assert_eq!(
        out1.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let mut cli_json1: Value = serde_json::from_slice(&out1.stdout).expect("parse cli json");
    assert_eq!(
        cli_json1["composite_schema"],
        Value::from(COMPOSITE_QUERY_SCHEMA)
    );
    assert_eq!(cli_json1["page"]["returned_items"], Value::from(1));
    assert_eq!(cli_json1["page"]["has_more"], Value::from(true));

    // Direct library call with the exact same configuration:
    let engine = Engine::new();
    let mut lib_budget = task_budget(&[]).expect("default task budget");
    let snapshot = engine
        .open(ArtifactInput::Path(jar_path.clone()), &mut lib_budget)
        .expect("open jar");
    let consumers = ConsumerSchema {
        version: 1,
        kinds: std::collections::BTreeSet::from([ConsumerKind::Invocation]),
    };
    let env_req = EnvironmentRequest {
        snapshot: snapshot.id().clone(),
        scope: PhysicalScope::SnapshotAll,
        policy: EnvironmentPolicy::PlainJar,
        profile: RuntimeProfile {
            java_release: 8,
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        },
        loader: LoaderId("app".to_owned()),
    };
    let lib_req = CompositeQueryRequest::structural(QueryRequest {
        relation: QueryRelation::MentionsSymbol,
        target: QueryTarget::Symbol {
            value: SymbolRef::Method {
                owner: JvmBytes::from_unicode("p/Api"),
                name: JvmBytes::from_unicode("work"),
                descriptor: JvmBytes::from_unicode("(I)I"),
            },
        },
        physical: PhysicalView {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
        },
        consumers: consumers.clone(),
        max_items: 1,
        cursor: None,
    })
    .with_resolution(
        env_req.clone(),
        CompositeResolutionStage {
            dispatch: Some(jarde::resolver::DispatchScope {
                scope: PhysicalScope::SnapshotAll,
                consumers,
            }),
            limits: None,
        },
    )
    .with_recovery(
        env_req,
        CompositeRecoveryStage {
            mode: CompositeSourceMode::Method,
            target: CompositeRecoveryTarget::Enclosing,
            source_target: SourceTarget::new(8).expect("java 8"),
            projection_policy: CompositeProjectionPolicy::Standard,
            evidence: RecoveryEvidenceRequest::essential()
                .with_kind(RecoveryEvidenceKind::SourceMap),
            limits: None,
        },
    );
    let lib_report = engine
        .composite_query(std::slice::from_ref(&snapshot), &lib_req, &mut lib_budget)
        .expect("library composite_query");
    let mut lib_json1 = serde_json::to_value(&lib_report).expect("serialize lib report");
    strip_elapsed(&mut cli_json1);
    strip_elapsed(&mut lib_json1);
    assert_eq!(
        cli_json1, lib_json1,
        "CLI JSON report must equal library CompositeQueryReport field-for-field"
    );

    // 3. Continue page 2 via CLI `--cursor` (changing `--max-items` from 1 to 2 works!).
    let cursor_str = serde_json::to_string(&cli_json1["page"]["cursor"]).unwrap();
    let out2 = Command::new(cli_bin())
        .args([
            "composite",
            "--input",
            jar_path.to_str().unwrap(),
            "--format",
            "json",
            "--class-name",
            "p/Api",
            "--member",
            "method",
            "--member-name",
            "work",
            "--descriptor",
            "(I)I",
            "--consumer",
            "invocation",
            "--max-items",
            "2",
            "--resolve",
            "--dispatch",
            "--recover-mode",
            "method",
            "--evidence",
            "source_map",
            "--policy",
            "plain-jar",
            "--cursor",
            &cursor_str,
        ])
        .output()
        .expect("run cli page 2");
    assert_eq!(
        out2.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let cli_json2: Value = serde_json::from_slice(&out2.stdout).expect("parse cli json2");
    assert_eq!(cli_json2["page"]["returned_items"], Value::from(1));

    // 4. Reusing page 1's cursor with a changed `--source-target 7` is refused (exit 2, query_cursor_mismatch).
    let tampered = Command::new(cli_bin())
        .args([
            "composite",
            "--input",
            jar_path.to_str().unwrap(),
            "--format",
            "json",
            "--class-name",
            "p/Api",
            "--member",
            "method",
            "--member-name",
            "work",
            "--descriptor",
            "(I)I",
            "--consumer",
            "invocation",
            "--max-items",
            "2",
            "--resolve",
            "--dispatch",
            "--recover-mode",
            "method",
            "--source-target",
            "7",
            "--evidence",
            "source_map",
            "--policy",
            "plain-jar",
            "--cursor",
            &cursor_str,
        ])
        .output()
        .expect("run cli tampered cursor");
    assert_eq!(tampered.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&tampered.stderr).contains("query_cursor_mismatch"),
        "stderr: {}",
        String::from_utf8_lossy(&tampered.stderr)
    );

    // 5. Budget stop (`--budget method_bodies=1`) exits 4 (Incomplete) with Stage 1 complete and
    //    unprocessed item explicitly `skipped`.
    let stopped = Command::new(cli_bin())
        .args([
            "composite",
            "--input",
            jar_path.to_str().unwrap(),
            "--format",
            "json",
            "--class-name",
            "p/Api",
            "--member",
            "method",
            "--member-name",
            "work",
            "--descriptor",
            "(I)I",
            "--consumer",
            "invocation",
            "--resolve",
            "--recover-mode",
            "method",
            "--policy",
            "plain-jar",
            "--budget",
            "method_bodies=1",
        ])
        .output()
        .expect("run cli budget stop");
    assert_eq!(
        stopped.status.code(),
        Some(4),
        "budget-stopped composite CLI must exit 4 (Incomplete)"
    );
    let stopped_json: Value = serde_json::from_slice(&stopped.stdout).expect("parse stopped json");
    assert_eq!(
        stopped_json["stage1"]["coverage"]["dimensions"]["artifact_structural"]["state"],
        Value::from("complete_within_schema")
    );
    assert_eq!(
        stopped_json["stage3"]["report"]["skipped_count"],
        Value::from(1)
    );

    let _ = fs::remove_dir_all(jar_path.parent().unwrap());
}
