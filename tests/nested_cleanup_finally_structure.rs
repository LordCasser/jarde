//! The nested cleanup `finally`'s guard certificate reads structure — the four exception rows
//! by their protected ranges and handlers, the two cleanup copies as one statement sequence
//! with SSA-proved receivers, the empty named catches, the catch-all's rethrow of its own
//! binding, and a whole-method census of instructions, effects, throw sites and edges — and
//! not any instruction coordinate, opcode sequence, slot number or member name. The shape is
//! `try { body } finally { try { cleanup } catch (IOException e) { } }`: the committed Test4
//! fixture's own source, and the same shape with the three mutation axes combined (renames,
//! shifted slots and constants, a leading statement that moves every later instruction),
//! compiled here at test time with javac (the `compile_sources` convention of
//! `s34_custom_container_acceptance`) and recovered through the public `Engine::class_source`
//! entry. The byte-level near-miss tables — the unreached checked catch, the split catch
//! identity, the partial row, the inherited `close` — are the certificate's own lib tests.
//!
//! Every admitted variant is checked two ways: the recovered statement states the `finally`
//! with the inner `try`/`catch`, and the recovered class source recompiles and behaves
//! identically to the original classes under one driver. The probe's stream and vault throw on
//! demand, so the comparison covers the normal path, the body exception (the handler's cleanup
//! copy), an `IOException` of either cleanup (swallowed by the inner catch) and a
//! `RuntimeException` of either cleanup (which replaces the body's exception) — on the normal
//! copy and on the handler copy alike. A named catch with a body is refused: the body falls
//! back to the bytecode presentation, which keeps the statements it can present and anchors the
//! rest by BCI.

use jarde::*;
use std::slice;

struct ScratchDirectory(std::path::PathBuf);

impl ScratchDirectory {
    fn new(prefix: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "jarde-a2-nested-cleanup-{prefix}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("the scratch directory is created");
        Self(directory)
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compile the named sources together in `output` and return each class file's bytes. All
/// sources resolve each other in one javac transaction; the empty classpath/sourcepath keeps
/// the compilation independent of the host machine.
fn compile_sources(sources: &[(&str, &str)], output: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let empty = output.join("empty");
    std::fs::create_dir(&empty).expect("the empty Java lookup path is created");
    let mut paths = Vec::new();
    for (name, source) in sources {
        let path = output.join(format!("{name}.java"));
        std::fs::write(&path, source).expect("the fixture source is written");
        paths.push(path);
    }
    let mut command = std::process::Command::new("javac");
    command
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-classpath"])
        .arg(&empty)
        .arg("-sourcepath")
        .arg(&empty);
    for path in &paths {
        command.arg(path);
    }
    command.current_dir(output);
    let compiled = command.output().expect("javac runs");
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let mut classes = Vec::new();
    for (name, _) in sources {
        let bytes = std::fs::read(output.join(format!("{name}.class")))
            .expect("the compiled class file is read");
        classes.push((name.to_string(), bytes));
    }
    classes
}

fn compiled_class<'a>(compiled: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    &compiled
        .iter()
        .find(|(compiled_name, _)| compiled_name == name)
        .unwrap_or_else(|| panic!("the {name} class compiles"))
        .1
}

fn run_driver(directory: &std::path::Path) -> String {
    let run = std::process::Command::new("java")
        .arg("-cp")
        .arg(directory)
        .arg("Driver")
        .output()
        .expect("java runs");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("the driver output is UTF-8")
}

/// The assembled class source of one class file, and its named method's own text, as the
/// public Engine entry presents them — the fallback presentation when the body is not
/// recovered, so a refusal is read where it lands.
fn recover_class(class_name: &str, bytes: &[u8], method: &str) -> (String, String) {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).expect("the recovery budget");
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("the compiled variant opens");
    let request = ClassSourceRequest {
        source_target: SourceTarget::JAVA_8,
        class: ClassRef::Name {
            class: ClassNameQuery::internal(class_name),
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
    let report = match engine.class_source_with_evidence(
        slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("{class_name}: unexpected class-source result: {other:?}"),
    };
    let method = report
        .methods
        .iter()
        .find(|member| member.item.name.raw().0 == method.as_bytes())
        .unwrap_or_else(|| panic!("{class_name}: the {method} method is presented"));
    let body = match &method.outcome {
        ClassSourceOutcome::Recovered { report, .. } => report.text.clone(),
        other => format!("// not recovered: {other:?}"),
    };
    (report.text, body)
}

/// The stream the probe closes: its `write` logs its argument and its `close` appends to the
/// log; each throws an `IOException` (1) or a `RuntimeException` (2) on demand.
const PROBE_STREAM: &str = r#"
public class ProbeStream extends java.io.OutputStream {
    final java.lang.StringBuilder log;
    final int body;
    final int close;
    public ProbeStream(java.lang.StringBuilder log, int body, int close) {
        this.log = log;
        this.body = body;
        this.close = close;
    }
    public void write(int b) throws java.io.IOException {
        log.append("write").append(b).append(';');
        if (body == 1) {
            throw new java.io.IOException("body");
        }
        if (body == 2) {
            throw new java.lang.IllegalStateException("body");
        }
    }
    public void close() throws java.io.IOException {
        log.append("close;");
        if (close == 1) {
            throw new java.io.IOException("close");
        }
        if (close == 2) {
            throw new java.lang.IllegalStateException("close");
        }
    }
}
"#;

/// The second resource of the cleanup, under its renamed class and member: its boolean result
/// is discarded, and it throws on demand like the stream.
const VAULT: &str = r#"
public class Vault {
    final java.lang.StringBuilder log;
    final int forget;
    public Vault(java.lang.StringBuilder log, int forget) {
        this.log = log;
        this.forget = forget;
    }
    public boolean forget() throws java.io.IOException {
        log.append("forget;");
        if (forget == 1) {
            throw new java.io.IOException("forget");
        }
        if (forget == 2) {
            throw new java.lang.IllegalStateException("forget");
        }
        return true;
    }
}
"#;

/// The three axes together: every name its own, a leading `long` parameter (every later slot
/// moves) and another constant, and a leading statement — read by the body — that moves every
/// later instruction.
const COMBINED_PROBE: &str = r#"
public class CombinedProbe {
    public void sweep(long pad, java.io.OutputStream channel, Vault trail)
            throws java.io.IOException {
        int marker = 9;
        try {
            channel.write(marker);
        } finally {
            try {
                channel.close();
                trail.forget();
            } catch (java.io.IOException caught) {
            }
        }
    }
}
"#;

/// The committed fixture's own source: both resources are initialised in the lead, and the
/// receiver the source declares is the concrete `FileOutputStream`.
const TEST4_SHAPE: &str = r#"
public class Test4Shape {
    public void test() throws java.io.IOException {
        java.io.File file = java.io.File.createTempFile("test", "txt");
        java.io.OutputStream outputStream = new java.io.FileOutputStream(file);
        try {
            outputStream.write(1);
        } finally {
            try {
                outputStream.close();
                file.delete();
            } catch (java.io.IOException e) {
            }
        }
    }
}
"#;

/// One near-miss source: the named catch has a body, so neither handler is a bare binding.
const NONEMPTY_CATCH_PROBE: &str = r#"
public class NonEmptyProbe {
    static int swallowed;
    public void probe(java.io.OutputStream out, java.io.File file) throws java.io.IOException {
        try {
            out.write(1);
        } finally {
            try {
                out.close();
                file.delete();
            } catch (java.io.IOException e) {
                swallowed++;
            }
        }
    }
}
"#;

/// One observable run of the probe: its label, the body/close/forget throw modes, the calls
/// that log in order, and how the call ended.
type Path = (&'static str, u8, u8, u8, &'static str, &'static str);

const PATHS: &[Path] = &[
    ("normal", 0, 0, 0, "write9;close;forget;", "returned"),
    ("body-io", 1, 0, 0, "write9;close;forget;", "io:body"),
    ("body-io+close-io", 1, 1, 0, "write9;close;", "io:body"),
    (
        "body-io+close-runtime",
        1,
        2,
        0,
        "write9;close;",
        "runtime:close",
    ),
    (
        "body-io+forget-io",
        1,
        0,
        1,
        "write9;close;forget;",
        "io:body",
    ),
    (
        "body-io+forget-runtime",
        1,
        0,
        2,
        "write9;close;forget;",
        "runtime:forget",
    ),
    (
        "body-runtime",
        2,
        0,
        0,
        "write9;close;forget;",
        "runtime:body",
    ),
    (
        "body-runtime+close-io",
        2,
        1,
        0,
        "write9;close;",
        "runtime:body",
    ),
    ("close-io", 0, 1, 0, "write9;close;", "returned"),
    ("close-runtime", 0, 2, 0, "write9;close;", "runtime:close"),
    ("forget-io", 0, 0, 1, "write9;close;forget;", "returned"),
    (
        "forget-runtime",
        0,
        0,
        2,
        "write9;close;forget;",
        "runtime:forget",
    ),
];

/// The driver both runs of the combined shape share: every path once, its log and its outcome.
const COMBINED_DRIVER: &str = r#"
public class Driver {
    static void run(String label, int body, int close, int forget) {
        java.lang.StringBuilder log = new java.lang.StringBuilder();
        ProbeStream channel = new ProbeStream(log, body, close);
        Vault trail = new Vault(log, forget);
        String outcome;
        try {
            new CombinedProbe().sweep(5L, channel, trail);
            outcome = "returned";
        } catch (java.io.IOException e) {
            outcome = "io:" + e.getMessage();
        } catch (java.lang.IllegalStateException e) {
            outcome = "runtime:" + e.getMessage();
        }
        System.out.println(label + " " + log + outcome);
    }
    public static void main(String[] args) {
        run("normal", 0, 0, 0);
        run("body-io", 1, 0, 0);
        run("body-io+close-io", 1, 1, 0);
        run("body-io+close-runtime", 1, 2, 0);
        run("body-io+forget-io", 1, 0, 1);
        run("body-io+forget-runtime", 1, 0, 2);
        run("body-runtime", 2, 0, 0);
        run("body-runtime+close-io", 2, 1, 0);
        run("close-io", 0, 1, 0);
        run("close-runtime", 0, 2, 0);
        run("forget-io", 0, 0, 1);
        run("forget-runtime", 0, 0, 2);
    }
}
"#;

/// The committed fixture's own source, as the README's replay reads it: both resources
/// initialised in the lead, so the declaration the generated source gives the stream is the
/// concrete `FileOutputStream`. The fixed target has no injection seam, so this run observes
/// the normal path only; the exception paths are evidenced by the injectable variant below.
#[test]
fn test4_source_recovers_and_behaves() {
    let driver = r#"
public class Driver {
    public static void main(String[] args) throws java.io.IOException {
        new Test4Shape().test();
        System.out.println("ok");
    }
}
"#;
    let scratch = ScratchDirectory::new("test4");
    let compiled = compile_sources(
        &[("Test4Shape", TEST4_SHAPE), ("Driver", driver)],
        &scratch.0,
    );
    let bytes = compiled_class(&compiled, "Test4Shape");
    let (class_text, body) = recover_class("Test4Shape", bytes, "test");
    assert!(!body.contains("@bytecode"), "{body}");
    assert_eq!(body.matches("finally {").count(), 1, "{body}");
    assert_eq!(body.matches("catch (").count(), 1, "{body}");
    assert!(body.contains(".write(1);"), "{body}");
    assert!(body.contains(".close();"), "{body}");
    assert!(body.contains(".delete();"), "{body}");
    assert_eq!(run_driver(&scratch.0), "ok\n");
    let recovered_scratch = ScratchDirectory::new("recompiled-test4");
    compile_sources(
        &[("Test4Shape", &class_text), ("Driver", driver)],
        &recovered_scratch.0,
    );
    assert_eq!(run_driver(&recovered_scratch.0), "ok\n");
}

/// The three axes together, on the injectable spelling: every path of the normal copy and of
/// the handler copy, with either cleanup throwing a swallowed `IOException` or a
/// `RuntimeException` that replaces the body's exception. The receivers are parameters the
/// generated source declares at `java.io.OutputStream`, the class whose own `close()` states
/// the caught `IOException`.
#[test]
fn combined_axes_recover_and_behaves() {
    let scratch = ScratchDirectory::new("combined");
    let compiled = compile_sources(
        &[
            ("CombinedProbe", COMBINED_PROBE),
            ("ProbeStream", PROBE_STREAM),
            ("Vault", VAULT),
            ("Driver", COMBINED_DRIVER),
        ],
        &scratch.0,
    );
    let bytes = compiled_class(&compiled, "CombinedProbe");
    let (class_text, body) = recover_class("CombinedProbe", bytes, "sweep");
    assert!(!body.contains("@bytecode"), "{body}");
    assert_eq!(body.matches("finally {").count(), 1, "{body}");
    assert_eq!(body.matches("catch (").count(), 1, "{body}");
    // The body's argument is the lead's local in the recovered text; the driver's log is what
    // pins the exact `9` on both runs.
    assert!(body.contains(".write("), "{body}");
    assert_eq!(body.matches(".close();").count(), 1, "{body}");
    assert_eq!(body.matches(".forget();").count(), 1, "{body}");
    let expected: String = PATHS
        .iter()
        .map(|(label, _, _, _, log, outcome)| format!("{label} {log}{outcome}\n"))
        .collect();
    assert_eq!(run_driver(&scratch.0), expected, "original");
    let recovered_scratch = ScratchDirectory::new("recompiled-combined");
    compile_sources(
        &[
            ("CombinedProbe", &class_text),
            ("ProbeStream", PROBE_STREAM),
            ("Vault", VAULT),
            ("Driver", COMBINED_DRIVER),
        ],
        &recovered_scratch.0,
    );
    assert_eq!(
        run_driver(&recovered_scratch.0),
        expected,
        "the recompiled recovered source behaves identically"
    );
}

/// A named catch with a body is no bare binding: no `finally` is fabricated, the body
/// statement is still presented, and the rest falls back to the bytecode presentation with its
/// BCI anchors.
#[test]
fn named_catch_with_a_body_refuses() {
    let scratch = ScratchDirectory::new("nonempty-catch");
    let compiled = compile_sources(
        &[
            ("NonEmptyProbe", NONEMPTY_CATCH_PROBE),
            ("ProbeStream", PROBE_STREAM),
        ],
        &scratch.0,
    );
    let (_, body) = recover_class(
        "NonEmptyProbe",
        compiled_class(&compiled, "NonEmptyProbe"),
        "probe",
    );
    assert!(!body.contains("finally {"), "{body}");
    assert!(!body.contains(".close();"), "{body}");
    assert!(body.contains(".write(1);"), "{body}");
    assert!(body.contains("@bytecode"), "{body}");
}
