//! Shared test helpers for portable javac compilation, in-memory JAR assembly, and
//! public `Engine::class_source` invocations.

#![allow(dead_code)]

use jarde::*;
use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Portable JDK binary lookup: `JARDE_TEST_JAVA_HOME`, then `JAVA_HOME`, then `PATH`.
pub fn java_tool(name: &str) -> PathBuf {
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

/// Unique temporary directory that removes itself on drop.
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    pub fn new(prefix: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let seq = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "jarde-{prefix}-{}-{nonce}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create scratch directory");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Compile one or more Java source files with `--release 8` into `dir`.
pub fn compile_java8(dir: &Path, sources: &[(&str, &str)], debug_info: bool) {
    let mut paths = Vec::with_capacity(sources.len());
    for (filename, content) in sources {
        let path = dir.join(filename);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create source parent directory");
        }
        fs::write(&path, content).expect("write Java source");
        paths.push(path);
    }
    let mut cmd = Command::new(java_tool("javac"));
    cmd.args(["--release", "8"]);
    if !debug_info {
        cmd.arg("-g:none");
    }
    cmd.arg("-d").arg(dir).args(&paths);
    let output = cmd.output().expect("javac starts");
    assert!(
        output.status.success(),
        "javac --release 8 failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Compile a single Java source file and read the named `.class` output bytes.
pub fn compile_single_class(
    prefix: &str,
    filename: &str,
    source: &str,
    class_file: &str,
) -> Vec<u8> {
    let dir = ScratchDir::new(prefix);
    compile_java8(dir.path(), &[(filename, source)], false);
    fs::read(dir.path().join(class_file))
        .unwrap_or_else(|error| panic!("missing compiled `{class_file}`: {error}"))
}

/// Build an uncompressed in-memory JAR archive from `(entry_path, bytes)` pairs.
pub fn store_jar(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut archive = ZipArchiveWriter::new(&mut output);
        for (name, data) in entries {
            let (mut entry, config) = archive
                .new_file(EntryPath::verbatim(name.to_vec()))
                .compression_method(CompressionMethod::new(0))
                .start()
                .expect("jar entry starts");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(data).expect("jar entry writes");
            let (_, descriptor) = writer.finish().expect("jar entry closes");
            entry.finish(descriptor).expect("jar entry finishes");
        }
        archive.finish().expect("jar archive finishes");
    }
    output.into_inner()
}

pub fn open_snapshot(bytes: Vec<u8>) -> ArtifactSnapshot {
    Engine::new()
        .open(
            ArtifactInput::bytes(bytes),
            &mut task_budget(&[]).expect("default open budget"),
        )
        .expect("artifact opens under default budget")
}

pub fn class_source_request(
    snapshot: &ArtifactSnapshot,
    internal_name: &str,
    policy: EnvironmentPolicy,
) -> ClassSourceRequest {
    ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(internal_name),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    }
}

pub fn recover_class_source(
    snapshot: &ArtifactSnapshot,
    internal_name: &str,
    policy: EnvironmentPolicy,
    evidence: &RecoveryEvidenceRequest,
    budget: &mut Budget,
) -> ClassSourceReport {
    let request = class_source_request(snapshot, internal_name, policy);
    let outcome = Engine::new()
        .class_source_with_evidence(std::slice::from_ref(snapshot), &request, evidence, budget)
        .expect("class source request succeeds");
    match outcome {
        OperationOutcome::Performed(report) => report,
        other => panic!("{internal_name} must be Performed, got {other:?}"),
    }
}

/// Strip `//` and `/* ... */` comments while preserving string literals and UTF-8 scalars.
pub fn non_comment_text(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '/' if chars.peek() == Some(&'/') => {
                chars.next();
                for next in chars.by_ref() {
                    if next == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
            }
            '"' => {
                out.push('"');
                while let Some(next) = chars.next() {
                    out.push(next);
                    if next == '\\' {
                        if let Some(escaped) = chars.next() {
                            out.push(escaped);
                        }
                    } else if next == '"' {
                        break;
                    }
                }
            }
            other => out.push(other),
        }
    }
    out
}
