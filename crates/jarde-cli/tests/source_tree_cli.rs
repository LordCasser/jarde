//! Thin CLI adapter parity tests for `jarde-cli source-tree` (JV-B).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

use jarde::*;
use serde_json::{Value, json};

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
            "--jobs",
            "1",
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
    let file_bytes = fs::read(&manifest_file).expect("read manifest.json");
    let file_json: Value = serde_json::from_slice(&file_bytes).expect("manifest.json valid JSON");
    assert_eq!(cli_json, file_json);

    // Compare directly against Engine::export_source_tree.
    let lib_manifest = export_tree(&fixture, &lib_out, None);
    let mut lib_json = serde_json::to_value(&lib_manifest).expect("serialize lib manifest");
    strip_elapsed_json(&mut cli_json);
    strip_elapsed_json(&mut lib_json);
    assert_eq!(
        cli_json, lib_json,
        "CLI and library manifests must match field-for-field"
    );

    // Re-running with an existing manifest path refuses with exit 2, keeps the old file byte for
    // byte, and still delivers the same report on stdout: the tree was already delivered.
    let again = Command::new(cli())
        .args([
            "source-tree",
            "--input",
            fixture.to_str().unwrap(),
            "--output-dir",
            work.0.join("cli_tree_2").to_str().unwrap(),
            "--manifest",
            manifest_file.to_str().unwrap(),
            "--jobs",
            "1",
            "--format",
            "json",
        ])
        .output()
        .expect("run second jarde-cli source-tree");
    assert_eq!(again.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&again.stderr).expect("stderr error JSON");
    assert_eq!(
        error["error"]["code"],
        json!("cli_source_tree_manifest_create")
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains(&manifest_file.display().to_string())),
        "stderr names the manifest path: {error}"
    );
    assert_eq!(
        fs::read(&manifest_file).expect("re-read manifest.json"),
        file_bytes,
        "existing manifest must be untouched"
    );
    assert!(
        work.0.join("cli_tree_2/sources").is_dir(),
        "the delivered tree is not rolled back"
    );
    let mut again_json: Value = serde_json::from_slice(&again.stdout).expect("stdout JSON");
    let mut first_json: Value = serde_json::from_slice(&run.stdout).expect("first stdout JSON");
    strip_elapsed_json(&mut again_json);
    strip_elapsed_json(&mut first_json);
    assert_eq!(again_json, first_json, "the report is still delivered");

    // A manifest inside a directory only the tree creates is legal: the library writes first.
    let nested = work.0.join("cli_nested/sources/p/manifest.json");
    let nested_run = Command::new(cli())
        .args([
            "source-tree",
            "--input",
            fixture.to_str().unwrap(),
            "--output-dir",
            work.0.join("cli_nested").to_str().unwrap(),
            "--manifest",
            nested.to_str().unwrap(),
            "--jobs",
            "1",
            "--format",
            "json",
        ])
        .output()
        .expect("run nested-manifest jarde-cli source-tree");
    assert_eq!(
        nested_run.status.code(),
        Some(0),
        "expected exit 0; stderr={}",
        String::from_utf8_lossy(&nested_run.stderr)
    );
    let mut nested_json: Value = serde_json::from_slice(&nested_run.stdout).expect("stdout JSON");
    let nested_file: Value =
        serde_json::from_slice(&fs::read(&nested).expect("read nested manifest.json"))
            .expect("nested manifest.json valid JSON");
    assert_eq!(nested_json, nested_file);

    // Parallel `--jobs 4` writes the exact same unit identities, paths, outcomes, digests, and
    // bytes as `--jobs 1` (per-unit usage snapshots are scheduling-dependent, not content identity).
    let par_out = work.0.join("cli_tree_par4");
    let par_run = Command::new(cli())
        .args([
            "source-tree",
            "--input",
            fixture.to_str().unwrap(),
            "--output-dir",
            par_out.to_str().unwrap(),
            "--jobs",
            "4",
            "--format",
            "json",
        ])
        .output()
        .expect("run parallel jarde-cli source-tree");
    assert_eq!(par_run.status.code(), Some(0));
    let par_json: Value = serde_json::from_slice(&par_run.stdout).expect("parallel JSON");
    let strip_unit_usage = |units: &Value| -> Value {
        let mut cloned = units.clone();
        if let Some(arr) = cloned.as_array_mut() {
            for u in arr {
                if let Some(obj) = u.as_object_mut() {
                    obj.remove("class_execution");
                }
            }
        }
        cloned
    };
    assert_eq!(
        strip_unit_usage(&par_json["units"]),
        strip_unit_usage(&first_json["units"])
    );

    // `--jobs 0` is refused with exit 2 and `cli_jobs_zero`.
    let zero_run = Command::new(cli())
        .args([
            "source-tree",
            "--input",
            fixture.to_str().unwrap(),
            "--output-dir",
            work.0.join("cli_tree_zero").to_str().unwrap(),
            "--jobs",
            "0",
        ])
        .output()
        .expect("run zero-jobs jarde-cli source-tree");
    assert_eq!(zero_run.status.code(), Some(2));
    let zero_err: Value = serde_json::from_slice(&zero_run.stderr).expect("zero stderr JSON");
    assert_eq!(zero_err["error"]["code"], json!("cli_jobs_zero"));
    strip_elapsed_json(&mut nested_json);
    assert_eq!(
        nested_json, first_json,
        "same report, different destination"
    );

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

/// A library `OutputBytes` stop and a later refusal to fund the main document are different stages.
///
/// The public engine returns the partial manifest (the library already stopped). The rendered
/// document then asks for more `output_bytes` than that run left. The command must still exit 4,
/// report the funding refusal on stderr, and leave both the partial tree and any `--output` file
/// unfunded. A limit that exactly covers the completed library delivery stays a usage refusal:
/// only the document is short.
#[test]
fn output_bytes_library_stop_keeps_incomplete_exit_when_the_report_is_unfunded() {
    let work = TempDir::new("output-budget");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/s1-raw-member-paths/simple/input.jar");

    let complete = export_tree(&fixture, &work.0.join("lib_complete"), None);
    let full = complete.usage.output_bytes;
    assert!(
        matches!(complete.execution, ExecutionReport::Complete { .. }),
        "the unbounded library delivery completes: {:?}",
        complete.execution
    );
    assert!(full > 1, "the library charges output bytes for the tree");
    assert!(
        complete
            .units
            .iter()
            .any(|unit| matches!(unit.outcome, SourceUnitOutcome::Written)),
        "the completed tree writes at least one unit"
    );

    // One byte under the completed total refuses the library's last output charge. Tighten to
    // exactly what that partial run already spent so the remainder is zero and cannot fund a
    // document of any positive length.
    let probed = export_tree(&fixture, &work.0.join("lib_probe"), Some(full - 1));
    assert!(
        output_bytes_partial(&probed.execution),
        "the library stage stops on output bytes, not on a later document charge: {:?}",
        probed.execution
    );
    let partial_limit = probed.usage.output_bytes;
    assert!(partial_limit > 0, "the partial run spent output bytes");
    let partial = if partial_limit == full - 1 {
        probed
    } else {
        export_tree(&fixture, &work.0.join("lib_partial"), Some(partial_limit))
    };
    assert!(
        output_bytes_partial(&partial.execution),
        "tightening to the spent total still stops in the library: {:?}",
        partial.execution
    );
    assert_eq!(
        partial.usage.output_bytes, partial_limit,
        "the library consumed the whole output allowance before the document is rendered"
    );
    let remaining = partial_limit - partial.usage.output_bytes;
    assert!(
        partial
            .units
            .iter()
            .any(|unit| matches!(unit.outcome, SourceUnitOutcome::Written)),
        "a prefix of the tree is already on disk: {partial:?}"
    );
    assert!(
        partial.units.iter().any(|unit| {
            matches!(
                unit.outcome,
                SourceUnitOutcome::Stopped | SourceUnitOutcome::Unprocessed
            )
        }),
        "the library did not finish every unit"
    );

    let partial_tree = work.0.join("cli_partial");
    let partial_output = work.0.join("partial-report.json");
    let partial_run = run_source_tree(&[
        "--input",
        fixture.to_str().unwrap(),
        "--output-dir",
        partial_tree.to_str().unwrap(),
        "--jobs",
        "1",
        "--budget",
        &format!("output_bytes={partial_limit}"),
        "--format",
        "json",
        "--output",
        partial_output.to_str().unwrap(),
    ]);
    assert_eq!(
        partial_run.status.code(),
        Some(4),
        "a library budget stop stays incomplete when the document is unfunded; stderr={}",
        String::from_utf8_lossy(&partial_run.stderr)
    );
    assert!(
        partial_run.stdout.is_empty(),
        "stdout must not carry the unfunded document"
    );
    assert!(
        !partial_output.exists(),
        "a refused --output charge leaves no file"
    );
    let refusal: Value = serde_json::from_slice(&partial_run.stderr).expect("stderr error JSON");
    assert_eq!(refusal["status"], json!("error"));
    assert_eq!(refusal["error"]["kind"], json!("budget_exceeded"));
    assert_eq!(refusal["error"]["dimension"], json!("output_bytes"));
    assert_eq!(refusal["error"]["limit"], json!(partial_limit));
    assert_eq!(
        refusal["error"]["consumed"],
        json!(partial.usage.output_bytes)
    );
    assert!(
        refusal["error"]["requested"].as_u64().expect("requested") > remaining,
        "the refusal is the document charge, not a reconstruction of the library stop: {refusal}"
    );
    assert_eq!(
        refusal["usage"]["output_bytes"],
        json!(partial.usage.output_bytes),
        "usage is what the library already spent"
    );
    assert_partial_tree(&partial, &partial_tree);

    // The same fixture with exactly the completed library total finishes delivery. The document
    // still does not fit, and that refusal stays a usage error.
    let funded = export_tree(&fixture, &work.0.join("lib_funded"), Some(full));
    assert!(
        matches!(funded.execution, ExecutionReport::Complete { .. }),
        "this limit finishes the library stage: {:?}",
        funded.execution
    );
    assert_eq!(funded.usage.output_bytes, full);
    let complete_tree = work.0.join("cli_complete");
    let complete_output = work.0.join("complete-report.json");
    let complete_run = run_source_tree(&[
        "--input",
        fixture.to_str().unwrap(),
        "--output-dir",
        complete_tree.to_str().unwrap(),
        "--budget",
        &format!("output_bytes={full}"),
        "--format",
        "json",
        "--output",
        complete_output.to_str().unwrap(),
    ]);
    assert_eq!(
        complete_run.status.code(),
        Some(2),
        "a completed library delivery that cannot fund its document is a usage refusal; stderr={}",
        String::from_utf8_lossy(&complete_run.stderr)
    );
    assert!(complete_run.stdout.is_empty());
    assert!(!complete_output.exists());
    let complete_refusal: Value =
        serde_json::from_slice(&complete_run.stderr).expect("stderr error JSON");
    assert_eq!(complete_refusal["status"], json!("error"));
    assert_eq!(complete_refusal["error"]["kind"], json!("budget_exceeded"));
    assert_eq!(
        complete_refusal["error"]["dimension"],
        json!("output_bytes")
    );
    assert_eq!(complete_refusal["error"]["consumed"], json!(full));
    assert_eq!(complete_refusal["usage"]["output_bytes"], json!(full));
    for unit in &funded.units {
        if matches!(unit.outcome, SourceUnitOutcome::Written) {
            let path = unit.relative_path.as_deref().expect("written unit path");
            assert!(
                complete_tree.join(path).is_file(),
                "the completed tree stays on disk: {path}"
            );
        }
    }
}

/// Named source-tree outputs are created exclusively. An existing path, a `./` alias of it, or a
/// `.java` this run just delivered is left byte for byte; the main report then fails as sink I/O.
#[test]
fn named_source_tree_outputs_do_not_replace_an_existing_file() {
    let work = TempDir::new("exclusive-output");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/s1-raw-member-paths/simple/input.jar");
    let sentinel = b"already present";

    let kept = work.0.join("kept.json");
    fs::write(&kept, sentinel).expect("seed kept.json");
    let same = run_source_tree(&[
        "--input",
        fixture.to_str().unwrap(),
        "--output-dir",
        work.0.join("same_tree").to_str().unwrap(),
        "--output",
        kept.to_str().unwrap(),
        "--manifest",
        kept.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        same.status.code(),
        Some(1),
        "an existing path cannot take the report; stderr={}",
        String::from_utf8_lossy(&same.stderr)
    );
    assert!(same.stdout.is_empty());
    assert_eq!(fs::read(&kept).expect("kept.json"), sentinel);
    assert_io_create(&same.stderr);
    assert!(
        work.0.join("same_tree/sources").is_dir(),
        "the delivered tree is not rolled back"
    );

    let aliased = work.0.join("aliased.json");
    fs::write(&aliased, sentinel).expect("seed aliased.json");
    let alias = work.0.join(".").join("aliased.json");
    let alias_run = run_source_tree(&[
        "--input",
        fixture.to_str().unwrap(),
        "--output-dir",
        work.0.join("alias_tree").to_str().unwrap(),
        "--output",
        alias.to_str().unwrap(),
        "--manifest",
        alias.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        alias_run.status.code(),
        Some(1),
        "a ./ alias is the same file; stderr={}",
        String::from_utf8_lossy(&alias_run.stderr)
    );
    assert!(alias_run.stdout.is_empty());
    assert_eq!(fs::read(&aliased).expect("aliased.json"), sentinel);
    assert_io_create(&alias_run.stderr);

    let lib_out = work.0.join("lib_java");
    let baseline = export_tree(&fixture, &lib_out, None);
    let unit = baseline
        .units
        .iter()
        .find(|unit| matches!(unit.outcome, SourceUnitOutcome::Written))
        .expect("a written unit");
    let relative = unit.relative_path.as_deref().expect("written path");
    let baseline_bytes = fs::read(lib_out.join(relative)).expect("baseline java");
    let digest = unit.text_digest.clone().expect("text digest");
    assert_eq!(Digest::of_bytes(&baseline_bytes), digest);
    let delivered = work.0.join("cli_java");
    let java = delivered.join(relative);
    let over_java = run_source_tree(&[
        "--input",
        fixture.to_str().unwrap(),
        "--output-dir",
        delivered.to_str().unwrap(),
        "--output",
        java.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        over_java.status.code(),
        Some(1),
        "the report must not replace a delivered source; stderr={}",
        String::from_utf8_lossy(&over_java.stderr)
    );
    assert!(over_java.stdout.is_empty());
    let kept_java = fs::read(&java).expect("delivered java remains");
    assert_eq!(kept_java, baseline_bytes);
    assert_eq!(Digest::of_bytes(&kept_java), digest);
    assert_io_create(&over_java.stderr);

    let old_manifest = work.0.join("old-manifest.json");
    fs::write(&old_manifest, sentinel).expect("seed manifest");
    let report = work.0.join("report.json");
    let separate = run_source_tree(&[
        "--input",
        fixture.to_str().unwrap(),
        "--output-dir",
        work.0.join("separate_tree").to_str().unwrap(),
        "--jobs",
        "1",
        "--output",
        report.to_str().unwrap(),
        "--manifest",
        old_manifest.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        separate.status.code(),
        Some(2),
        "a different --output is still delivered when only the manifest exists; stderr={}",
        String::from_utf8_lossy(&separate.stderr)
    );
    assert!(separate.stdout.is_empty());
    assert_eq!(fs::read(&old_manifest).expect("old manifest"), sentinel);
    let mut report_json: Value =
        serde_json::from_slice(&fs::read(&report).expect("report")).expect("report JSON");
    let mut baseline_json = serde_json::to_value(&baseline).expect("baseline JSON");
    strip_elapsed_json(&mut report_json);
    strip_elapsed_json(&mut baseline_json);
    assert_eq!(
        report_json["units"], baseline_json["units"],
        "the delivered report lists the same units as the library baseline"
    );
    assert_eq!(
        report_json["execution"], baseline_json["execution"],
        "the delivered report has the same execution as the library baseline"
    );
    let written = report_json["units"]
        .as_array()
        .expect("units")
        .iter()
        .find(|unit| unit["relative_path"] == json!(relative))
        .expect("the baselined source unit is in the report");
    assert_eq!(written["outcome"], json!({ "kind": "written" }));
    assert_eq!(written["text_digest"], json!(digest.0));

    let fresh = work.0.join("both.json");
    let both = run_source_tree(&[
        "--input",
        fixture.to_str().unwrap(),
        "--output-dir",
        work.0.join("both_tree").to_str().unwrap(),
        "--output",
        fresh.to_str().unwrap(),
        "--manifest",
        fresh.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        both.status.code(),
        Some(1),
        "the second exclusive create fails; stderr={}",
        String::from_utf8_lossy(&both.stderr)
    );
    assert!(both.stdout.is_empty());
    let aux_bytes = fs::read(&fresh).expect("auxiliary manifest remains");
    assert!(
        aux_bytes.iter().filter(|byte| **byte == b'\n').count() > 1,
        "the auxiliary pretty document is not replaced by the compact report"
    );
    serde_json::from_slice::<Value>(&aux_bytes).expect("auxiliary manifest is JSON");
    assert_io_create(&both.stderr);
    assert!(work.0.join("both_tree/sources").is_dir());
}

fn assert_io_create(stderr: &[u8]) {
    let error: Value = serde_json::from_slice(stderr).expect("stderr error JSON");
    assert_eq!(error["status"], json!("error"));
    assert_eq!(error["error"]["kind"], json!("io"));
    assert_eq!(error["error"]["operation"], json!("cli_create_output"));
}

fn output_bytes_partial(execution: &ExecutionReport) -> bool {
    matches!(
        execution,
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded {
                dimension: BudgetDimension::OutputBytes,
            },
            ..
        }
    )
}

fn export_tree(fixture: &Path, output: &Path, output_bytes: Option<u64>) -> SourceTreeManifest {
    let override_value;
    let overrides: &[BudgetOverride] = match output_bytes {
        Some(limit) => {
            override_value = BudgetOverride::new("output_bytes", limit).expect("override");
            std::slice::from_ref(&override_value)
        }
        None => &[],
    };
    let mut budget = bulk_budget(overrides)
        .expect("bulk budget")
        .with_facts_cache(jarde::FactsCache::current(jarde::BULK_FACTS_CAPACITY));
    let engine = Engine::new();
    let snap = engine
        .open(ArtifactInput::Path(fixture.to_path_buf()), &mut budget)
        .expect("open fixture");
    let request = SourceTreeRequest {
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
        workers: 1,
        class_limits: Some(task_limits(&[]).expect("task limits")),
        style: jarde::EmissionStyle::Ergonomic,
    };
    engine
        .export_source_tree(slice::from_ref(&snap), &request, output, &mut budget)
        .expect("library export_source_tree")
}

fn run_source_tree(args: &[&str]) -> std::process::Output {
    let mut command = Command::new(cli());
    command.arg("source-tree");
    command.args(args);
    command.output().expect("run jarde-cli source-tree")
}

fn assert_partial_tree(manifest: &SourceTreeManifest, output: &Path) {
    assert!(output.is_dir(), "the partial tree is not rolled back");
    for unit in &manifest.units {
        let Some(relative) = unit.relative_path.as_deref() else {
            continue;
        };
        let file = output.join(relative);
        match &unit.outcome {
            SourceUnitOutcome::Written => {
                let bytes =
                    fs::read(&file).unwrap_or_else(|_| panic!("written unit missing: {relative}"));
                assert_eq!(bytes.len() as u64, unit.bytes_written, "{relative}");
            }
            SourceUnitOutcome::Stopped => {
                assert!(
                    !file.exists(),
                    "a stopped unit must not be written: {relative}"
                );
            }
            _ => {}
        }
    }
}
