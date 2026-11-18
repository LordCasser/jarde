//! S4-5.2's A4.1 evidence for the loop-break-body composition domain: the conditional side body
//! a `for` loop's branch closes at the break target composes the same way under the deformations
//! D9 names — names, preceding statements, variable shapes — never from a fixed layout. Each
//! morph is compiled at test time from its own auditable source, recovered through the public
//! Engine, recompiled from its recovered text and run beside the original class: the outputs
//! must match byte for byte, and the whole class must be presented as Java — a side body the
//! composition could not own would quote its blocks instead.

use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

/// The domain's shape: a `for` loop whose body's branch closes a conditional side body at the
/// break target, with the side body itself holding a nested conditional.
const BASE_SOURCE: &str = r#"
public class LoopBreakBase {
    public static int test(int c) {
        int m = 1;
        for (int i = 0; i < 5; i++) {
            if (c != 0) {
                if (c == 1 || c == 2) {
                    m = 1024;
                }
                break;
            }
        }
        return m;
    }

    public static void main(String[] args) {
        System.out.println("r0=" + test(0));
        System.out.println("r1=" + test(1));
        System.out.println("r2=" + test(2));
        System.out.println("r3=" + test(3));
        System.out.println("r4=" + test(4));
    }
}
"#;

/// The rename deformation: every local, parameter and method spelled differently, same
/// structure — the composition reads facts, not names.
const RENAME_SOURCE: &str = r#"
public class LoopBreakRename {
    public static int run(int v) {
        int acc = 1;
        for (int k = 0; k < 5; k++) {
            if (v != 0) {
                if (v == 1 || v == 2) {
                    acc = 1024;
                }
                break;
            }
        }
        return acc;
    }

    public static void main(String[] args) {
        System.out.println("r0=" + run(0));
        System.out.println("r1=" + run(1));
        System.out.println("r2=" + run(2));
        System.out.println("r3=" + run(3));
        System.out.println("r4=" + run(4));
    }
}
"#;

/// The preceding-statement deformation: statements before the nested conditional inside the
/// side body — the composition cannot depend on the side body starting at its conditional.
const PREFIX_SOURCE: &str = r#"
public class LoopBreakPrefix {
    public static int test(int c) {
        int m = 1;
        for (int i = 0; i < 5; i++) {
            if (c != 0) {
                int pad = i + 3;
                if (pad > 100) {
                    m = -7;
                }
                if (c == 1 || c == 2) {
                    m = 1024;
                }
                break;
            }
        }
        return m;
    }

    public static void main(String[] args) {
        System.out.println("r0=" + test(0));
        System.out.println("r1=" + test(1));
        System.out.println("r2=" + test(2));
        System.out.println("r3=" + test(3));
        System.out.println("r4=" + test(4));
    }
}
"#;

/// The variable deformation: an extra local changing every slot after it, consumed inside the
/// side body and after the loop — the composition cannot depend on slot numbers.
const VARIABLE_SOURCE: &str = r#"
public class LoopBreakSlots {
    public static int test(int c) {
        int base = 7;
        int m = 1;
        for (int i = 0; i < 5; i++) {
            if (c != 0) {
                if (c == 1 || c == 2) {
                    m = 1024 + base;
                }
                break;
            }
        }
        return m + base - 7;
    }

    public static void main(String[] args) {
        System.out.println("r0=" + test(0));
        System.out.println("r1=" + test(1));
        System.out.println("r2=" + test(2));
        System.out.println("r3=" + test(3));
        System.out.println("r4=" + test(4));
    }
}
"#;

/// Compile one morph from its own source; the bytes are the class the recovery runs on and the
/// behavior baseline runs beside.
fn compile_morph(source: &str, class: &str) -> Vec<u8> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("jarde-s52-morph-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&directory).expect("the morph build directory is created");
    let source_path = directory.join(format!("{class}.java"));
    fs::write(&source_path, source).expect("the morph source is written");
    let compiled = Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options"])
        .arg(&source_path)
        .current_dir(&directory)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "the morph source compiles:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let bytes = fs::read(directory.join(format!("{class}.class"))).expect("the morph is read");
    fs::remove_dir_all(&directory).expect("the morph build directory is removed");
    bytes
}

fn budget() -> Budget {
    task_budget(&[]).expect("the task defaults are a bounded budget")
}

fn open(bytes: Vec<u8>) -> ArtifactSnapshot {
    Engine::new()
        .open(ArtifactInput::bytes(bytes), &mut budget())
        .expect("the morph snapshot opens")
}

fn performed<T>(outcome: OperationOutcome<T>) -> T {
    match outcome {
        OperationOutcome::Performed(report) => report,
        OperationOutcome::Ambiguous(candidates) => panic!(
            "expected one bound class, got {} candidate(s) and no execution",
            candidates.candidates.len()
        ),
        OperationOutcome::Incomplete(candidates) => panic!(
            "expected one bound class, got an unfinished selection with {} candidate(s)",
            candidates.candidates.len()
        ),
    }
}

fn class_source_of(snapshot: &ArtifactSnapshot, name: &str) -> ClassSourceReport {
    performed(
        Engine::new()
            .class_source(
                slice::from_ref(snapshot),
                &ClassSourceRequest {
                    source_target: jarde::SourceTarget::JAVA_8,
                    class: ClassRef::Name {
                        class: ClassNameQuery::internal(name),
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
                },
                &mut budget(),
            )
            .expect("a legal class-source request is answered"),
    )
}

/// The recovered text without the artifact's own explanatory marker lines; every remaining
/// comment is ordinary Java and compiles as it stands.
fn projected_source(text: &str) -> String {
    text.lines()
        .filter(|line| !line.starts_with("// jarde:"))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// One throwaway directory per compile-and-run case, removed with the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-s52-break-body-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create the scratch directory");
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

/// One morph's whole evidence chain: the runtime-compiled class runs as the behavior baseline,
/// the Engine's recovered text presents the whole class as Java with the break body's own
/// statements spelled, and the recompiled text runs byte-for-byte the same outputs.
fn check_morph(source: &str, class: &str, label: &str) {
    let bytes = compile_morph(source, class);
    let snapshot = open(bytes.clone());
    let root = class_source_of(&snapshot, class);
    assert!(
        !root.text.contains("@bytecode"),
        "{label}: the whole class is presented as Java — a quoted block would mean the\n\
         break-body composition refused the shape:\n{}",
        root.text
    );
    assert!(
        root.text.contains("for (") && root.text.contains("break;"),
        "{label}: the loop and its break are spelled as the structure the composition owned:\n{}",
        root.text
    );
    let scratch = Scratch::new(label);
    fs::write(scratch.path().join(format!("{class}.class")), &bytes)
        .expect("write the original morph class");
    let original = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(scratch.path())
        .arg(class)
        .output()
        .expect("JDK java is available for the baseline run");
    let original_out = String::from_utf8_lossy(&original.stdout).into_owned();
    assert!(
        original.status.success() && original_out.contains("r0=") && original_out.contains("r4="),
        "{label}: the original run is the behavior baseline:\n{original_out}{}",
        String::from_utf8_lossy(&original.stderr)
    );
    let rendered = scratch.path().join(format!("{class}.java"));
    fs::write(&rendered, projected_source(&root.text)).expect("write the recovered source");
    let compile = Command::new("javac")
        .args(["--release", "8", "-Xlint:-options"])
        .arg("-d")
        .arg(scratch.path().join("out"))
        .arg(&rendered)
        .output()
        .expect("JDK javac is available for the recompile check");
    assert!(
        compile.status.success(),
        "{label}: the recovered text compiles:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(scratch.path().join("out"))
        .arg(class)
        .output()
        .expect("JDK java is available for the recompiled run");
    assert!(
        run.status.success(),
        "{label}: the recompiled program did not verify:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        original_out,
        "{label}: a text that compiles must run as the original ran — never a silent change"
    );
}

#[test]
fn the_break_body_composes_and_runs_as_the_original() {
    check_morph(BASE_SOURCE, "LoopBreakBase", "base");
}

#[test]
fn the_break_body_composes_under_renames() {
    check_morph(RENAME_SOURCE, "LoopBreakRename", "rename");
}

#[test]
fn the_break_body_composes_with_statements_before_its_conditional() {
    check_morph(PREFIX_SOURCE, "LoopBreakPrefix", "prefix");
}

#[test]
fn the_break_body_composes_under_slot_and_variable_deformation() {
    check_morph(VARIABLE_SOURCE, "LoopBreakSlots", "variable");
}
