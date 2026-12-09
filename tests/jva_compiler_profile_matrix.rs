//! JV-A: Compiler-profile semantic regression matrix separating native `javac 8`,
//! modern `javac --release 8`, and native modern `javac` under isolated-classpath
//! verbatim whole-class recompilation, `-Xverify:all`, runtime/exception/side-effect
//! parity, reflection metadata parity, explicit per-category accounting, and negative controls.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use jarde::*;
use jarde_jvm::ir::Quality;
use jarde_reader::budget::{Budget, CancellationToken, Limits};
use jarde_reader::model::ExecutionReport;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("jarde-jva-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone, Debug)]
struct CompilerProfile {
    id: &'static str,
    javac: PathBuf,
    java: PathBuf,
    compiler_version: String,
    release_flag: Option<u16>,
    replay_version: String,
    replay_feature: u16,
}

impl CompilerProfile {
    fn runtime_profile(&self) -> RuntimeProfile {
        RuntimeProfile {
            java_release: self.release_flag.unwrap_or(self.replay_feature),
            multi_release: MultiReleasePolicy::Disabled,
            layout: LayoutMode::Generic,
        }
    }

    fn record_input(&self, case: &str, bytes: &[u8]) -> String {
        let class_major = u16::from_be_bytes([bytes[6], bytes[7]]);
        let digest = blake3::hash(bytes).to_hex().to_string();
        eprintln!(
            "{}/{case}: compiler={} input_digest={digest} class_major={class_major} engine_release={} replay_version={} replay_feature={}",
            self.id,
            self.compiler_version,
            self.runtime_profile().java_release,
            self.replay_version,
            self.replay_feature
        );
        digest
    }
}

#[derive(Clone, Debug, Default)]
struct CaseOutcome {
    profile: &'static str,
    case: &'static str,
    compiler_version: String,
    input_digest: String,
    generated: bool,
    compiled: bool,
    verified: bool,
    runtime_matched: bool,
    metadata_matched: bool,
    unrecovered_members: usize,
    refused: bool,
    skipped_missing_tool: bool,
    tool_error: Option<ToolError>,
    incomparable: bool,
}

impl CaseOutcome {
    fn run(
        profile: &CompilerProfile,
        case: &'static str,
        steps: impl FnOnce(&mut Self) -> ToolResult<()>,
    ) -> Self {
        let mut row = Self {
            profile: profile.id,
            case,
            compiler_version: profile.compiler_version.clone(),
            ..Self::default()
        };
        row.tool_error = steps(&mut row).err();
        row
    }

    fn passed(&self) -> bool {
        self.generated
            && self.compiled
            && self.verified
            && self.runtime_matched
            && self.metadata_matched
            && self.unrecovered_members == 0
            && !self.refused
            && !self.skipped_missing_tool
            && self.tool_error.is_none()
            && !self.incomparable
    }
}

#[derive(Default, Debug)]
struct MatrixLedger {
    passed: usize,
    refused: usize,
    skipped_missing_tool: usize,
    timed_out: usize,
    incomparable: usize,
    failed: usize,
    outcomes: Vec<CaseOutcome>,
}

impl MatrixLedger {
    fn record(&mut self, outcome: CaseOutcome) {
        if outcome.skipped_missing_tool {
            self.skipped_missing_tool += 1;
        } else if let Some(error) = &outcome.tool_error {
            match error {
                ToolError::TimedOut { .. } => self.timed_out += 1,
                ToolError::Failed { .. } => self.failed += 1,
            }
        } else if outcome.refused {
            self.refused += 1;
        } else if outcome.incomparable {
            self.incomparable += 1;
        } else if outcome.passed() {
            self.passed += 1;
        } else {
            self.failed += 1;
        }
        self.outcomes.push(outcome);
    }
}

fn tool_version(javac: &Path) -> String {
    let out = run_bounded(
        Command::new(javac).arg("-version"),
        "compiler identity",
        STEP_LIMIT,
    )
    .unwrap_or_else(|e| panic!("query compiler version from {}: {e:?}", javac.display()));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let combined = format!("{stdout}{stderr}").trim().to_owned();
    assert!(
        !combined.is_empty(),
        "{} reported an empty version",
        javac.display()
    );
    combined
}

fn replay_identity(java: &Path) -> (String, u16) {
    let out = run_bounded(
        Command::new(java).args(["-XshowSettings:properties", "-version"]),
        "replay identity",
        STEP_LIMIT,
    )
    .unwrap_or_else(|e| panic!("query JVM settings from {}: {e:?}", java.display()));
    let settings = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{}: {settings}", java.display());
    let property = |name: &str| {
        settings
            .lines()
            .find_map(|line| {
                let (key, value) = line.trim().split_once(" = ")?;
                (key == name && !value.is_empty()).then_some(value)
            })
            .unwrap_or_else(|| panic!("{} did not report {name}", java.display()))
    };
    let spec = property("java.specification.version");
    let feature = spec
        .strip_prefix("1.")
        .unwrap_or(spec)
        .parse()
        .unwrap_or_else(|e| {
            panic!(
                "{} reports java.specification.version={spec}: {e}",
                java.display()
            )
        });
    (property("java.runtime.version").to_owned(), feature)
}

fn discover_native_java8_home() -> Option<PathBuf> {
    if let Ok(home) = std::env::var("JAVA8_HOME") {
        let p = PathBuf::from(home);
        if p.join("bin/javac").is_file() && p.join("bin/java").is_file() {
            return Some(p);
        }
    }
    let out = match run_bounded(
        Command::new("/usr/libexec/java_home").args(["-v", "1.8"]),
        "discover Java 8",
        STEP_LIMIT,
    ) {
        Ok(output) => output,
        Err(ToolError::Failed { .. }) => return None,
        Err(error) => panic!("Java 8 discovery timed out: {error:?}"),
    };
    let home = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    (home.join("bin/javac").is_file() && home.join("bin/java").is_file()).then_some(home)
}

fn discover_profiles() -> (Option<CompilerProfile>, CompilerProfile, CompilerProfile) {
    let native8 = discover_native_java8_home().map(|home| {
        let javac = home.join("bin/javac");
        let java = home.join("bin/java");
        let ver = tool_version(&javac);
        let (replay_version, replay_feature) = replay_identity(&java);
        assert_eq!(replay_feature, 8, "expected Java 8 at {}", java.display());
        CompilerProfile {
            id: "native-javac8",
            javac,
            java,
            compiler_version: ver,
            release_flag: None,
            replay_version,
            replay_feature,
        }
    });

    let modern_javac = PathBuf::from("javac");
    let modern_java = PathBuf::from("java");
    let modern_ver = tool_version(&modern_javac);

    let (replay_version, replay_feature) = replay_identity(&modern_java);
    let modern_native = CompilerProfile {
        id: "modern-javac-native",
        javac: modern_javac,
        java: modern_java,
        compiler_version: modern_ver,
        release_flag: None,
        replay_version,
        replay_feature,
    };
    let modern_rel8 = CompilerProfile {
        id: "modern-javac-release8",
        release_flag: Some(8),
        ..modern_native.clone()
    };

    (native8, modern_rel8, modern_native)
}

const STEP_LIMIT: Duration = Duration::from_secs(30);

type ToolResult<T> = std::result::Result<T, ToolError>;

#[derive(Clone, Debug)]
enum ToolError {
    TimedOut { stage: &'static str, output: Output },
    Failed { stage: &'static str, detail: String },
}

fn run_bounded(cmd: &mut Command, stage: &'static str, limit: Duration) -> ToolResult<Output> {
    let capture = TempDir::new("tool-output");
    let stdout = capture.path().join("stdout");
    let stderr = capture.path().join("stderr");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(fs::File::create(&stdout).expect("create stdout capture"))
        .stderr(fs::File::create(&stderr).expect("create stderr capture"))
        .spawn()
        .map_err(|e| ToolError::Failed {
            stage,
            detail: e.to_string(),
        })?;
    let deadline = Instant::now() + limit;
    let captured = |status| Output {
        status,
        stdout: fs::read(&stdout).expect("read stdout capture"),
        stderr: fs::read(&stderr).expect("read stderr capture"),
    };
    loop {
        if let Some(status) = child.try_wait().expect("poll tool") {
            let output = captured(status);
            return if status.success() {
                Ok(output)
            } else {
                Err(ToolError::Failed {
                    stage,
                    detail: format!("{output:?}"),
                })
            };
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            child.kill().expect("kill timed-out tool");
            let status = child.wait().expect("reap timed-out tool");
            return Err(ToolError::TimedOut {
                stage,
                output: captured(status),
            });
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn compile_files(
    profile: &CompilerProfile,
    dir: &Path,
    files: &[(&str, &str)],
    stage: &'static str,
) -> ToolResult<()> {
    let mut paths = Vec::with_capacity(files.len());
    for (rel, content) in files {
        let full = dir.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create source parent dir");
        }
        fs::write(&full, content).expect("write java file");
        paths.push(full);
    }
    let mut cmd = Command::new(&profile.javac);
    if let Some(rel) = profile.release_flag {
        cmd.arg("--release").arg(rel.to_string());
    }
    cmd.arg("-cp").arg(dir).arg("-d").arg(dir);
    for p in &paths {
        cmd.arg(p);
    }
    run_bounded(&mut cmd, stage, STEP_LIMIT).map(|_| ())
}

fn run_verified(
    profile: &CompilerProfile,
    classpath: &Path,
    main_class: &str,
    stage: &'static str,
    limit: Duration,
) -> ToolResult<String> {
    let mut cmd = Command::new(&profile.java);
    cmd.arg("-Xverify:all")
        .arg("-cp")
        .arg(classpath)
        .arg(main_class);
    let output = run_bounded(&mut cmd, stage, limit)?;
    Ok(String::from_utf8(output.stdout).expect("utf-8 stdout"))
}

fn zip_directory_classes(dir: &Path) -> Vec<u8> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    fn collect(root: &Path, current: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut children: Vec<PathBuf> = fs::read_dir(current)
            .expect("read dir")
            .map(|e| e.expect("dir entry").path())
            .collect();
        children.sort();
        for path in children {
            if path.is_dir() {
                collect(root, &path, out);
            } else if path.extension().and_then(|s| s.to_str()) == Some("class") {
                let rel = path
                    .strip_prefix(root)
                    .expect("strip prefix")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, fs::read(&path).expect("read class")));
            }
        }
    }
    collect(dir, dir, &mut entries);
    build_stored_zip(&entries)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = u32::try_from(out.len()).expect("zip offset fits u32");
        let name_bytes = name.as_bytes();
        let checksum = crc32(data);
        let len = u32::try_from(data.len()).expect("entry len fits u32");
        let name_len = u16::try_from(name_bytes.len()).expect("name len fits u16");

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&checksum.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = u32::try_from(out.len()).expect("cd offset fits u32");
    let cd_size = u32::try_from(central.len()).expect("cd size fits u32");
    let count = u16::try_from(entries.len()).expect("entry count fits u16");
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn recover_class_from_jar(
    jar_bytes: &[u8],
    internal_name: &str,
    profile: &CompilerProfile,
    evidence: RecoveryEvidenceRequest,
) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(jar_bytes.to_vec()), &mut budget)
        .expect("open jar");
    let req = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(internal_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::PlainJar,
            profile: profile.runtime_profile(),
            loader: LoaderId("app".to_owned()),
        },
    };
    match engine
        .class_source_with_evidence(slice::from_ref(&snapshot), &req, &evidence, &mut budget)
        .expect("class_source")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("expected Performed class source for {internal_name}, got {other:?}"),
    }
}

struct SemanticCase {
    name: &'static str,
    /// Whether this case is included in the `modern-javac-native` whole-class recompile subset.
    /// Java 8 profiles claim every case. Modern native claims a case only after its verbatim
    /// recompile and `-Xverify:all` replay match the original class.
    claimed_on_modern_native: bool,
    target_internal: &'static str,
    target_java_rel: &'static str,
    target_class_rel: &'static str,
    support_files: &'static [(&'static str, &'static str)],
    target_source: &'static str,
    runner_rel: &'static str,
    runner_main: &'static str,
    runner_source: &'static str,
}

/// Compiles the untouched source set with `profile` and reads back the target class. This is the
/// only input path for every ledger row, comparable or not: an `incomparable` row still carries
/// the digest of a class this profile really produced. A failing compile or read is a failure,
/// never an `incomparable` observation.
fn execute_case(
    profile: &CompilerProfile,
    case: &SemanticCase,
    comparable: bool,
    replay_limit: Duration,
) -> CaseOutcome {
    CaseOutcome::run(profile, case.name, |row| {
        let orig_dir = TempDir::new(case.name);
        let mut orig_files: Vec<(&str, &str)> = case.support_files.to_vec();
        orig_files.push((case.target_java_rel, case.target_source));
        orig_files.push((case.runner_rel, case.runner_source));
        compile_files(profile, orig_dir.path(), &orig_files, "original compile")?;
        let original_bytes =
            fs::read(orig_dir.path().join(case.target_class_rel)).expect("read original class");
        row.input_digest = profile.record_input(case.name, &original_bytes);
        if !comparable {
            row.incomparable = true;
            return Ok(());
        }
        let original_out = run_verified(
            profile,
            orig_dir.path(),
            case.runner_main,
            "original replay",
            replay_limit,
        )?;

        // Package the compiled target + support classes into a closed JAR (excluding Runner).
        let jar_bytes = {
            let mut entries = Vec::new();
            let target_entry = case.target_class_rel.replace('\\', "/");
            entries.push((target_entry, original_bytes));
            for (rel, _) in case.support_files {
                let class_rel = rel.replace(".java", ".class");
                let full = orig_dir.path().join(&class_rel);
                if full.is_file() {
                    entries.push((class_rel, fs::read(&full).expect("read support class")));
                }
            }
            build_stored_zip(&entries)
        };

        // Verify essential vs all evidence selection produces identical class text!
        let report_ess = recover_class_from_jar(
            &jar_bytes,
            case.target_internal,
            profile,
            RecoveryEvidenceRequest::essential(),
        );
        let report_all = recover_class_from_jar(
            &jar_bytes,
            case.target_internal,
            profile,
            RecoveryEvidenceRequest::all(),
        );
        assert_eq!(
            report_ess.text, report_all.text,
            "{}/{}: essential vs all evidence must produce identical recovered class text",
            profile.id, case.name
        );
        if case.name == "capture_order_and_context" {
            assert_capture_order_physical_report(profile, &report_all);
        }

        row.unrecovered_members = report_all
            .methods
            .iter()
            .filter(|m| match &m.outcome {
                ClassSourceOutcome::Recovered { report, .. } => {
                    report.quality != Quality::Structured || report.text.contains("@bytecode")
                }
                ClassSourceOutcome::NoBody => false,
                _ => true,
            })
            .count();

        row.generated = matches!(report_all.execution, ExecutionReport::Complete { .. })
            && !report_all.text.contains("@bytecode");

        // Recompile verbatim into a completely ISOLATED directory containing NO original .class files!
        let re_dir = TempDir::new(&format!("{}-re", case.name));
        let mut re_files: Vec<(&str, &str)> = case.support_files.to_vec();
        re_files.push((case.target_java_rel, report_all.text.as_str()));
        re_files.push((case.runner_rel, case.runner_source));
        compile_files(profile, re_dir.path(), &re_files, "recovered compile").inspect_err(
            |_| {
                eprintln!(
                    "RECOMPILE FAILED [{}/{}]:\n{}",
                    profile.id, case.name, report_all.text
                );
            },
        )?;
        row.compiled = true;
        let re_out = run_verified(
            profile,
            re_dir.path(),
            case.runner_main,
            "recovered replay",
            replay_limit,
        )?;
        row.verified = true;
        let orig_rt: Vec<&str> = original_out
            .lines()
            .filter(|l| !l.starts_with("META:"))
            .collect();
        let re_rt: Vec<&str> = re_out.lines().filter(|l| !l.starts_with("META:")).collect();
        let orig_meta: Vec<&str> = original_out
            .lines()
            .filter(|l| l.starts_with("META:"))
            .collect();
        let re_meta: Vec<&str> = re_out.lines().filter(|l| l.starts_with("META:")).collect();
        let rt_ok = orig_rt == re_rt;
        let meta_ok = orig_meta == re_meta;
        if !rt_ok || !meta_ok {
            eprintln!(
                "PARITY MISMATCH [{}/{}] (rt={rt_ok}, meta={meta_ok}):\n--- ORIG ---\n{}\n--- RECOMPILED ---\n{}\n--- SOURCE ---\n{}",
                profile.id, case.name, original_out, re_out, report_all.text
            );
        }
        row.runtime_matched = rt_ok;
        row.metadata_matched = meta_ok;
        if case.name == "capture_order_and_context" {
            assert_eq!(
                (orig_rt.len(), orig_meta.len(), re_rt.len(), re_meta.len()),
                (4, 1, 4, 1),
                "capture output is four runtime lines and one META line\n--- ORIG ---\n{original_out}--- RECOMPILED ---\n{re_out}"
            );
            assert!(
                rt_ok && meta_ok,
                "capture runtime and META lines must match"
            );
        }
        Ok(())
    })
}

/// Each caller's lambda record names a companion that remains a method of this class. That
/// companion's map names it, and the projected emission still carries the record's invokedynamic
/// BCI. Native javac 11 or newer uses a virtual handle for the instance companion; a Java 8
/// compilation, including `--release 8`, uses a special one.
fn assert_capture_order_physical_report(profile: &CompilerProfile, report: &ClassSourceReport) {
    let instance_kind = if profile.release_flag.is_none() && profile.replay_feature >= 11 {
        "REF_invokeVirtual"
    } else {
        "REF_invokeSpecial"
    };
    let mut saw_instance = false;
    let mut saw_static = false;
    for caller_name in ["makeFormatter", "staticAdder", "noCapture"] {
        let caller = report
            .methods
            .iter()
            .find(|method| method.item.name.raw().0.as_slice() == caller_name.as_bytes())
            .unwrap_or_else(|| panic!("missing {caller_name}"));
        let ClassSourceOutcome::Recovered {
            report: recovered, ..
        } = &caller.outcome
        else {
            panic!("{caller_name} retains its recovery: {:?}", caller.outcome);
        };
        let site = recovered
            .lambdas
            .iter()
            .find(|site| site.presented())
            .unwrap_or_else(|| {
                panic!("{caller_name} presents its lambda: {:?}", recovered.lambdas)
            });
        let implementation = site
            .implementation
            .as_deref()
            .unwrap_or_else(|| panic!("{caller_name} states an implementation handle"));
        let companion = report
            .methods
            .iter()
            .find(|method| {
                let name = String::from_utf8_lossy(&method.item.name.raw().0);
                method.item.name.raw().0.starts_with(b"lambda$")
                    && implementation.contains(&format!(".{name}("))
            })
            .unwrap_or_else(|| panic!("{caller_name} companion remains for {implementation}"));
        assert_eq!(
            (
                companion.item.identity.name.0.as_slice(),
                companion.item.identity.descriptor.0.as_slice()
            ),
            (
                companion.item.name.raw().0.as_slice(),
                companion.item.descriptor.raw().0.as_slice()
            ),
            "companion identity is its method-table name and descriptor"
        );
        let ClassSourceOutcome::Recovered {
            report: companion_report,
            ..
        } = &companion.outcome
        else {
            panic!("companion retains its recovery");
        };
        assert!(
            companion_report
                .source_map
                .segments()
                .iter()
                .any(|segment| {
                    segment.origin().primary().method() == Some(&companion.item.identity)
                }),
            "companion map names the physical method"
        );
        let expected = if companion.item.access_flags & 0x0008 == 0 {
            saw_instance = true;
            instance_kind
        } else {
            saw_static = true;
            "REF_invokeStatic"
        };
        assert!(
            implementation.ends_with(&format!(" ({expected})")),
            "{}/{} {caller_name}: {implementation}",
            profile.id,
            profile.replay_feature
        );
        let emission = report
            .projection_inputs
            .member_texts
            .iter()
            .find(|text| text.member == caller.item.index)
            .and_then(|text| text.emission.as_ref())
            .unwrap_or_else(|| panic!("{caller_name} projected emission\n{}", report.text));
        assert!(
            emission
                .segments
                .iter()
                .any(|segment| segment.bcis.contains(&site.use_site)),
            "{caller_name} emission misses BCI {}: {emission:?}",
            site.use_site
        );
    }
    assert!(saw_instance && saw_static, "{profile:?}");
}

fn cases() -> Vec<SemanticCase> {
    vec![
        SemanticCase {
            name: "capture_order_and_context",
            claimed_on_modern_native: true,
            target_internal: "jva/CaptureOrderAndContext",
            target_java_rel: "jva/CaptureOrderAndContext.java",
            target_class_rel: "jva/CaptureOrderAndContext.class",
            support_files: &[(
                "jva/TextFn.java",
                r#"package jva;

@FunctionalInterface
public interface TextFn {
    String apply(String input);
}
"#,
            )],
            target_source: r#"package jva;

import java.util.function.IntUnaryOperator;

public class CaptureOrderAndContext {
    private final String prefix;

    public CaptureOrderAndContext(String prefix) {
        this.prefix = prefix;
    }

    public TextFn makeFormatter(int tag, long scale, String sep) {
        return input -> this.prefix + sep + tag + sep + scale + sep + input;
    }

    public static IntUnaryOperator staticAdder(int base, int mult) {
        return x -> x * mult + base;
    }

    public static TextFn noCapture() {
        return s -> s.toUpperCase();
    }
}
"#,
            runner_rel: "jva/CaptureRunner.java",
            runner_main: "jva.CaptureRunner",
            runner_source: r#"package jva;

import java.lang.reflect.Method;

public class CaptureRunner {
    public static void main(String[] args) throws Exception {
        CaptureOrderAndContext a = new CaptureOrderAndContext("A");
        CaptureOrderAndContext b = new CaptureOrderAndContext("B");
        System.out.println("f1=" + a.makeFormatter(7, 100L, ":").apply("hi"));
        System.out.println("f2=" + b.makeFormatter(-3, 9999999999L, "/").apply("ok"));
        System.out.println("add=" + CaptureOrderAndContext.staticAdder(5, 3).applyAsInt(4));
        System.out.println("nocap=" + CaptureOrderAndContext.noCapture().apply("xyz"));
        Method m = CaptureOrderAndContext.class.getDeclaredMethod(
            "makeFormatter", int.class, long.class, String.class
        );
        System.out.println("META:ret=" + m.getGenericReturnType().getTypeName());
    }
}
"#,
        },
        SemanticCase {
            name: "init_and_clinit_order",
            claimed_on_modern_native: true,
            target_internal: "jva/InitAndClinitOrder",
            target_java_rel: "jva/InitAndClinitOrder.java",
            target_class_rel: "jva/InitAndClinitOrder.class",
            support_files: &[],
            target_source: r#"package jva;

public class InitAndClinitOrder {
    public static final StringBuilder TRACE = new StringBuilder();
    public static final int FIRST = step("clinit-1", 10);
    public static final int SECOND = step("clinit-2", FIRST + 5);

    public final int a = step("field-a", 1);
    public final int b = step("field-b", a + 2);
    public final int c;

    public static int step(String label, int value) {
        TRACE.append(label).append('=').append(value).append(';');
        return value;
    }

    public InitAndClinitOrder() {
        this(step("delegate-arg", 7));
        step("noarg-tail", this.c);
    }

    public InitAndClinitOrder(int seed) {
        this.c = step("ctor-body", seed + this.b);
    }
}
"#,
            runner_rel: "jva/InitRunner.java",
            runner_main: "jva.InitRunner",
            runner_source: r#"package jva;

public class InitRunner {
    public static void main(String[] args) {
        InitAndClinitOrder o1 = new InitAndClinitOrder();
        InitAndClinitOrder o2 = new InitAndClinitOrder(20);
        System.out.println("vals=" + InitAndClinitOrder.FIRST + "," + InitAndClinitOrder.SECOND
            + "," + o1.a + "," + o1.b + "," + o1.c + "," + o2.c);
        System.out.println("trace=" + InitAndClinitOrder.TRACE.toString());
        System.out.println("META:ctors=" + InitAndClinitOrder.class.getDeclaredConstructors().length);
    }
}
"#,
        },
        SemanticCase {
            name: "generic_bridge_and_reflection",
            claimed_on_modern_native: true,
            target_internal: "jva/StringBox",
            target_java_rel: "jva/StringBox.java",
            target_class_rel: "jva/StringBox.class",
            support_files: &[(
                "jva/Box.java",
                r#"package jva;

public interface Box<T> {
    T transform(T value);
}
"#,
            )],
            target_source: r#"package jva;

import java.util.List;

public class StringBox implements Box<String> {
    private final String suffix;

    public StringBox(String suffix) {
        this.suffix = suffix;
    }

    @Override
    public String transform(String value) {
        return value + this.suffix;
    }

    public List<String> echoList(List<String> items) {
        return items;
    }
}
"#,
            runner_rel: "jva/BridgeRunner.java",
            runner_main: "jva.BridgeRunner",
            runner_source: r#"package jva;

import java.lang.reflect.Method;
import java.util.Arrays;
import java.util.List;

public class BridgeRunner {
    public static void main(String[] args) throws Exception {
        Box<String> poly = new StringBox("!");
        StringBox direct = new StringBox("?");
        System.out.println("poly=" + poly.transform("hi"));
        System.out.println("direct=" + direct.transform("yo"));
        System.out.println("echo=" + direct.echoList(Arrays.asList("a", "b")));
        Method m1 = StringBox.class.getDeclaredMethod("transform", String.class);
        Method bridge = StringBox.class.getDeclaredMethod("transform", Object.class);
        Method m2 = StringBox.class.getDeclaredMethod("echoList", List.class);
        System.out.println("META:iface=" + StringBox.class.getGenericInterfaces()[0].getTypeName());
        System.out.println("META:transform=" + m1.getGenericReturnType().getTypeName() + ":" + m1.isBridge());
        System.out.println("META:bridge=" + bridge.isBridge() + ":" + bridge.isSynthetic());
        System.out.println("META:echo=" + m2.getGenericParameterTypes()[0].getTypeName() + "->" + m2.getGenericReturnType().getTypeName());
    }
}
"#,
        },
        SemanticCase {
            name: "control_flow_effects_and_concat",
            claimed_on_modern_native: true,
            target_internal: "jva/ControlFlowEffects",
            target_java_rel: "jva/ControlFlowEffects.java",
            target_class_rel: "jva/ControlFlowEffects.class",
            support_files: &[],
            target_source: r#"package jva;

public class ControlFlowEffects {
    public static int calls = 0;

    static boolean check(int x) {
        calls = calls + 1;
        return x > 0;
    }

    static String emit(int x) {
        calls = calls + 1;
        return "[" + x + "]";
    }

    public static boolean shortAnd(int a, int b) {
        return check(a) && check(b);
    }

    public static String guardedConcat(int a, int b) {
        if (a < 0) {
            throw new IllegalArgumentException("neg:" + a);
        }
        try {
            return emit(a) + "/" + emit(b);
        } catch (RuntimeException e) {
            return "caught:" + e.getMessage();
        }
    }
}
"#,
            runner_rel: "jva/EffectsRunner.java",
            runner_main: "jva.EffectsRunner",
            runner_source: r#"package jva;

public class EffectsRunner {
    public static void main(String[] args) {
        ControlFlowEffects.calls = 0;
        boolean r1 = ControlFlowEffects.shortAnd(-1, 5);
        int c1 = ControlFlowEffects.calls;
        ControlFlowEffects.calls = 0;
        boolean r2 = ControlFlowEffects.shortAnd(2, 5);
        int c2 = ControlFlowEffects.calls;
        ControlFlowEffects.calls = 0;
        String s1 = ControlFlowEffects.guardedConcat(3, 4);
        int c3 = ControlFlowEffects.calls;
        String exName = "none";
        try {
            ControlFlowEffects.guardedConcat(-2, 4);
        } catch (IllegalArgumentException e) {
            exName = e.getClass().getName() + ":" + e.getMessage();
        }
        System.out.println("and1=" + r1 + ":" + c1);
        System.out.println("and2=" + r2 + ":" + c2);
        System.out.println("concat=" + s1 + ":" + c3);
        System.out.println("ex=" + exName);
        System.out.println("META:ok");
    }
}
"#,
        },
        SemanticCase {
            name: "multi_site_factory_and_method_ref_identity",
            claimed_on_modern_native: true,
            target_internal: "jva/MultiSiteFactory",
            target_java_rel: "jva/MultiSiteFactory.java",
            target_class_rel: "jva/MultiSiteFactory.class",
            support_files: &[],
            target_source: r#"package jva;

import java.util.function.IntUnaryOperator;

public class MultiSiteFactory {
    public static int sharedHelper(int x) {
        return x * 10 + 1;
    }

    public static int runBothSites(int a, int b) {
        IntUnaryOperator ref1 = MultiSiteFactory::sharedHelper;
        IntUnaryOperator ref2 = MultiSiteFactory::sharedHelper;
        IntUnaryOperator lam1 = v -> v + a - b;
        IntUnaryOperator lam2 = v -> v * b + a;
        return ref1.applyAsInt(a) + ref2.applyAsInt(b) + lam1.applyAsInt(3) + lam2.applyAsInt(4);
    }

    public static int runSecondContext(int x) {
        IntUnaryOperator ref3 = MultiSiteFactory::sharedHelper;
        return ref3.applyAsInt(x + 2);
    }
}
"#,
            runner_rel: "jva/MultiSiteRunner.java",
            runner_main: "jva.MultiSiteRunner",
            runner_source: r#"package jva;

public class MultiSiteRunner {
    public static void main(String[] args) {
        System.out.println("both=" + MultiSiteFactory.runBothSites(2, 5));
        System.out.println("both2=" + MultiSiteFactory.runBothSites(7, 3));
        System.out.println("ctx2=" + MultiSiteFactory.runSecondContext(4));
        System.out.println("META:methods=" + MultiSiteFactory.class.getDeclaredMethods().length);
    }
}
"#,
        },
    ]
}

#[test]
fn blocking_replay_and_invalid_compile_have_distinct_ledger_rows() {
    let (_, profile, _) = discover_profiles();
    let mut case = cases()
        .into_iter()
        .find(|case| case.runner_main == "jva.InitRunner")
        .expect("InitRunner case");
    case.runner_source = r#"package jva;
public class InitRunner {
    public static void main(String[] args) throws Exception {
        System.out.write(new byte[256 * 1024]);
        System.out.flush();
        System.err.println("sleeping");
        Thread.sleep(Long.MAX_VALUE);
    }
}"#;
    let mut ledger = MatrixLedger::default();
    ledger.record(execute_case(&profile, &case, true, Duration::from_secs(2)));
    let timeout = &ledger.outcomes[0];
    assert!(
        matches!(&timeout.tool_error, Some(ToolError::TimedOut { stage: "original replay", output })
        if !output.status.success() && output.stdout.len() == 256 * 1024 && String::from_utf8_lossy(&output.stderr).contains("sleeping")),
        "{timeout:#?}"
    );
    assert_eq!((timeout.profile, timeout.case), (profile.id, case.name));
    assert_eq!(timeout.input_digest.len(), 64);
    assert!(!timeout.generated && !timeout.passed());

    case.target_source = "invalid Java source";
    ledger.record(execute_case(&profile, &case, false, STEP_LIMIT));
    let failed = &ledger.outcomes[1];
    assert!(
        matches!(&failed.tool_error, Some(ToolError::Failed { stage: "original compile", detail }) if detail.contains("InitAndClinitOrder.java")),
        "{failed:#?}"
    );
    assert!(failed.input_digest.is_empty() && !failed.incomparable);
    assert_eq!(
        (
            ledger.timed_out,
            ledger.failed,
            ledger.passed,
            ledger.incomparable
        ),
        (1, 1, 0, 0)
    );
}

#[test]
fn compiler_profile_semantic_matrix_verifies_profiles_and_separates_accounting() {
    let (native8, modern_rel8, modern_native) = discover_profiles();
    assert_eq!(modern_rel8.runtime_profile().java_release, 8);
    assert_eq!(
        modern_native.runtime_profile().java_release,
        modern_native.replay_feature
    );
    let suite = cases();
    let mut ledger = MatrixLedger::default();

    // 1. Native javac 8 profile: runs whenever JDK 8 is installed; otherwise explicitly counted as
    //    `skipped_missing_tool` and NEVER folded into `passed`.
    match &native8 {
        Some(profile) => {
            for case in &suite {
                ledger.record(execute_case(profile, case, true, STEP_LIMIT));
            }
        }
        None => {
            for case in &suite {
                ledger.record(CaseOutcome {
                    profile: "native-javac8",
                    case: case.name,
                    skipped_missing_tool: true,
                    ..CaseOutcome::default()
                });
            }
        }
    }

    // 2. Modern javac --release 8 profile (always runs on JDK on PATH).
    for case in &suite {
        ledger.record(execute_case(&modern_rel8, case, true, STEP_LIMIT));
    }

    // 3. Modern native javac profile (unpatched modern major version!).
    let modern_claimed = suite
        .iter()
        .filter(|case| case.claimed_on_modern_native)
        .count();
    let modern_unclaimed = suite.len() - modern_claimed;
    for case in &suite {
        ledger.record(execute_case(
            &modern_native,
            case,
            case.claimed_on_modern_native,
            STEP_LIMIT,
        ));
    }

    // 4. Known negative control: U+0002 StringConcatFactory refusal counted under `refused`,
    //    never silently counted as `passed`!
    let negative_control = |row: &mut CaseOutcome| {
        let neg_dir = TempDir::new("neg-u0002");
        compile_files(
            &modern_native,
            neg_dir.path(),
            &[(
                "jva/RefusedControl.java",
                r#"package jva;
public class RefusedControl {
    public static String bad(String a) {
        return a + "\u0001" + "\u0002";
    }
}
"#,
            )],
            "negative control compile",
        )?;
        let neg_bytes = fs::read(neg_dir.path().join("jva/RefusedControl.class")).unwrap();
        let neg_jar = zip_directory_classes(neg_dir.path());
        let neg_report = recover_class_from_jar(
            &neg_jar,
            "jva/RefusedControl",
            &modern_native,
            RecoveryEvidenceRequest::all(),
        );
        let neg_unrecovered = neg_report
        .methods
        .iter()
        .filter(|m| {
            matches!(
                &m.outcome,
                ClassSourceOutcome::Recovered { report, .. } if report.quality != Quality::Structured
            )
        })
        .count();
        assert_eq!(neg_unrecovered, 1, "negative control must stay refused");
        row.input_digest = modern_native.record_input(row.case, &neg_bytes);
        row.generated = true;
        row.unrecovered_members = neg_unrecovered;
        row.refused = true;

        // 5. Cancellation gate preserved on matrix inputs.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let engine = Engine::new();
        let mut open_b = task_budget(&[]).unwrap();
        let snapshot = engine
            .open(ArtifactInput::bytes(neg_bytes), &mut open_b)
            .unwrap();
        let mut cancel_b = Budget::with_cancellation_token(Limits::default(), cancel);
        let req = ClassSourceRequest {
            source_target: SourceTarget::JAVA_8,
            class: ClassRef::Name {
                class: ClassNameQuery::internal("jva/RefusedControl"),
            },
            environment: EnvironmentRequest {
                snapshot: snapshot.id().clone(),
                scope: PhysicalScope::SnapshotAll,
                policy: EnvironmentPolicy::SingleClass,
                profile: modern_native.runtime_profile(),
                loader: LoaderId("app".to_owned()),
            },
        };
        let stopped = engine.class_source(slice::from_ref(&snapshot), &req, &mut cancel_b);
        assert!(
            matches!(
                stopped,
                Ok(OperationOutcome::Incomplete(ref c))
                    if matches!(c.execution, ExecutionReport::Cancelled { .. })
            ) || matches!(
                stopped,
                Ok(OperationOutcome::Performed(ref r))
                    if matches!(r.execution, ExecutionReport::Cancelled { .. })
            ) || matches!(stopped, Err(jarde_reader::error::Error::Cancelled { .. })),
            "cancellation must stop cleanly: {stopped:?}"
        );

        Ok(())
    };
    ledger.record(CaseOutcome::run(
        &modern_native,
        "refused_u0002_concat_control",
        negative_control,
    ));

    // 6. Strict ledger accounting: zero failures, zero conflation of skipped/refused into passed!
    assert_eq!(ledger.failed, 0, "matrix failures: {ledger:#?}");
    assert_eq!(ledger.timed_out, 0, "matrix timeouts: {ledger:#?}");
    for o in &ledger.outcomes {
        assert!(!o.profile.is_empty() && !o.case.is_empty());
        if !o.skipped_missing_tool {
            assert!(!o.compiler_version.is_empty());
            assert!(
                o.input_digest.len() == 64
                    && o.input_digest
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                "every non-skipped row must carry a real blake3 input digest: {o:#?}"
            );
        }
        if o.incomparable {
            // An incomparable row is a compiled input and nothing else: no recovery, recompile,
            // run, refusal, or pass may hide behind it.
            assert!(!o.passed() && !o.refused && !o.generated && !o.compiled && !o.verified);
            assert!(!o.runtime_matched && !o.metadata_matched && o.unrecovered_members == 0);
        }
    }
    assert_eq!(ledger.incomparable, modern_unclaimed);
    assert_eq!(
        ledger.refused, 1,
        "negative control counted strictly as refused"
    );
    if native8.is_some() {
        assert_eq!(ledger.skipped_missing_tool, 0);
        assert_eq!(ledger.passed, suite.len() * 2 + modern_claimed);
    } else {
        assert_eq!(ledger.skipped_missing_tool, suite.len());
        assert_eq!(ledger.passed, suite.len() + modern_claimed);
    }
}
