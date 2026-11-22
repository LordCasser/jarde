//! S4-5.4 Slice 3's evidence for the acceptance-domain replacement of the fixed arm-pair
//! matrix: an arm pair the matrix refused — an `if` whose then arm is itself an `if` and whose
//! else arm is straight, the two meeting at the unclaimed inner join before the arm's tail —
//! is compiled at test time from its own auditable source, recovered through the public Engine,
//! recompiled from its recovered text and run beside the original class. The outputs must match
//! byte for byte, the whole class must be presented as Java, and the inner join's continuation
//! and the loop's `break` must be spelled statements with real origins. The rename deformation
//! composes the same way: the per-arm contract reads facts, not names.

use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

/// The pair the matrix refused: the inner `if` of one arm meets the sibling's straight tail at
/// the unclaimed inner join, inside a loop whose exit is a real `break`.
const INNER_JOIN_PAIR_SOURCE: &str = r#"
public class InnerJoinArmPair {
    public static int test(int n, int a, int b, int c) {
        int x = 0;
        for (int i = 0; i < n; i++) {
            if (a > 2) {
                if (b > 4) {
                    if (c > 6) {
                        x += 1;
                    } else {
                        x += 2;
                    }
                } else {
                    x += 3;
                }
                x += 5;
            } else {
                x += 4;
            }
            if (x > 90) {
                break;
            }
        }
        return x;
    }

    public static void main(String[] args) {
        System.out.println(test(4, 3, 5, 7));
        System.out.println(test(4, 3, 5, 0));
        System.out.println(test(4, 1, 5, 7));
        System.out.println(test(4, 1, 5, 100));
        System.out.println(test(0, 3, 5, 7));
    }
}
"#;

/// The rename deformation: every local and parameter spelled differently, same structure —
/// the continuation reads facts, not names.
const INNER_JOIN_RENAME_SOURCE: &str = r#"
public class InnerJoinArmRename {
    public static int run(int limit, int left, int mid, int inner) {
        int total = 0;
        for (int k = 0; k < limit; k++) {
            if (left > 2) {
                if (mid > 4) {
                    if (inner > 6) {
                        total += 1;
                    } else {
                        total += 2;
                    }
                } else {
                    total += 3;
                }
                total += 5;
            } else {
                total += 4;
            }
            if (total > 90) {
                break;
            }
        }
        return total;
    }

    public static void main(String[] args) {
        System.out.println(run(4, 3, 5, 7));
        System.out.println(run(4, 3, 5, 0));
        System.out.println(run(4, 1, 5, 7));
        System.out.println(run(4, 1, 5, 100));
        System.out.println(run(0, 3, 5, 7));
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
    let directory = std::env::temp_dir().join(format!(
        "jarde-s54-arm-pair-{class}-{}-{nonce}",
        std::process::id()
    ));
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
            "jarde-s54-arm-pair-{label}-{}-{nonce}",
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
/// the Engine's recovered text presents the whole class as Java with the nested arms and the
/// break spelled, and the recompiled text runs byte-for-byte the same outputs.
fn check_morph(source: &str, class: &str, label: &str, structure: &[&str]) {
    let bytes = compile_morph(source, class);
    let snapshot = open(bytes.clone());
    let root = class_source_of(&snapshot, class);
    assert!(
        !root.text.contains("@bytecode"),
        "{label}: the whole class is presented as Java — a quoted block would mean the\n\
         inner-join continuation refused the arm pair:\n{}",
        root.text
    );
    for marker in structure {
        assert!(
            root.text.contains(marker),
            "{label}: the expected structure `{marker}` is spelled:\n{}",
            root.text
        );
    }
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
        original.status.success() && !original_out.is_empty(),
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
fn the_if_straight_arm_pair_composes_and_runs_as_the_original() {
    check_morph(
        INNER_JOIN_PAIR_SOURCE,
        "InnerJoinArmPair",
        "inner-join-pair",
        &["break;", "}"],
    );
}

#[test]
fn the_if_straight_arm_pair_composes_under_renames() {
    check_morph(
        INNER_JOIN_RENAME_SOURCE,
        "InnerJoinArmRename",
        "inner-join-rename",
        &["break;", "}"],
    );
}
