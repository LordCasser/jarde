//! Nonthrowing loop-transfer catch-all ownership preserves complete physical provenance.
//! Complete-source compilation and unchanged-driver execution are separate gates.
use jarde::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const LEGS: &[(&str, &[u8])] = &[
    (
        "javac23 --release8",
        include_bytes!(
            "fixtures/recover-loop-transfer-finally-handler/v8/LoopTransferFinally.class"
        ),
    ),
    (
        "javac8",
        include_bytes!(
            "fixtures/recover-loop-transfer-finally-handler/v8-javac8/LoopTransferFinally.class"
        ),
    ),
];

fn source(bytes: &[u8]) -> ClassSourceReport {
    source_named(bytes, "LoopTransferFinally")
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

fn body<'a>(
    source: &'a ClassSourceReport,
    name: &str,
) -> (&'a ClassSourceMethod, &'a RecoveryReport) {
    let method = source
        .methods
        .iter()
        .find(|m| m.item.name.raw().0 == name.as_bytes())
        .unwrap();
    assert_eq!(method.item.descriptor.raw().0, b"([I)I");
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!(
            "the physical method must retain its report: {:?}",
            method.outcome
        )
    };
    assert_eq!(
        report.representation,
        Representation::Java,
        "{}",
        report.text
    );
    assert_eq!(report.quality, Quality::Structured, "{}", report.text);
    assert!(report.fallbacks.is_empty(), "{:?}", report.fallbacks);
    (method, report)
}

#[test]
fn loop_transfer_finally_keeps_distinct_control_and_complete_structured_methods() {
    for (leg, bytes) in LEGS {
        let source = source(bytes);
        assert_eq!(source.methods.len(), 3, "all physical methods remain");
        for name in ["finContinue", "finBreak"] {
            let (_, body) = body(&source, name);
            assert!(
                !body.text.contains("@bytecode"),
                "{leg}/{name}: {}",
                body.text
            );
            assert!(body.text.contains("for ("), "{leg}/{name}: {}", body.text);
            assert_eq!(
                body.text.contains("break;"),
                name == "finBreak",
                "{leg}/{name}: {}",
                body.text
            );
            assert_eq!(
                body.text.matches(" + 100").count(),
                2,
                "both ordinary copies remain"
            );
            assert_eq!(body.text.matches("return ").count(), 1);
            assert_eq!(body.content, RecoveryContent::ContainsStatements);
            let handler = body.regions.iter().find(|region| region.bci == 45).unwrap();
            assert!(handler.structured);
            assert_eq!(handler.blocks, [45]);
            assert!(handler.code.is_none());
            assert_eq!(handler.rule.unwrap().rule(), "finally");
        }
    }
}

#[test]
fn loop_transfer_finally_accounts_for_all_35_physical_origins_in_the_real_method() {
    for (leg, bytes) in LEGS {
        let source = source(bytes);
        for name in ["finContinue", "finBreak"] {
            let (method, body) = body(&source, name);
            for bci in [
                0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 13, 16, 17, 19, 20, 22, 24, 25, 28, 31, 34, 35,
                37, 38, 39, 42, 45, 47, 50, 52, 53, 56, 59, 60,
            ] {
                assert!(
                    !body.source_map.direct_of_bci(bci).is_empty()
                        || !body.source_map.derived_of_bci(bci).is_empty(),
                    "{leg}/{name}: missing {bci}"
                );
            }
            for bci in [42, 45, 47, 50, 52, 56] {
                assert!(
                    body.source_map
                        .derived_of_bci(bci)
                        .iter()
                        .any(|segment| segment.origin().primary().bci() == 13),
                    "{leg}/{name}: physical {bci} must be derived from the real for"
                );
            }
            assert!(
                body.source_map
                    .segments()
                    .iter()
                    .flat_map(|segment| std::iter::once(segment.origin().primary())
                        .chain(segment.origin().derived()))
                    .all(|origin| origin.method() == Some(&method.item.identity))
            );
        }
    }
}

const SHIFTED_SOURCE: &str = r#"
public class ShiftedCleanup {
    static int keepGoing(int[] values) {
        int shift = 1;
        int total = shift - 1;
        for (int item : values) {
            try { if (item == 7) continue; total += item; }
            finally { total += 40; }
        }
        return total;
    }
    static int leaveEarly(int[] values) {
        int shift = 1;
        int total = shift - 1;
        for (int item : values) {
            try { if (item == 7) break; total += item; }
            finally { total += 40; }
        }
        return total;
    }
}
"#;

const SHIFTED_PROBE: &str = r#"
public class ShiftedCleanupProbe {
    private static String run(int[] xs, boolean stop) {
        try {
            return Integer.toString(stop ? ShiftedCleanup.leaveEarly(xs) : ShiftedCleanup.keepGoing(xs));
        } catch (NullPointerException expected) { return "null"; }
    }
    private static void emit(String label, int[] xs) {
        System.out.println(label + ":" + run(xs, false) + ":" + run(xs, true));
    }
    public static void main(String[] args) {
        emit("empty", new int[]{});
        emit("one", new int[]{1});
        emit("hit", new int[]{7});
        emit("late", new int[]{1,7,4});
        emit("first", new int[]{7,1});
        emit("null", null);
    }
}
"#;

const COVERED_SOURCE: &str = r#"
public class CoveredLoad {
    static int keepGoing(int[] values) {
        int shift = 1;
        int total = 0;
        for (int item : values) {
            try { if (item == 7) continue; total += values[shift]; }
            finally { total += 40; }
        }
        return total;
    }
}
"#;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("jarde-loop-transfer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("scratch directory");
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

fn compile(dir: &Path, names: &[&str]) {
    let javac = java_tool("javac");
    let mut command = Command::new(&javac);
    command.args(["--release", "8", "-g:none", "-d"]).arg(dir);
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

fn run_probe(dir: &Path, class_name: &str) -> String {
    let java = java_tool("java");
    let output = Command::new(java)
        .args(["-Xverify:all", "-cp"])
        .arg(dir)
        .arg(class_name)
        .output()
        .expect("java starts");
    assert!(
        output.status.success(),
        "probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("probe writes UTF-8")
}

fn method_code(bytes: &[u8], name: &str) -> MethodCodeFacts {
    let mut budget = task_budget(&[]).unwrap();
    let facts = class_facts(bytes, &mut budget).expect("class facts");
    let method = facts
        .methods
        .iter()
        .find(|method| method.name.raw().0 == name.as_bytes())
        .expect(name);
    method_code_facts(bytes, method, &mut budget).expect("method code")
}

fn widen_first_handler(bytes: &[u8], name: &str) -> Vec<u8> {
    let code = method_code(bytes, name);
    let row = code.exception_handlers.first().expect("catch-all row");
    let thrown = code
        .instructions
        .iter()
        .find(|instruction| {
            instruction.bci < row.start_bci && matches!(instruction.opcode, 0x32 | 0xbe)
        })
        .expect("a throwable instruction sits before the protected range");
    let table = usize::try_from(code.code_span.start + code.code_span.length).unwrap();
    let mut changed = bytes.to_vec();
    let start = u16::try_from(thrown.bci).unwrap();
    changed[table + 2] = (start >> 8) as u8;
    changed[table + 3] = start as u8;
    changed
}

fn retarget_goto(bytes: &[u8], name: &str) -> Vec<u8> {
    let code = method_code(bytes, name);
    let handler = code.exception_handlers[0].handler_bci;
    let jump = code
        .instructions
        .iter()
        .find(|instruction| instruction.opcode == 0xa7)
        .expect("the normal transfer is a goto");
    let offset = i32::try_from(handler).unwrap() - i32::try_from(jump.bci).unwrap();
    let offset = i16::try_from(offset).expect("the handler stays inside a short branch");
    let at = usize::try_from(code.code_span.start).unwrap() + usize::try_from(jump.bci).unwrap();
    let mut changed = bytes.to_vec();
    changed[at + 1] = (offset as u16 >> 8) as u8;
    changed[at + 2] = offset as u8;
    changed
}

fn dead_handler_removed(report: &RecoveryReport) -> bool {
    report.quality == Quality::Structured
        && report.representation == Representation::Java
        && !report.text.contains("try")
        && !report.text.contains("@bytecode")
}

#[test]
fn shifted_cleanup_matches_recompiled_behavior_and_keeps_every_instruction() {
    let scratch = Scratch::new("shifted");
    fs::write(scratch.path().join("ShiftedCleanup.java"), SHIFTED_SOURCE).unwrap();
    fs::write(
        scratch.path().join("ShiftedCleanupProbe.java"),
        SHIFTED_PROBE,
    )
    .unwrap();
    compile(
        scratch.path(),
        &["ShiftedCleanup.java", "ShiftedCleanupProbe.java"],
    );
    let original = fs::read(scratch.path().join("ShiftedCleanup.class")).unwrap();
    let original_output = run_probe(scratch.path(), "ShiftedCleanupProbe");
    assert!(original_output.contains("null:null"), "{original_output}");
    assert!(original_output.lines().count() >= 6, "{original_output}");

    let recovered = source_named(&original, "ShiftedCleanup");
    for name in ["keepGoing", "leaveEarly"] {
        let (_, body) = body(&recovered, name);
        assert!(body.text.contains("for ("), "{name}: {}", body.text);
        assert_eq!(
            body.text.matches(" + 40").count(),
            2,
            "{name}: {}",
            body.text
        );
        assert_eq!(
            body.text.contains("break;"),
            name == "leaveEarly",
            "{name}: {}",
            body.text
        );
        let code = method_code(&original, name);
        for instruction in &code.instructions {
            assert!(
                !body.source_map.direct_of_bci(instruction.bci).is_empty()
                    || !body.source_map.derived_of_bci(instruction.bci).is_empty(),
                "{name}: missing physical {}",
                instruction.bci
            );
        }
        let handler = code.exception_handlers[0].handler_bci;
        let mut elided = Vec::new();
        for instruction in &code.instructions {
            if instruction.bci < handler {
                continue;
            }
            elided.push(instruction.bci);
            if instruction.opcode == 0xbf {
                break;
            }
        }
        assert!(elided.len() > 1, "{name}: handler {elided:?}");
        for bci in elided {
            assert!(
                !body.source_map.derived_of_bci(bci).is_empty(),
                "{name}: handler {bci} was not derived"
            );
        }
    }

    let replay = Scratch::new("shifted-replay");
    fs::write(replay.path().join("ShiftedCleanup.java"), &recovered.text).unwrap();
    fs::write(
        replay.path().join("ShiftedCleanupProbe.java"),
        SHIFTED_PROBE,
    )
    .unwrap();
    compile(
        replay.path(),
        &["ShiftedCleanup.java", "ShiftedCleanupProbe.java"],
    );
    assert_eq!(
        run_probe(replay.path(), "ShiftedCleanupProbe"),
        original_output
    );
}

#[test]
fn covered_throw_and_reachable_handler_keep_the_fallback() {
    let scratch = Scratch::new("covered");
    fs::write(scratch.path().join("CoveredLoad.java"), COVERED_SOURCE).unwrap();
    compile(scratch.path(), &["CoveredLoad.java"]);
    let covered = fs::read(scratch.path().join("CoveredLoad.class")).unwrap();
    let covered_report = source_named(&covered, "CoveredLoad");
    let (_, covered_body) = body_or_fallback(&covered_report, "keepGoing");
    assert!(
        !dead_handler_removed(&covered_body),
        "a throwable instruction inside the protected range is not a dead handler:\n{}",
        covered_body.text
    );

    let shifted = Scratch::new("reachable");
    fs::write(shifted.path().join("ShiftedCleanup.java"), SHIFTED_SOURCE).unwrap();
    compile(shifted.path(), &["ShiftedCleanup.java"]);
    let class = fs::read(shifted.path().join("ShiftedCleanup.class")).unwrap();
    let widened = widen_first_handler(&class, "keepGoing");
    let widened_report = source_named(&widened, "ShiftedCleanup");
    let (_, widened_body) = body_or_fallback(&widened_report, "keepGoing");
    assert!(
        !dead_handler_removed(&widened_body),
        "widening the catch-all onto a throwable instruction must stay quoted:\n{}",
        widened_body.text
    );
    let reached = retarget_goto(&class, "keepGoing");
    let reached_report = source_named(&reached, "ShiftedCleanup");
    let (_, reached_body) = body_or_fallback(&reached_report, "keepGoing");
    assert!(
        !dead_handler_removed(&reached_body),
        "a normal edge into the handler must stay quoted:\n{}",
        reached_body.text
    );
}

fn body_or_fallback<'a>(
    source: &'a ClassSourceReport,
    name: &str,
) -> (&'a ClassSourceMethod, &'a RecoveryReport) {
    let method = source
        .methods
        .iter()
        .find(|method| method.item.name.raw().0 == name.as_bytes())
        .unwrap();
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!(
            "the physical method must retain its report: {:?}",
            method.outcome
        );
    };
    (method, report)
}
