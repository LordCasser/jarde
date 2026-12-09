//! CLI end-to-end tests for `--boot-jar` and `--boot-jmod` across all 6 environment-bearing
//! subcommands (`recover`, `class-source`, `composite`, `source-tree`, `focus`, `export`) and
//! input validation rejections.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_jarde-cli");
const EXIT_COMPLETE: i32 = 0;
const EXIT_USAGE: i32 = 2;

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "jarde-cli-{prefix}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn java_tool(name: &str) -> PathBuf {
    for var in ["JARDE_TEST_JAVA_HOME", "JAVA_HOME"] {
        if let Some(home) = std::env::var_os(var) {
            let candidate = PathBuf::from(home).join("bin").join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(name)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in entries {
        let offset = u32::try_from(output.len()).unwrap();
        let crc = crc32(data);
        let size = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        output.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        output.extend_from_slice(&20_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&crc.to_le_bytes());
        output.extend_from_slice(&size.to_le_bytes());
        output.extend_from_slice(&size.to_le_bytes());
        output.extend_from_slice(&name_len.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(name);
        output.extend_from_slice(data);

        directory.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        directory.extend_from_slice(&20_u16.to_le_bytes());
        directory.extend_from_slice(&20_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&crc.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&name_len.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u16.to_le_bytes());
        directory.extend_from_slice(&0_u32.to_le_bytes());
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name);
    }
    let dir_offset = u32::try_from(output.len()).unwrap();
    let dir_size = u32::try_from(directory.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    output.extend_from_slice(&directory);
    output.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&dir_size.to_le_bytes());
    output.extend_from_slice(&dir_offset.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output
}

fn build_stored_jmod(class_entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let owned: Vec<(Vec<u8>, &[u8])> = class_entries
        .iter()
        .map(|(name, data)| {
            let mut prefixed = b"classes/".to_vec();
            prefixed.extend_from_slice(name);
            (prefixed, *data)
        })
        .collect();
    let refs: Vec<(&[u8], &[u8])> = owned
        .iter()
        .map(|(name, data)| (name.as_slice(), *data))
        .collect();
    let mut out = b"JM\x01\x00".to_vec();
    out.extend_from_slice(&build_stored_zip(&refs));
    out
}

fn compile_java8(dir: &Path, cp: Option<&Path>, sources: &[(&str, &str)]) {
    let mut paths = Vec::new();
    for (rel, content) in sources {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, content).unwrap();
        paths.push(p);
    }
    let mut cmd = Command::new(java_tool("javac"));
    cmd.args(["--release", "8", "-g:none"]);
    if let Some(cp) = cp {
        cmd.arg("-cp").arg(cp);
    }
    cmd.arg("-d").arg(dir).args(&paths);
    let out = cmd.output().expect("javac starts");
    assert!(
        out.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("jarde-cli starts")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 test path")
}

fn stderr_error_code(output: &Output) -> String {
    let doc: Value = serde_json::from_slice(&output.stderr).unwrap_or_else(|e| {
        panic!(
            "stderr is not JSON ({e}):\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    doc["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("missing error.code in stderr: {doc}"))
        .to_owned()
}

struct BootFixture {
    _scratch: ScratchDir,
    app_jar: PathBuf,
    clean_app_jar: PathBuf,
    boot_jar: PathBuf,
    boot_jmod: PathBuf,
    caller_class: PathBuf,
    boot_jmod_snapshot_id: String,
    scratch_root: PathBuf,
}

fn build_fixture(prefix: &str) -> BootFixture {
    let scratch = ScratchDir::new(prefix);
    let boot_dir = scratch.path().join("boot_cls");
    let conflict_dir = scratch.path().join("conflict_cls");
    let app_dir = scratch.path().join("app_cls");
    fs::create_dir_all(&boot_dir).unwrap();
    fs::create_dir_all(&conflict_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();

    compile_java8(
        &boot_dir,
        None,
        &[
            (
                "bootdemo/Base.java",
                "package bootdemo; public class Base {}",
            ),
            (
                "bootdemo/Boxed.java",
                "package bootdemo; public class Boxed extends Base {}",
            ),
        ],
    );
    compile_java8(
        &conflict_dir,
        None,
        &[(
            "bootdemo/Boxed.java",
            "package bootdemo; public class Boxed {}",
        )],
    );
    compile_java8(
        &app_dir,
        Some(&boot_dir),
        &[(
            "app/Caller.java",
            r#"package app;
import bootdemo.Base;
import bootdemo.Boxed;
import java.io.PrintStream;
public class Caller {
    public static Base widen(Boxed value) {
        PrintStream out = java.lang.System.out;
        if (value == null) {
            out.println(3.14);
        }
        return value;
    }
}
"#,
        )],
    );

    let base_bytes = fs::read(boot_dir.join("bootdemo/Base.class")).unwrap();
    let boot_boxed_bytes = fs::read(boot_dir.join("bootdemo/Boxed.class")).unwrap();
    let app_boxed_bytes = fs::read(conflict_dir.join("bootdemo/Boxed.class")).unwrap();
    let caller_bytes = fs::read(app_dir.join("app/Caller.class")).unwrap();

    let app_jar = scratch.path().join("app.jar");
    let clean_app_jar = scratch.path().join("clean_app.jar");
    let boot_jar = scratch.path().join("boot.jar");
    let boot_jmod = scratch.path().join("boot.jmod");
    let caller_class = scratch.path().join("Caller.class");

    fs::write(
        &app_jar,
        build_stored_zip(&[
            (b"app/Caller.class", &caller_bytes),
            (b"bootdemo/Boxed.class", &app_boxed_bytes),
        ]),
    )
    .unwrap();
    fs::write(
        &clean_app_jar,
        build_stored_zip(&[(b"app/Caller.class", &caller_bytes)]),
    )
    .unwrap();
    fs::write(
        &boot_jar,
        build_stored_zip(&[
            (b"bootdemo/Base.class", &base_bytes),
            (b"bootdemo/Boxed.class", &boot_boxed_bytes),
        ]),
    )
    .unwrap();
    let jmod_bytes = build_stored_jmod(&[
        (b"bootdemo/Base.class", &base_bytes),
        (b"bootdemo/Boxed.class", &boot_boxed_bytes),
    ]);
    fs::write(&boot_jmod, &jmod_bytes).unwrap();
    fs::write(&caller_class, &caller_bytes).unwrap();

    let boot_jmod_snapshot_id = jarde::Engine::new()
        .open(
            jarde::ArtifactInput::bytes(jmod_bytes),
            &mut jarde::task_budget(&[]).unwrap(),
        )
        .unwrap()
        .id()
        .0
        .clone();

    let scratch_root = scratch.path().to_path_buf();
    BootFixture {
        _scratch: scratch,
        app_jar,
        clean_app_jar,
        boot_jar,
        boot_jmod,
        caller_class,
        boot_jmod_snapshot_id,
        scratch_root,
    }
}

#[test]
fn all_six_cli_subcommands_wire_boot_jar_and_boot_jmod_parent_first() {
    let fx = build_fixture("six-cmds");

    // 1. `recover` with --boot-jmod and --boot-jar
    for (flag, boot_path) in [("--boot-jmod", &fx.boot_jmod), ("--boot-jar", &fx.boot_jar)] {
        let out = run_cli(&[
            "recover",
            "--input",
            path_str(&fx.app_jar),
            "--class-name",
            "app/Caller",
            "--method-name",
            "widen",
            "--descriptor",
            "(Lbootdemo/Boxed;)Lbootdemo/Base;",
            flag,
            path_str(boot_path),
            "--format",
            "json",
        ]);
        assert_eq!(
            out.status.code(),
            Some(EXIT_COMPLETE),
            "recover {flag} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let doc: Value = serde_json::from_slice(&out.stdout).expect("recover json");
        let rec = &doc["recovered"]["recovery"];
        assert_eq!(rec["quality"], "structured", "recover {flag}: {doc}");
        let text = rec["text"].as_str().unwrap();
        assert!(text.contains("return arg0;"), "recover {flag}: {text}");
        assert!(!text.contains("@bytecode"), "recover {flag}: {text}");
    }

    // 2. `class-source` with --boot-jmod and --boot-jar (+ ergonomic guard check!)
    for (flag, boot_path) in [("--boot-jmod", &fx.boot_jmod), ("--boot-jar", &fx.boot_jar)] {
        let out = run_cli(&[
            "class-source",
            "--input",
            path_str(&fx.app_jar),
            "--class",
            "app/Caller",
            flag,
            path_str(boot_path),
            "--style",
            "ergonomic",
            "--format",
            "json",
        ]);
        assert_eq!(
            out.status.code(),
            Some(EXIT_COMPLETE),
            "class-source {flag} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let doc: Value = serde_json::from_slice(&out.stdout).expect("class-source json");
        assert_eq!(doc["execution"]["status"], "complete");
        let text = doc["text"].as_str().unwrap();
        assert!(text.contains("return arg0;"), "class-source {flag}: {text}");
        assert!(!text.contains("@bytecode"), "class-source {flag}: {text}");
        assert!(
            !text.contains("import "),
            "class-source {flag} ergonomic must skip imports under boot domain:\n{text}"
        );
        assert!(
            text.contains("java.io.PrintStream"),
            "class-source {flag} ergonomic must keep FQCN:\n{text}"
        );
    }

    // 3. `composite`:
    //    (a) Stage 2 `--resolve` with `--boot-jmod` resolves `bootdemo/Boxed` to the boot JMOD!
    let comp_resolve = run_cli(&[
        "composite",
        "--input",
        path_str(&fx.app_jar),
        "--class-name",
        "bootdemo/Boxed",
        "--consumer",
        "type",
        "--resolve",
        "--boot-jmod",
        path_str(&fx.boot_jmod),
        "--format",
        "json",
    ]);
    assert_eq!(
        comp_resolve.status.code(),
        Some(EXIT_COMPLETE),
        "composite --resolve failed:\n{}",
        String::from_utf8_lossy(&comp_resolve.stderr)
    );
    let comp_doc: Value = serde_json::from_slice(&comp_resolve.stdout).expect("composite json");
    assert_eq!(comp_doc["execution"]["status"], "complete");
    let items = comp_doc["items"].as_array().expect("composite items");
    assert!(!items.is_empty(), "composite expected items: {comp_doc}");
    let resolved_item = items
        .iter()
        .find_map(|item| item["resolution"]["report"]["resolved"].as_object())
        .unwrap_or_else(|| panic!("resolved bootdemo/Boxed in composite: {comp_doc}"));
    assert_eq!(resolved_item["loader"], "boot");
    assert_eq!(
        resolved_item["definition"]["location"]["entry"]["origin"]["snapshot"],
        fx.boot_jmod_snapshot_id
    );

    //    (b) Stage 3 `--recover-mode class-source` with `--boot-jar` recovers `widen` cleanly!
    let comp_recover = run_cli(&[
        "composite",
        "--input",
        path_str(&fx.app_jar),
        "--class-name",
        "bootdemo/Boxed",
        "--consumer",
        "type",
        "--recover-mode",
        "class-source",
        "--boot-jar",
        path_str(&fx.boot_jar),
        "--format",
        "json",
    ]);
    assert_eq!(
        comp_recover.status.code(),
        Some(EXIT_COMPLETE),
        "composite --recover-mode failed:\n{}",
        String::from_utf8_lossy(&comp_recover.stderr)
    );
    let comp_rec_doc: Value =
        serde_json::from_slice(&comp_recover.stdout).expect("composite recover json");
    let comp_rec_str = comp_rec_doc.to_string();
    assert!(
        comp_rec_str.contains("return arg0;"),
        "composite Stage 3 should recover widen via boot JAR: {comp_rec_doc}"
    );

    // 4. `source-tree` with `--boot-jmod` (bulk budget preserved + ergonomic conservative guard)
    let st_out_dir = fx.scratch_root.join("source_tree_out");
    let st_out = run_cli(&[
        "source-tree",
        "--input",
        path_str(&fx.clean_app_jar),
        "--boot-jmod",
        path_str(&fx.boot_jmod),
        "--output-dir",
        path_str(&st_out_dir),
        "--style",
        "ergonomic",
        "--format",
        "json",
    ]);
    assert_eq!(
        st_out.status.code(),
        Some(EXIT_COMPLETE),
        "source-tree failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&st_out.stdout),
        String::from_utf8_lossy(&st_out.stderr)
    );
    let caller_java = fs::read_to_string(st_out_dir.join("sources/app/Caller.java"))
        .expect("read exported Caller.java");
    assert!(caller_java.contains("return arg0;"), "{caller_java}");
    assert!(!caller_java.contains("@bytecode"), "{caller_java}");
    assert!(
        !caller_java.contains("import "),
        "source-tree ergonomic with --boot-jmod must not emit imports:\n{caller_java}"
    );
    assert!(caller_java.contains("java.io.PrintStream"), "{caller_java}");

    // 5. `focus`: both in-memory `focus(&content)` and `--output-dir` `export_hot_region(&content)`
    let focus_out = run_cli(&[
        "focus",
        "--input",
        path_str(&fx.app_jar),
        "--class-name",
        "app/Caller",
        "--recover",
        "classes",
        "--boot-jmod",
        path_str(&fx.boot_jmod),
        "--format",
        "json",
    ]);
    assert_eq!(
        focus_out.status.code(),
        Some(EXIT_COMPLETE),
        "focus failed:\n{}",
        String::from_utf8_lossy(&focus_out.stderr)
    );
    let focus_doc: Value = serde_json::from_slice(&focus_out.stdout).expect("focus json");
    assert_eq!(focus_doc["execution"]["status"], "complete");
    let focus_text = focus_doc["class_slices"][0]["text"]
        .as_str()
        .expect("focus class slice text");
    assert!(focus_text.contains("return arg0;"), "{focus_text}");
    assert!(!focus_text.contains("@bytecode"), "{focus_text}");
    assert!(
        !focus_text.contains("import "),
        "focus ergonomic with --boot-jmod must not emit imports:\n{focus_text}"
    );
    assert!(focus_text.contains("java.io.PrintStream"), "{focus_text}");

    let focus_export_dir = fx.scratch_root.join("focus_export_out");
    let focus_export_out = run_cli(&[
        "focus",
        "--input",
        path_str(&fx.app_jar),
        "--class-name",
        "app/Caller",
        "--recover",
        "classes",
        "--boot-jar",
        path_str(&fx.boot_jar),
        "--output-dir",
        path_str(&focus_export_dir),
        "--format",
        "json",
    ]);
    assert_eq!(
        focus_export_out.status.code(),
        Some(EXIT_COMPLETE),
        "focus --output-dir failed:\n{}",
        String::from_utf8_lossy(&focus_export_out.stderr)
    );
    let focus_exported_java = fs::read_to_string(focus_export_dir.join("sources/app/Caller.java"))
        .expect("read focus exported Caller.java");
    assert!(
        focus_exported_java.contains("return arg0;"),
        "{focus_exported_java}"
    );
    assert!(
        !focus_exported_java.contains("import "),
        "{focus_exported_java}"
    );

    // 6. `export` with `--boot-jmod`
    let export_jsonl = fx.scratch_root.join("export.jsonl");
    let export_out = run_cli(&[
        "export",
        "--input",
        path_str(&fx.clean_app_jar),
        "--boot-jmod",
        path_str(&fx.boot_jmod),
        "--output",
        path_str(&export_jsonl),
    ]);
    assert_eq!(
        export_out.status.code(),
        Some(EXIT_COMPLETE),
        "export failed:\n{}",
        String::from_utf8_lossy(&export_out.stderr)
    );
    let jsonl_text = fs::read_to_string(&export_jsonl).expect("read export jsonl");
    let mut found_widen_structured = false;
    let mut found_final_complete = false;
    let widen_bytes = serde_json::json!(b"widen".to_vec());
    for line in jsonl_text.lines() {
        let rec: Value = serde_json::from_str(line).expect("valid jsonl line");
        if rec["kind"] == "method" && rec["method"]["name"] == widen_bytes {
            let recovery = &rec["delivery"]["recovery"];
            assert_eq!(recovery["quality"], "structured", "{rec}");
            assert!(
                recovery["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("return arg0;"),
                "{rec}"
            );
            found_widen_structured = true;
        }
        if rec["kind"] == "final" {
            assert_eq!(rec["summary"]["execution"]["status"], "complete", "{rec}");
            found_final_complete = true;
        }
    }
    assert!(
        found_widen_structured,
        "missing widen method in export:\n{jsonl_text}"
    );
    assert!(
        found_final_complete,
        "missing complete final record in export"
    );
}

#[test]
fn cli_boot_argument_rejections_and_kind_checks() {
    let fx = build_fixture("rejections");

    // 1. `composite` without `--resolve` / `--recover-mode` rejects `--boot-jar`.
    let out = run_cli(&[
        "composite",
        "--input",
        path_str(&fx.app_jar),
        "--class-name",
        "bootdemo/Boxed",
        "--consumer",
        "type",
        "--boot-jar",
        path_str(&fx.boot_jar),
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(EXIT_USAGE));
    assert_eq!(stderr_error_code(&out), "cli_boot_without_environment");

    // 2. Non-ZIP boot file (standalone `.class`) is rejected up front with `cli_boot_archive_not_zip`.
    for flag in ["--boot-jar", "--boot-jmod"] {
        let out = run_cli(&[
            "class-source",
            "--input",
            path_str(&fx.app_jar),
            "--class",
            "app/Caller",
            flag,
            path_str(&fx.caller_class),
            "--format",
            "json",
        ]);
        assert_eq!(out.status.code(), Some(EXIT_USAGE));
        assert_eq!(stderr_error_code(&out), "cli_boot_archive_not_zip");
    }

    // `export` with non-ZIP boot file rejects before creating `--output`.
    let bad_export_path = fx.scratch_root.join("must_not_exist.jsonl");
    let bad_export = run_cli(&[
        "export",
        "--input",
        path_str(&fx.app_jar),
        "--boot-jar",
        path_str(&fx.caller_class),
        "--output",
        path_str(&bad_export_path),
    ]);
    assert_eq!(bad_export.status.code(), Some(EXIT_USAGE));
    assert_eq!(stderr_error_code(&bad_export), "cli_boot_archive_not_zip");
    assert!(
        !bad_export_path.exists(),
        "export must not create output file when boot archive fails validation"
    );

    // 3. Combining `--boot-jar` and `--boot-jmod` is rejected by clap.
    let conflict = run_cli(&[
        "class-source",
        "--input",
        path_str(&fx.app_jar),
        "--class",
        "app/Caller",
        "--boot-jar",
        path_str(&fx.boot_jar),
        "--boot-jmod",
        path_str(&fx.boot_jmod),
    ]);
    assert_eq!(conflict.status.code(), Some(EXIT_USAGE));

    // 4. Primary snapshot kind mismatch against `plain-jar` / `single-class` with `--boot-jar`.
    let mismatch_plain = run_cli(&[
        "class-source",
        "--input",
        path_str(&fx.caller_class),
        "--class",
        "app/Caller",
        "--policy",
        "plain-jar",
        "--boot-jar",
        path_str(&fx.boot_jar),
        "--format",
        "json",
    ]);
    assert_eq!(mismatch_plain.status.code(), Some(EXIT_USAGE));
    assert_eq!(
        stderr_error_code(&mismatch_plain),
        "environment_policy_snapshot_kind_mismatch"
    );

    let mismatch_single = run_cli(&[
        "class-source",
        "--input",
        path_str(&fx.app_jar),
        "--class",
        "app/Caller",
        "--policy",
        "single-class",
        "--boot-jar",
        path_str(&fx.boot_jar),
        "--format",
        "json",
    ]);
    assert_eq!(mismatch_single.status.code(), Some(EXIT_USAGE));
    assert_eq!(
        stderr_error_code(&mismatch_single),
        "environment_policy_snapshot_kind_mismatch"
    );

    // 5. Reserved `--loader boot` collision with `--boot-jar`.
    let loader_collision = run_cli(&[
        "class-source",
        "--input",
        path_str(&fx.app_jar),
        "--class",
        "app/Caller",
        "--loader",
        "boot",
        "--boot-jar",
        path_str(&fx.boot_jar),
        "--format",
        "json",
    ]);
    assert_eq!(loader_collision.status.code(), Some(EXIT_USAGE));
    assert_eq!(
        stderr_error_code(&loader_collision),
        "boot_domain_loader_collision"
    );
}
