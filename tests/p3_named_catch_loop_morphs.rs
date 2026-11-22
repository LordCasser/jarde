//! S4-5.3's A4.2 evidence for the named-catch × loop composition domain: the two problem
//! families — a catch inside the loop's body, and a catch whose protected body holds a loop
//! with a non-local exit — compose the same way under the deformations D9 names (names,
//! preceding statements, extra locals), and the four refusal classes stay the composition's
//! own. Each morph is compiled at test time from its own auditable source, recovered through
//! the public Engine, recompiled from its recovered text and run beside the original class:
//! the outputs must match byte for byte, and the whole class must be presented as Java — a
//! handler boundary the composition could not own would quote its blocks instead.
//!
//! Recorded boundaries (the shapes this battery does not pin, diagnosed in the handoff): a
//! protected-body loop whose `break` sits mid-body — the break-body route's stay election
//! demands the branch's inside arm land on the update — and a protected body introducing a
//! fresh local, which the local definition-use slice cannot yet name across the handler
//! boundary. Both refuse whole rather than mis-presenting; neither is a silent change.

use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::{SystemTime, UNIX_EPOCH};

/// Family one: the catch sits inside the loop's body — every iteration may enter the handler
/// and the loop keeps iterating across it.
const BODY_CATCH_SOURCE: &str = r#"
public class CatchLoopBody {
    public static int test(int[] a, int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            try {
                sum += a[i] * 2;
            } catch (RuntimeException e) {
                sum -= 1;
            }
        }
        return sum;
    }

    public static void main(String[] args) {
        int[] a = {4, 5, 6};
        System.out.println("r3=" + test(a, 3));
        System.out.println("r5=" + test(a, 5));
        System.out.println("r0=" + test(a, 0));
    }
}
"#;

/// Family two: the catch's protected body holds the loop, and the loop leaves it by both a
/// non-local exit (`break`) and an exception the handler catches.
const PROTECTED_LOOP_SOURCE: &str = r#"
public class CatchProtectedLoop {
    public static int test(int n) {
        int acc = 0;
        int i = 0;
        try {
            for (; i < n; i++) {
                acc += 10 / (i == 1 ? 0 : 1);
                if (i == 3) {
                    break;
                }
            }
        } catch (ArithmeticException e) {
            acc += 100;
        }
        return acc + (i == 5 ? 1 : 0);
    }

    public static void main(String[] args) {
        System.out.println("r5=" + test(5));
        System.out.println("r2=" + test(2));
        System.out.println("r1=" + test(1));
        System.out.println("r0=" + test(0));
    }
}
"#;

/// The rename deformation of family two: every local, parameter and method spelled
/// differently, same structure — the composition reads facts, not names.
const PROTECTED_RENAME_SOURCE: &str = r#"
public class CatchProtectedRename {
    public static int run(int limit) {
        int total = 0;
        int k = 0;
        try {
            for (; k < limit; k++) {
                total += 10 / (k == 1 ? 0 : 1);
                if (k == 3) {
                    break;
                }
            }
        } catch (ArithmeticException e) {
            total += 100;
        }
        return total + (k == 5 ? 1 : 0);
    }

    public static void main(String[] args) {
        System.out.println("r5=" + run(5));
        System.out.println("r2=" + run(2));
        System.out.println("r1=" + run(1));
        System.out.println("r0=" + run(0));
    }
}
"#;

/// The preceding-statement deformation of family one: statements inside the protected body
/// before the throwing one — the handler boundary cannot depend on the body starting at its
/// first throw site.
const BODY_CATCH_PREFIX_SOURCE: &str = r#"
public class CatchLoopBodyPrefix {
    public static int test(int[] a, int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            try {
                sum += i * 3;
                sum += a[i] * 2;
            } catch (RuntimeException e) {
                sum -= 1;
            }
        }
        return sum;
    }

    public static void main(String[] args) {
        int[] a = {4, 5, 6};
        System.out.println("r3=" + test(a, 3));
        System.out.println("r5=" + test(a, 5));
        System.out.println("r0=" + test(a, 0));
    }
}
"#;

/// Family two with every runtime path actually taken. The original `CatchProtectedLoop`
/// throws at `i == 1`, before `i == 3`, so its inputs never reach `break`. Here `n` chooses:
/// the loop completes (`n < 2`), the handler catches the throw (`n >= 2` and the throw comes
/// first), or the non-local `break` leaves before the throw (`n > 4`).
const PROTECTED_PATHS_SOURCE: &str = r#"
public class CatchProtectedPaths {
    public static int test(int n) {
        int acc = 0;
        int i = 0;
        try {
            for (; i < n; i++) {
                acc += 10 / (n - 5);
                if (i == 3) {
                    break;
                }
            }
        } catch (ArithmeticException e) {
            acc += 100;
        }
        return acc * 10 + i;
    }

    public static void main(String[] args) {
        System.out.println("done=" + test(2));
        System.out.println("caught=" + test(5));
        System.out.println("broken=" + test(4));
    }
}
"#;

/// The extra-local deformation of family two: an additional local changes every slot after it
/// and is consumed on both the loop path and the handler path.
const PROTECTED_SLOTS_SOURCE: &str = r#"
public class CatchProtectedSlots {
    public static int test(int n) {
        int bias = 5;
        int acc = 0;
        int i = 0;
        try {
            for (; i < n; i++) {
                acc += 10 / (i == 1 ? 0 : 1);
                if (i == 3) {
                    break;
                }
            }
        } catch (ArithmeticException e) {
            acc += 100 + bias;
        }
        return acc + bias - 5 + (i == 5 ? 1 : 0);
    }

    public static void main(String[] args) {
        System.out.println("r5=" + test(5));
        System.out.println("r2=" + test(2));
        System.out.println("r1=" + test(1));
        System.out.println("r0=" + test(0));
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
        "jarde-s53-morph-{class}-{}-{nonce}",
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
            "jarde-s53-named-catch-{label}-{}-{nonce}",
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
/// the Engine's recovered text presents the whole class as Java with the handler boundary and
/// the loop spelled, and the recompiled text runs byte-for-byte the same outputs.
fn check_morph(source: &str, class: &str, label: &str, structure: &[&str]) {
    let bytes = compile_morph(source, class);
    let snapshot = open(bytes.clone());
    let root = class_source_of(&snapshot, class);
    assert!(
        !root.text.contains("@bytecode"),
        "{label}: the whole class is presented as Java — a quoted block would mean the\n\
         handler boundary or the loop composition refused the shape:\n{}",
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
fn the_body_catch_composes_and_runs_as_the_original() {
    check_morph(
        BODY_CATCH_SOURCE,
        "CatchLoopBody",
        "body-catch",
        &["try {", "catch (java.lang.RuntimeException", "for (", "}"],
    );
}

#[test]
fn the_protected_loop_composes_and_runs_as_the_original() {
    check_morph(
        PROTECTED_LOOP_SOURCE,
        "CatchProtectedLoop",
        "protected-loop",
        &[
            "try {",
            "catch (java.lang.ArithmeticException",
            "while (",
            "break;",
            "}",
        ],
    );
}

#[test]
fn the_protected_loop_composes_under_renames() {
    check_morph(
        PROTECTED_RENAME_SOURCE,
        "CatchProtectedRename",
        "protected-rename",
        &[
            "try {",
            "catch (java.lang.ArithmeticException",
            "while (",
            "break;",
            "}",
        ],
    );
}

#[test]
fn the_protected_loop_takes_completion_catch_and_break() {
    check_morph(
        PROTECTED_PATHS_SOURCE,
        "CatchProtectedPaths",
        "protected-paths",
        &[
            "try {",
            "catch (java.lang.ArithmeticException",
            "while (",
            "break;",
            "}",
        ],
    );
}

#[test]
fn the_body_catch_composes_with_statements_before_the_throw_site() {
    check_morph(
        BODY_CATCH_PREFIX_SOURCE,
        "CatchLoopBodyPrefix",
        "body-prefix",
        &["try {", "catch (java.lang.RuntimeException", "for (", "}"],
    );
}

#[test]
fn the_protected_loop_composes_under_slot_and_variable_deformation() {
    check_morph(
        PROTECTED_SLOTS_SOURCE,
        "CatchProtectedSlots",
        "protected-slots",
        &[
            "try {",
            "catch (java.lang.ArithmeticException",
            "while (",
            "break;",
            "}",
        ],
    );
}
