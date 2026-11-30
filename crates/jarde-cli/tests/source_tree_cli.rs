//! Thin CLI adapter parity tests for `jarde-cli source-tree` (JV-B).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::slice;

use jarde::*;
use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "jarde-cli-jvb-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create tempdir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_jarde-cli"))
}

fn strip_elapsed_json(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(e) = map.get_mut("elapsed_millis") {
                *e = Value::from(0);
            }
            for child in map.values_mut() {
                strip_elapsed_json(child);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                strip_elapsed_json(child);
            }
        }
        _ => {}
    }
}

#[test]
fn cli_source_tree_matches_library_manifest_and_honors_exit_statuses() {
    let work = TempDir::new("parity");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/s1-raw-member-paths/simple/input.jar");
    let cli_out = work.0.join("cli_tree");
    let lib_out = work.0.join("lib_tree");
    let manifest_file = work.0.join("manifest.json");

    let run = Command::new(cli())
        .args([
            "source-tree",
            "--input",
            fixture.to_str().unwrap(),
            "--output-dir",
            cli_out.to_str().unwrap(),
            "--manifest",
            manifest_file.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run jarde-cli source-tree");
    assert_eq!(
        run.status.code(),
        Some(0),
        "expected exit 0; stderr={}",
        String::from_utf8_lossy(&run.stderr)
    );
    let mut cli_json: Value = serde_json::from_slice(&run.stdout).expect("stdout JSON");
    let file_json: Value =
        serde_json::from_slice(&fs::read(&manifest_file).expect("read manifest.json"))
            .expect("manifest.json valid JSON");
    assert_eq!(cli_json, file_json);

    // Compare directly against Engine::export_source_tree.
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("budget");
    let snap = engine
        .open(
            ArtifactInput::bytes(fs::read(&fixture).unwrap()),
            &mut budget,
        )
        .expect("open fixture");
    let req = SourceTreeRequest {
        source_target: SourceTarget::JAVA_8,
        environment: EnvironmentRequest {
            snapshot: snap.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
        copy_resources: false,
        path_policy: SourceTreePathPolicy::DisambiguatePhysical,
    };
    let lib_manifest = engine
        .export_source_tree(slice::from_ref(&snap), &req, &lib_out, &mut budget)
        .expect("library export_source_tree");
    let mut lib_json = serde_json::to_value(&lib_manifest).expect("serialize lib manifest");
    strip_elapsed_json(&mut cli_json);
    strip_elapsed_json(&mut lib_json);
    assert_eq!(
        cli_json, lib_json,
        "CLI and library manifests must match field-for-field"
    );

    // Re-running with an existing manifest path refuses with exit 2 without overwriting.
    let again = Command::new(cli())
        .args([
            "source-tree",
            "--input",
            fixture.to_str().unwrap(),
            "--output-dir",
            work.0.join("cli_tree_2").to_str().unwrap(),
            "--manifest",
            manifest_file.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run second jarde-cli source-tree");
    assert_eq!(again.status.code(), Some(2));

    // Tight method_bodies budget stops honestly mid-delivery and returns exit 4.
    let tight = Command::new(cli())
        .args([
            "source-tree",
            "--input",
            fixture.to_str().unwrap(),
            "--output-dir",
            work.0.join("cli_tight").to_str().unwrap(),
            "--budget",
            "method_bodies=1",
            "--format",
            "json",
        ])
        .output()
        .expect("run tight budget jarde-cli source-tree");
    assert_eq!(
        tight.status.code(),
        Some(4),
        "expected exit 4 on tight method_bodies budget; stderr={}",
        String::from_utf8_lossy(&tight.stderr)
    );
}
