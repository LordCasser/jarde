//! A loop-local cleanup keeps the pending return and each iteration.
//! Complete-source compilation and unchanged-driver execution are separate gates.
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const LEGS: &[(&str, &[u8])] = &[
    (
        "javac23 --release8",
        include_bytes!("fixtures/recover-local-increment-loop-finally/v8/NoCallFinally.class"),
    ),
    (
        "javac8",
        include_bytes!(
            "fixtures/recover-local-increment-loop-finally/v8-javac8/NoCallFinally.class"
        ),
    ),
];

fn source(bytes: &[u8]) -> ClassSourceReport {
    source_named(bytes, "NoCallFinally")
}

fn source_named(bytes: &[u8], class_name: &str) -> ClassSourceReport {
    let engine = Engine::new();
    let mut budget = task_budget(&[]).unwrap();
    let snapshot = engine
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .unwrap();
    let request = ClassSourceRequest {
        source_target: jarde::SourceTarget::JAVA_8,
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
    match engine
        .class_source_with_evidence(
            slice::from_ref(&snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut budget,
        )
        .unwrap()
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("one frozen physical class must be selected: {other:?}"),
    }
}

fn body(source: &ClassSourceReport) -> (&ClassSourceMethod, &RecoveryReport) {
    let method = source
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == b"noCall")
        .unwrap();
    assert_eq!(method.item.descriptor.raw().0, b"([I)I");
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!(
            "the physical method must retain its report: {:?}",
            method.outcome
        )
    };
    (method, report)
}

#[test]
fn loop_local_finally_keeps_the_saved_return_and_loop_continuation() {
    for (leg, bytes) in LEGS {
        let source = source(bytes);
        let (_, body) = body(&source);
        assert!(!body.text.contains("@bytecode"), "{leg}: {}", body.text);
        assert_eq!(
            body.text.matches("finally {").count(),
            1,
            "{leg}: {}",
            body.text
        );
        assert!(body.text.contains("try {"), "{leg}: {}", body.text);
        assert!(
            body.text.contains("while (") || body.text.contains("for ("),
            "{leg}: {}",
            body.text
        );
        let returned = body.text.find("return ").unwrap();
        let cleanup = body.text.find("finally {").unwrap();
        assert!(returned < cleanup, "{leg}: {}", body.text);
        assert_eq!(
            body.text.matches("return ").count(),
            2,
            "{leg}: {}",
            body.text
        );
        assert_eq!(body.content, RecoveryContent::ContainsStatements);
        assert_eq!(source.methods.len(), 2, "all physical methods remain");
    }
}

#[test]
fn loop_local_finally_keeps_all_physical_copy_and_loop_origins() {
    for (leg, bytes) in LEGS {
        let source = source(bytes);
        let (method, body) = body(&source);
        for bci in [
            0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 13, 16, 17, 19, 20, 22, 24, 25, 28, 29, 31, 32, 34,
            37, 39, 40, 43, 46, 48, 51, 53, 54, 57, 60, 61,
        ] {
            assert!(
                !body.source_map.direct_of_bci(bci).is_empty()
                    || !body.source_map.derived_of_bci(bci).is_empty(),
                "{leg}: missing physical {bci}: {:?}",
                body.source_map.segments()
            );
        }
        assert!(
            body.source_map
                .segments()
                .iter()
                .flat_map(|s| std::iter::once(s.origin().primary()).chain(s.origin().derived()))
                .all(|origin| origin.method() == Some(&method.item.identity))
        );
    }
}

const CHANGED_INCREMENT: &str = r#"public class ChangedIncrement {
    static int collect(int[] xs) {
        int seed = 5;
        int c = seed;
        for (int x : xs) {
            try { if (x == 7) { return c + 11; } }
            finally { c += 73; }
        }
        return c;
    }
}
"#;

const CHANGED_PROBE: &str = r#"public class ChangedIncrementProbe {
    public static void main(String[] args) {
        int[][] cases = { {}, {1, 2}, {7}, {1, 7}, null };
        String[] labels = { "empty", "nohit", "first", "late", "null" };
        for (int i = 0; i < cases.length; i++) {
            try {
                System.out.println(labels[i] + ":" + ChangedIncrement.collect(cases[i]));
            } catch (NullPointerException expected) {
                System.out.println(labels[i] + ":null");
            }
        }
    }
}
"#;

const CHANGED_EXPECTED: &str = "empty:5\nnohit:151\nfirst:16\nlate:89\nnull:null\n";

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "jarde-local-increment-{name}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("scratch directory");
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

fn compile_release8(dir: &Path, names: &[&str]) {
    let mut command = Command::new(java_tool("javac"));
    command
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-d"])
        .arg(dir);
    for name in names {
        command.arg(dir.join(name));
    }
    let output = command.output().expect("javac starts");
    assert!(
        output.status.success(),
        "javac failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_probe(dir: &Path) -> String {
    let output = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg("ChangedIncrementProbe")
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("probe writes UTF-8")
}

fn inspect_collect(bytes: &[u8], method: &str) -> BytecodeInspection {
    inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes(method.as_bytes().to_vec()),
            descriptor: JvmBytes(b"([I)I".to_vec()),
        },
        &mut task_budget(&[]).unwrap(),
    )
    .expect("the method body is inspected")
}

/// The catch-all that covers the compare, not the handler's own binding store.
fn body_catch_all(code: &BytecodeInspection) -> &ExceptionHandlerFact {
    assert!(code.stopped_at.is_none());
    let mut rows = code.exception_handlers.iter().filter(|row| {
        row.catch_type_index.is_none()
            && row.start_bci != row.handler_bci
            && row.start_bci < row.end_bci
    });
    let row = rows.next().expect("the body catch-all");
    assert!(rows.next().is_none(), "one body catch-all");
    row
}

fn protected_start(bytes: &[u8], method: &str) -> u32 {
    body_catch_all(&inspect_collect(bytes, method)).start_bci
}

fn assert_complete_finally(report: &ClassSourceReport) {
    let method = report
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"collect")
        .expect("collect remains");
    assert_eq!(method.item.descriptor.raw().0, b"([I)I");
    let ClassSourceOutcome::Recovered { report: body, .. } = &method.outcome else {
        panic!("collect keeps a method report: {:?}", method.outcome);
    };
    assert_eq!(body.quality, Quality::Structured, "{}", body.text);
    assert_eq!(body.representation, Representation::Java, "{}", body.text);
    assert_eq!(body.content, RecoveryContent::ContainsStatements);
    assert!(body.fallbacks.is_empty(), "{:?}", body.fallbacks);
    assert!(!body.text.contains("@bytecode"), "{}", body.text);
    assert_eq!(body.text.matches("finally {").count(), 1, "{}", body.text);
    assert!(body.text.contains("try {"), "{}", body.text);
    assert!(
        body.text.contains("for (") || body.text.contains("while ("),
        "{}",
        body.text
    );
    let returned = body.text.find("return ").unwrap();
    let cleanup = body.text.find("finally {").unwrap();
    assert!(returned < cleanup, "{}", body.text);
    assert_eq!(body.text.matches("return ").count(), 2, "{}", body.text);
    assert_eq!(report.methods.len(), 2);
}

#[test]
fn changed_increment_recompiles_to_the_same_driver_results() {
    let original_dir = Scratch::new("changed");
    fs::write(
        original_dir.path().join("ChangedIncrement.java"),
        CHANGED_INCREMENT,
    )
    .unwrap();
    fs::write(
        original_dir.path().join("ChangedIncrementProbe.java"),
        CHANGED_PROBE,
    )
    .unwrap();
    compile_release8(
        original_dir.path(),
        &["ChangedIncrement.java", "ChangedIncrementProbe.java"],
    );
    let class_bytes = fs::read(original_dir.path().join("ChangedIncrement.class")).unwrap();
    let original_output = run_probe(original_dir.path());
    assert_eq!(original_output, CHANGED_EXPECTED);
    let frozen = LEGS
        .iter()
        .find(|(leg, _)| *leg == "javac23 --release8")
        .map(|(_, bytes)| *bytes)
        .unwrap();
    assert_ne!(
        protected_start(&class_bytes, "collect"),
        protected_start(frozen, "noCall"),
        "the leading store must move the protected range"
    );

    let recovered = source_named(&class_bytes, "ChangedIncrement");
    assert_complete_finally(&recovered);

    let replay = Scratch::new("changed-replay");
    fs::write(replay.path().join("ChangedIncrement.java"), &recovered.text).unwrap();
    fs::write(
        replay.path().join("ChangedIncrementProbe.java"),
        CHANGED_PROBE,
    )
    .unwrap();
    compile_release8(
        replay.path(),
        &["ChangedIncrement.java", "ChangedIncrementProbe.java"],
    );
    assert_eq!(run_probe(replay.path()), original_output);
}

fn iinc_parts(bytes: &[u8], instruction: &InstructionFact) -> Option<(u8, usize, u8)> {
    if instruction.opcode != 0x84 || instruction.width != 3 {
        return None;
    }
    let slot_at = usize::try_from(instruction.operands_span.start).unwrap();
    Some((bytes[slot_at], slot_at + 1, bytes[slot_at + 1]))
}

fn branch_target(bytes: &[u8], instruction: &InstructionFact) -> u32 {
    let at = usize::try_from(instruction.operands_span.start).unwrap();
    let offset = if instruction.opcode == 0xc8 {
        i32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
    } else {
        i32::from(i16::from_be_bytes([bytes[at], bytes[at + 1]]))
    };
    u32::try_from(i32::try_from(instruction.bci).unwrap() + offset).unwrap()
}

fn successors(bytes: &[u8], instructions: &[InstructionFact], index: usize) -> Vec<u32> {
    let instruction = &instructions[index];
    let next = instructions
        .get(index + 1)
        .map(|instruction| instruction.bci);
    match instruction.opcode {
        0x99..=0xa6 | 0xc6 | 0xc7 => [next, Some(branch_target(bytes, instruction))]
            .into_iter()
            .flatten()
            .collect(),
        0xa7 | 0xc8 => vec![branch_target(bytes, instruction)],
        0xac..=0xb1 | 0xbf => Vec::new(),
        0xaa | 0xab => panic!("this body has no switch"),
        _ => next.into_iter().collect(),
    }
}

/// The cleanup `iinc` a continuing iteration reaches. The copy at `row.end` is dead after the
/// saved return, and the handler copy is not that path.
fn continuing_cleanup_immediate(bytes: &[u8]) -> (usize, u8) {
    let code = inspect_collect(bytes, "collect");
    let (start, end, handler) = {
        let row = body_catch_all(&code);
        (row.start_bci, row.end_bci, row.handler_bci)
    };
    let row_end = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci == end)
        .expect("a cleanup copy starts at the protected end");
    let (slot, _, amount) = iinc_parts(bytes, row_end).expect("the row.end copy is a short iinc");
    assert_ne!(amount, 1, "the index step is not the cleanup");
    let mut exits = Vec::new();
    for (index, instruction) in code.instructions.iter().enumerate() {
        if instruction.bci < start || instruction.bci >= end {
            continue;
        }
        for target in successors(bytes, &code.instructions, index) {
            if target == end || target >= handler || (start..end).contains(&target) {
                continue;
            }
            exits.push(target);
        }
    }
    exits.sort_unstable();
    exits.dedup();
    assert_eq!(exits.len(), 1, "one continuing exit: {exits:?}");
    let copy = code
        .instructions
        .iter()
        .find(|instruction| instruction.bci == exits[0])
        .expect("the continuing exit is an instruction");
    let (copy_slot, at, copy_amount) =
        iinc_parts(bytes, copy).expect("the continuing exit is a short iinc");
    assert_eq!(copy_slot, slot);
    assert_eq!(copy_amount, amount);
    let copies = code
        .instructions
        .iter()
        .filter(|instruction| {
            iinc_parts(bytes, instruction)
                .is_some_and(|(same, _, value)| same == slot && value == amount)
        })
        .count();
    assert!(copies >= 3, "the return and handler copies stay unchanged");
    (at, amount)
}

fn labeled<'a>(output: &'a str, label: &str) -> &'a str {
    output
        .lines()
        .find(|line| line.starts_with(label) && line.as_bytes().get(label.len()) == Some(&b':'))
        .unwrap_or_else(|| panic!("missing {label} in {output}"))
}

#[test]
fn continuing_cleanup_copy_changes_nohit_and_falls_back() {
    let dir = Scratch::new("mutant");
    fs::write(dir.path().join("ChangedIncrement.java"), CHANGED_INCREMENT).unwrap();
    fs::write(dir.path().join("ChangedIncrementProbe.java"), CHANGED_PROBE).unwrap();
    compile_release8(
        dir.path(),
        &["ChangedIncrement.java", "ChangedIncrementProbe.java"],
    );
    let original = run_probe(dir.path());
    assert_eq!(labeled(&original, "nohit"), "nohit:151");
    let class_bytes = fs::read(dir.path().join("ChangedIncrement.class")).unwrap();
    let (at, amount) = continuing_cleanup_immediate(&class_bytes);
    let mut mutated = class_bytes.clone();
    mutated[at] = amount.wrapping_add(1);
    assert_ne!(mutated[at], 0);
    assert_eq!(
        class_bytes
            .iter()
            .zip(&mutated)
            .filter(|(before, after)| before != after)
            .count(),
        1
    );
    let run = Scratch::new("mutant-run");
    fs::copy(
        dir.path().join("ChangedIncrementProbe.class"),
        run.path().join("ChangedIncrementProbe.class"),
    )
    .unwrap();
    fs::write(run.path().join("ChangedIncrement.class"), &mutated).unwrap();
    let observed = run_probe(run.path());
    assert_ne!(
        labeled(&observed, "nohit"),
        labeled(&original, "nohit"),
        "the continuing copy must change a no-hit iteration:\n{observed}"
    );

    let recovered = source_named(&mutated, "ChangedIncrement");
    let method = recovered
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == b"collect")
        .expect("collect remains");
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!("collect keeps a method report: {:?}", method.outcome);
    };
    assert_eq!(report.quality, Quality::Fallback, "{}", report.text);
    assert!(
        !report.text.contains("finally"),
        "a mismatched cleanup copy must not invent a finally:\n{}",
        report.text
    );
}
