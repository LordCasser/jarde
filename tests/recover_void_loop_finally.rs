//! The void-loop `finally` differential, through the public class-source entry.
//!
//! One javac `--release 8` class carries the three deformations together: the resource and its
//! calls are not the fixture's `DataOutputStream` writes, the marked value is not `1`, and an
//! extra statement shifts the body. `Counter` is compiled once, as a dependency, and is not part
//! of the recovered unit. The Engine's [`ClassSourceReport::text`] is the Java file that is
//! recompiled; nothing wraps a method body around it. The frozen class, its BCI span, and the
//! typed refusals stay in `jarde-java`'s `p3_void_loop_finally` test and are not run again here.

use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Normal path marks `4`, then `7`, then `0`, `1`, and `2`, and closes once.
const NORMAL: &str = "normal writes=14 closes=1";
/// The call throws on the second iteration, after `4 + 7 + 0 + 1`, and the `finally` still closes
/// once.
const EXCEPTIONAL: &str = "exceptional writes=12 closes=1";

const SUBJECT: &str = r#"
public class VoidLoopShift {
    public static void run(boolean boom) {
        Counter out = new Counter();
        try {
            int extra = 7;
            out.mark(4);
            out.mark(extra);
            int i = 0;
            while (i < 3) {
                out.mark(i);
                if (boom && i == 1) {
                    out.fail();
                }
                i = i + 1;
            }
        } finally {
            out.close();
        }
    }
}
"#;

const COUNTER: &str = r#"
public class Counter {
    public static int writes;
    public static int closes;

    public void mark(int value) {
        writes += value;
    }

    public void fail() {
        throw new IllegalStateException("boom");
    }

    public void close() {
        closes += 1;
    }
}
"#;

const RUNNER: &str = r#"
public class VoidLoopRunner {
    public static void main(String[] args) {
        Counter.writes = 0;
        Counter.closes = 0;
        VoidLoopShift.run(false);
        System.out.println("normal writes=" + Counter.writes + " closes=" + Counter.closes);
        Counter.writes = 0;
        Counter.closes = 0;
        try {
            VoidLoopShift.run(true);
            System.out.println("missing-throw");
        } catch (IllegalStateException ex) {
            System.out.println("exceptional writes=" + Counter.writes + " closes=" + Counter.closes);
        }
    }
}
"#;

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn class_source_of(bytes: &[u8]) -> ClassSourceReport {
    let snapshot = Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget())
        .expect("the generated class opens");
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal("VoidLoopShift"),
        },
        environment: EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: PhysicalScope::SnapshotAll,
            policy: EnvironmentPolicy::SingleClass,
            profile: RuntimeProfile {
                java_release: 8,
                multi_release: MultiReleasePolicy::Disabled,
                layout: LayoutMode::Generic,
            },
            loader: LoaderId("app".to_owned()),
        },
    };
    match Engine::new()
        .class_source(slice::from_ref(&snapshot), &request, &mut budget())
        .expect("a legal class-source request is answered")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("one generated class has one class-source result, got {other:?}"),
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-void-loop-class-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("the scratch directory is created");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn javac(directory: &Path, classpath: &str, source: &Path, out: &Path) {
    fs::create_dir_all(out).expect("the class directory is created");
    let compiled = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-cp"])
        .arg(classpath)
        .arg("-d")
        .arg(out)
        .arg(source)
        .current_dir(directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "javac --release 8 failed for {}:\n{}",
        source.display(),
        String::from_utf8_lossy(&compiled.stderr)
    );
}

fn run(classpath: &str) -> String {
    let output = Command::new("java")
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .env_remove("JDK_JAVA_OPTIONS")
        .env_remove("CLASSPATH")
        .args(["-Xverify:all", "-cp", classpath, "VoidLoopRunner"])
        .output()
        .expect("java runs");
    assert!(
        output.status.success(),
        "the runner failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("runner stdout is utf-8")
}

fn closes_once(output: &str) {
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(
        lines,
        [NORMAL, EXCEPTIONAL],
        "both exits must close the resource once"
    );
    assert!(
        lines.iter().all(|line| line.ends_with("closes=1")),
        "a second close, or a missed close, would not end in closes=1: {output}"
    );
}

#[test]
fn the_deformed_class_recompiles_from_the_engine_text_and_closes_once_on_both_exits() {
    let scratch = Scratch::new();
    let counter = scratch.path().join("Counter.java");
    let subject = scratch.path().join("VoidLoopShift.java");
    let runner = scratch.path().join("VoidLoopRunner.java");
    fs::write(&counter, COUNTER).expect("the dependency source is written");
    fs::write(&subject, SUBJECT).expect("the subject source is written");
    fs::write(&runner, RUNNER).expect("the runner source is written");

    let dependency = scratch.path().join("dependency");
    let original = scratch.path().join("original");
    let harness = scratch.path().join("harness");
    let recovered = scratch.path().join("recovered");
    javac(scratch.path(), ".", &counter, &dependency);
    javac(
        scratch.path(),
        &dependency.display().to_string(),
        &subject,
        &original,
    );
    let subject_bytes =
        fs::read(original.join("VoidLoopShift.class")).expect("the generated class is read");
    let runner_classpath = format!("{}:{}", original.display(), dependency.display());
    javac(scratch.path(), &runner_classpath, &runner, &harness);

    let report = class_source_of(&subject_bytes);
    assert!(
        !report.text.contains("@bytecode"),
        "the whole class is presented as Java:\n{}",
        report.text
    );
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{}",
        report.text
    );
    assert_eq!(
        report.text.matches(".close();").count(),
        1,
        "{}",
        report.text
    );
    assert!(
        report.text.contains("while ("),
        "the loop stays a loop:\n{}",
        report.text
    );

    let rendered = scratch.path().join("rendered");
    fs::create_dir_all(&rendered).expect("the rendered source directory is created");
    let rendered_source = rendered.join("VoidLoopShift.java");
    fs::write(&rendered_source, &report.text).expect("the engine text is the Java file");
    javac(
        scratch.path(),
        &dependency.display().to_string(),
        &rendered_source,
        &recovered,
    );

    let original_classpath = format!(
        "{}:{}:{}",
        original.display(),
        dependency.display(),
        harness.display()
    );
    let recovered_classpath = format!(
        "{}:{}:{}",
        recovered.display(),
        dependency.display(),
        harness.display()
    );
    let original_run = run(&original_classpath);
    let recovered_run = run(&recovered_classpath);
    closes_once(&original_run);
    closes_once(&recovered_run);
    assert_eq!(original_run, recovered_run);
}
