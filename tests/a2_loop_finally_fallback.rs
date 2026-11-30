//! The two-row iterable finally — `try { call1(); } finally { for (item : list) call2(item); }` —
//! recovers through the public `Engine::class_source_with_evidence` entry when the two cleanup
//! loops are the same iteration. The fixed class's layout compiled here with `javac --release 8`
//! (the same instruction starts and exception rows as the Java 11 fixture, which the inspection's
//! strict header rule declines above major 52 — the fixed class itself is verified by
//! `jarde-java`'s `p3_shared_join_finally`) and that layout renamed, slot-shifted and
//! offset-shifted publish one `try/finally` whose finally holds a single iteration. The seven
//! verifier-valid near-miss classes stay `Quality::Fallback`, write no `finally`, and quote the
//! anchors the fallback states.

use jarde::*;
use std::collections::BTreeSet;
use std::slice;

const TEST11_NEIGHBORS: [(&str, &[u8], &str); 7] = [
    (
        "handler-second-entry",
        include_bytes!(
            "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/handler-second-entry.class"
        ),
        "FinallyLoop",
    ),
    (
        "different-list",
        include_bytes!(
            "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/different-list.class"
        ),
        "FinallyLoopList",
    ),
    (
        "different-target",
        include_bytes!(
            "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/different-target.class"
        ),
        "FinallyLoop",
    ),
    (
        "different-loop-test",
        include_bytes!(
            "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/different-loop-test.class"
        ),
        "FinallyLoop",
    ),
    (
        "cleanup-self-protected",
        include_bytes!(
            "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/cleanup-self-protected.class"
        ),
        "FinallyLoop",
    ),
    (
        "throwable-rewritten",
        include_bytes!(
            "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/throwable-rewritten.class"
        ),
        "FinallyLoop",
    ),
    (
        "extra-normal-exit",
        include_bytes!(
            "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test11-loop-finally/neighbors/extra-normal-exit.class"
        ),
        "FinallyLoop",
    ),
];

/// The Test11 layout written out again: one protected call, and the same iterable loop as the
/// finally. JDK 23's `javac --release 8` gives it the fixed class's instruction starts and
/// exception table; the two private calls are `invokespecial` here and `invokevirtual` there.
const SAME_LAYOUT_SOURCE: &str = r#"
public class LoopFinallyProbe {
    private int count;

    private void call1() {
        this.count++;
    }

    private void call2(Object item) {
        this.count += item.hashCode();
    }

    public void test(java.util.List<Object> list) {
        try {
            this.call1();
        } finally {
            for (Object item : list) {
                this.call2(item);
            }
        }
    }
}
"#;

/// The three mutation axes together: every member renamed, a leading `long` and `int[]`
/// parameter moving every later slot and two leading statements moving every later start and
/// opening the protected range inside the method's first physical block, and a
/// `Collection<String>` iteration whose item carries a `checkcast`.
const SHIFTED_SOURCE: &str = r#"
public class ShiftedProbe {
    public interface Sink {
        void accept(Object element);
    }

    private int tally;

    private void begin() {
        this.tally = 1;
    }

    private void visit(Object element) {
        this.tally += 2;
    }

    public void sweep(long pad, int[] padding, java.util.Collection<String> rows, Sink sink) {
        this.tally = padding.length;
        sink.accept(rows);
        try {
            this.begin();
        } finally {
            for (String row : rows) {
                this.visit(row);
            }
        }
    }
}
"#;

const SWEEP_DESCRIPTOR: &str = "(J[ILjava/util/Collection;LShiftedProbe$Sink;)V";

struct ScratchDirectory(std::path::PathBuf);

impl ScratchDirectory {
    fn new(prefix: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "jarde-a2-loop-finally-{prefix}-{}-{nonce}",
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

/// Compile the sources together and return each class file's bytes (`compile_sources` of
/// `multi_return_loop_finally_structure`).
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
    sources
        .iter()
        .map(|(name, _)| {
            let bytes = std::fs::read(output.join(format!("{name}.class")))
                .expect("the compiled class file is read");
            (name.to_string(), bytes)
        })
        .collect()
}

fn open(bytes: &[u8]) -> ArtifactSnapshot {
    let mut budget = task_budget(&[]).expect("the recovery budget");
    Engine::new()
        .open(ArtifactInput::bytes(bytes.to_vec()), &mut budget)
        .expect("the class opens")
}

/// What the public bytecode inspection states about one method: every instruction start, the
/// exception table's `[start, end) → handler` rows, the target of every two-byte branch
/// (`ifeq`, `ifne`, `goto`, ...), and the physical block heads — the first instruction, every
/// branch target, every handler entry and every instruction after a branch, a return or an
/// `athrow`.
struct Physical {
    bcis: Vec<u32>,
    rows: Vec<ExceptionHandlerFact>,
    targets: Vec<u32>,
    heads: BTreeSet<u32>,
}

fn inspect(bytes: &[u8], method: &str, descriptor: &str) -> Physical {
    let mut budget = task_budget(&[]).expect("the inspection budget");
    let code = inspect_method_bytecode(
        bytes,
        MethodSelector {
            name: JvmBytes(method.as_bytes().to_vec()),
            descriptor: JvmBytes(descriptor.as_bytes().to_vec()),
        },
        &mut budget,
    )
    .expect("the method body is inspected");
    let mut targets = Vec::new();
    let mut heads = BTreeSet::new();
    for (index, instruction) in code.instructions.iter().enumerate() {
        let next = code.instructions.get(index + 1).map(|next| next.bci);
        match instruction.opcode {
            // Every two-byte branch: `ifeq` through `goto`, `ifnull` and `ifnonnull`.
            0x99..=0xa7 | 0xc6 | 0xc7 => {
                let at = instruction.operands_span.start as usize;
                let offset = i16::from_be_bytes([bytes[at], bytes[at + 1]]);
                let target = (instruction.bci as i32 + offset as i32) as u32;
                targets.push(target);
                heads.insert(target);
                heads.extend(next);
            }
            0xac..=0xb1 | 0xbf => heads.extend(next),
            0xaa | 0xab => {
                panic!(
                    "the shape's branches are two-byte offsets, found a switch {:#x}",
                    instruction.opcode
                )
            }
            _ => {}
        }
    }
    heads.insert(0);
    heads.extend(code.exception_handlers.iter().map(|row| row.handler_bci));
    Physical {
        bcis: code
            .instructions
            .iter()
            .map(|instruction| instruction.bci)
            .collect(),
        rows: code.exception_handlers,
        targets,
        heads,
    }
}

/// The named method's own recovery report, as one class-source run through the public Engine
/// presents it.
fn recovered(class_name: &str, snapshot: &ArtifactSnapshot, method: &str) -> RecoveryReport {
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
    let mut budget = task_budget(&[]).expect("the recovery budget");
    let report = match Engine::new().class_source_with_evidence(
        slice::from_ref(snapshot),
        &request,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report,
        other => panic!("{class_name}: unexpected class-source result: {other:?}"),
    };
    let presented = report
        .methods
        .iter()
        .find(|member| member.item.name.raw().0 == method.as_bytes())
        .unwrap_or_else(|| panic!("{class_name}: the {method} method is presented"));
    let ClassSourceOutcome::Recovered { report, .. } = &presented.outcome else {
        panic!(
            "{class_name}: the {method} body keeps its report: {:?}",
            presented.outcome
        )
    };
    (**report).clone()
}

/// The BCIs the `// @bytecode` quotes of one body name.
fn quoted_bcis(text: &str) -> BTreeSet<u32> {
    text.lines()
        .filter(|line| line.trim_start().starts_with("// @bytecode "))
        .flat_map(|line| {
            line.split_whitespace()
                .skip(2)
                .take_while(|item| item.parse::<u32>().is_ok())
                .map(|bci| bci.parse().expect("a quoted BCI is numeric"))
        })
        .collect()
}

/// One input through the public Engine: the body is a produced fallback, nothing of the shape
/// is written as Java, every region names physical block starts with one owner each, and the
/// anchors the fallback states are quoted and mapped — each branch target, each exception
/// row's handler entry, and the head of the physical block each protected range opens in.
fn assert_physical_fallback(
    label: &str,
    bytes: &[u8],
    class_name: &str,
    method: &str,
    physical: &Physical,
    structured_fragments: &[&str],
) -> RecoveryReport {
    let snapshot = open(bytes);
    let report = recovered(class_name, &snapshot, method);
    assert!(report.produced(), "{label}: {:?}", report.outcome);
    assert_eq!(
        report.quality,
        Quality::Fallback,
        "{label}: {}",
        report.text
    );
    for fragment in structured_fragments {
        assert!(
            !report.text.contains(fragment),
            "{label}: `{fragment}` is written as Java:\n{}",
            report.text
        );
    }
    let quoted = quoted_bcis(&report.text);
    let stated: BTreeSet<u32> = physical.bcis.iter().copied().collect();
    assert!(
        !quoted.is_empty() && quoted.is_subset(&stated),
        "{label}: the quotes name something that is not an instruction: {quoted:?}"
    );
    for bci in &quoted {
        assert!(
            !report.source_map.of_bci(*bci).is_empty(),
            "{label}: quoted BCI {bci} has no source origin"
        );
    }
    let blocks: Vec<u32> = report
        .regions
        .iter()
        .flat_map(|region| region.blocks.iter().copied())
        .collect();
    let owners: BTreeSet<u32> = blocks.iter().copied().collect();
    assert_eq!(
        owners.len(),
        blocks.len(),
        "{label}: a physical block has two region owners: {blocks:?}"
    );
    assert!(
        owners.is_subset(&quoted),
        "{label}: a block head the regions own is not quoted: {owners:?} vs {quoted:?}"
    );
    assert!(
        report
            .regions
            .iter()
            .all(|region| !region.structured && region.code.is_some()),
        "{label}: a region is structured or states no fallback code"
    );
    for row in &physical.rows {
        let inside: Vec<u32> = physical
            .bcis
            .iter()
            .copied()
            .filter(|bci| row.start_bci <= *bci && *bci < row.end_bci)
            .collect();
        assert!(
            !inside.is_empty(),
            "{label}: row {:?} holds no instruction",
            (row.start_bci, row.end_bci, row.handler_bci)
        );
        let opening = physical
            .heads
            .range(..=row.start_bci)
            .next_back()
            .expect("BCI 0 is a head");
        for anchor in [row.handler_bci, *opening] {
            assert!(
                quoted.contains(&anchor),
                "{label}: row {:?} anchor {anchor} is not quoted",
                (row.start_bci, row.end_bci, row.handler_bci)
            );
        }
    }
    for target in &physical.targets {
        assert!(
            quoted.contains(target),
            "{label}: branch target {target} is not quoted"
        );
    }
    report
}

/// The two catch-all rows of the shape in table order: the body row, then the row that protects
/// only the handler's own binding store — the handler entry is that row's start.
fn assert_two_row_shape(label: &str, rows: &[ExceptionHandlerFact]) {
    assert_eq!(rows.len(), 2, "{label}: rows {rows:?}");
    assert!(rows.iter().all(|row| row.catch_type_index.is_none()));
    assert_eq!(
        rows[0].handler_bci, rows[1].start_bci,
        "{label}: rows {rows:?}"
    );
    assert_eq!(
        rows[0].handler_bci, rows[1].handler_bci,
        "{label}: rows {rows:?}"
    );
    assert!(rows[0].start_bci < rows[0].end_bci && rows[1].start_bci < rows[1].end_bci);
}

fn rows_of(physical: &Physical) -> Vec<(u32, u32, u32)> {
    physical
        .rows
        .iter()
        .map(|row| (row.start_bci, row.end_bci, row.handler_bci))
        .collect()
}

#[test]
fn compiled_test11_layout_falls_back_through_the_public_engine_with_its_range_anchors() {
    let scratch = ScratchDirectory::new("compiled");
    let compiled = compile_sources(&[("LoopFinallyProbe", SAME_LAYOUT_SOURCE)], &scratch.0);
    let same = &compiled
        .iter()
        .find(|(name, _)| name == "LoopFinallyProbe")
        .expect("the same-layout probe compiles")
        .1;
    // The same layout under JDK 23: the fixed class's 33 instruction starts, its two rows and
    // its five `ifeq`/`goto` targets, read back through the public inspection.
    let physical = inspect(same, "test", "(Ljava/util/List;)V");
    assert_eq!(
        physical.bcis,
        [
            0, 1, 4, 5, 10, 11, 12, 17, 20, 21, 26, 27, 28, 29, 32, 35, 38, 40, 41, 46, 48, 50, 55,
            58, 60, 65, 67, 68, 70, 73, 76, 78, 79
        ]
    );
    assert_two_row_shape("same-layout", &physical.rows);
    assert_eq!(rows_of(&physical), [(0, 4, 38), (38, 40, 38)]);
    assert_eq!(physical.targets, vec![35, 11, 79, 76, 48]);
    let snapshot = open(same);
    let report = recovered("LoopFinallyProbe", &snapshot, "test");
    assert_one_iterable_finally("same-layout", &report, "call1(", "call2(");
    assert_eq!(
        physical.heads,
        BTreeSet::from([0, 11, 20, 35, 38, 48, 58, 76, 79])
    );
}

#[test]
fn renamed_slot_and_offset_shifted_variant_falls_back_the_same_way() {
    let scratch = ScratchDirectory::new("shifted");
    let compiled = compile_sources(&[("ShiftedProbe", SHIFTED_SOURCE)], &scratch.0);
    let shifted = &compiled
        .iter()
        .find(|(name, _)| name == "ShiftedProbe")
        .expect("the shifted probe compiles")
        .1;
    // The two-row shape survives every axis — the rows, the slots, the names and the starts
    // moved, and the item carries a `checkcast` — and the protected range now opens inside the
    // method's first physical block, behind two leading statements.
    let physical = inspect(shifted, "sweep", SWEEP_DESCRIPTOR);
    assert_two_row_shape("shifted", &physical.rows);
    assert_eq!(rows_of(&physical), [(15, 19, 62), (62, 64, 62)]);
    assert_eq!(physical.targets, vec![59, 28, 107, 104, 73]);
    assert!(physical.bcis.len() > 33 && physical.bcis.iter().any(|bci| *bci > 79));
    let snapshot = open(shifted);
    let report = recovered("ShiftedProbe", &snapshot, "sweep");
    assert_one_iterable_finally("shifted", &report, "begin(", "visit(");
    // The protected range opens at BCI 15 inside the block headed at 0: that head is the
    // anchor, and the handler entry 62 is a head of its own.
    assert!(physical.heads.contains(&0) && physical.heads.contains(&62));
    assert!(!physical.heads.contains(&15) && !physical.heads.contains(&19));
}

fn assert_one_iterable_finally(
    label: &str,
    report: &RecoveryReport,
    body_call: &str,
    item_call: &str,
) {
    assert!(report.produced(), "{label}: {:?}", report.outcome);
    assert_ne!(
        report.quality,
        Quality::Fallback,
        "{label}: {}",
        report.text
    );
    assert!(
        !report.text.contains("@bytecode"),
        "{label}: {}",
        report.text
    );
    assert_eq!(
        report.text.matches("finally {").count(),
        1,
        "{label}: {}",
        report.text
    );
    assert_eq!(
        report.text.matches(body_call).count(),
        1,
        "{label}: {}",
        report.text
    );
    assert_eq!(
        report.text.matches(item_call).count(),
        1,
        "{label}: {}",
        report.text
    );
    let loops = report.text.matches("for (").count() + report.text.matches("while (").count();
    assert_eq!(loops, 1, "{label}: {}", report.text);
}

#[test]
fn verifier_valid_near_misses_publish_the_same_physical_fallback() {
    for (name, class, owner) in TEST11_NEIGHBORS {
        let physical = inspect(class, "test", "(Ljava/util/List;)V");
        assert_physical_fallback(
            name,
            class,
            owner,
            "test",
            &physical,
            &[
                "finally {",
                "try {",
                "while (",
                "for (",
                ".call2(",
                ".iterator()",
            ],
        );
        assert!(
            physical
                .rows
                .iter()
                .all(|row| row.catch_type_index.is_none()),
            "{name}: a near miss keeps catch-all rows"
        );
    }
}

const EXEC_SOURCE: &str = r#"
public class LoopFinallyExec {
    public static boolean bodyFail;
    public static boolean itemFail;
    public static int touches;

    private void call1() {
        if (bodyFail) {
            throw new IllegalStateException("body");
        }
    }

    private void call2(Object item) {
        touches++;
        if (itemFail) {
            throw new IllegalStateException("item");
        }
    }

    public void test(java.util.List<Object> list) {
        try {
            this.call1();
        } finally {
            for (Object item : list) {
                this.call2(item);
            }
        }
    }
}
"#;

const HARNESS_SOURCE: &str = r#"
import java.util.Arrays;
import java.util.Iterator;
import java.util.List;

public class LoopFinallyHarness {
    public static void main(String[] args) {
        String mode = args[0];
        boolean body = mode.endsWith("-body");
        String phase = body ? mode.substring(0, mode.length() - 5) : mode;
        LoopFinallyExec.bodyFail = body;
        LoopFinallyExec.itemFail = "item".equals(phase);
        LoopFinallyExec.touches = 0;
        try {
            new LoopFinallyExec().test(listFor(phase));
            System.out.println("ok:" + LoopFinallyExec.touches);
        } catch (Throwable thrown) {
            System.out.println(
                "throw:" + thrown.getClass().getSimpleName() + ":" + thrown.getMessage() + ":"
                    + LoopFinallyExec.touches
            );
        }
    }

    static List<Object> listFor(String phase) {
        if ("iterator".equals(phase) || "hasNext".equals(phase) || "next".equals(phase)) {
            return new FailList(phase);
        }
        return Arrays.asList((Object) "a", (Object) "b");
    }

    static final class FailList extends java.util.AbstractList<Object> {
        final String phase;

        FailList(String phase) {
            this.phase = phase;
        }

        public Object get(int index) {
            return "a";
        }

        public int size() {
            return 1;
        }

        public Iterator<Object> iterator() {
            if ("iterator".equals(phase)) {
                throw new IllegalStateException("iterator");
            }
            return new Iterator<Object>() {
                boolean done;

                public boolean hasNext() {
                    if ("hasNext".equals(phase)) {
                        throw new IllegalStateException("hasNext");
                    }
                    return !done;
                }

                public Object next() {
                    if ("next".equals(phase)) {
                        throw new IllegalStateException("next");
                    }
                    done = true;
                    return "a";
                }
            };
        }
    }
}
"#;

fn class_text(bytes: &[u8], class_name: &str) -> String {
    let snapshot = open(bytes);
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
    let mut budget = task_budget(&[]).expect("the recovery budget");
    match Engine::new().class_source_with_evidence(
        slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report.text,
        other => panic!("{class_name}: unexpected class-source result: {other:?}"),
    }
}

fn javac(output: &std::path::Path, classpath: &std::path::Path, source: &std::path::Path) {
    let compiled = std::process::Command::new("javac")
        .args(["--release", "8", "-g:none", "-Xlint:-options", "-classpath"])
        .arg(classpath)
        .arg("-d")
        .arg(output)
        .arg(source)
        .output()
        .expect("javac runs");
    assert!(
        compiled.status.success(),
        "javac {} failed: {}",
        source.display(),
        String::from_utf8_lossy(&compiled.stderr)
    );
}

fn run_harness(classpath: &std::ffi::OsStr, mode: &str) -> String {
    let ran = std::process::Command::new("java")
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .args(["LoopFinallyHarness", mode])
        .output()
        .expect("java runs");
    assert!(
        ran.status.success(),
        "{mode}: {}",
        String::from_utf8_lossy(&ran.stderr)
    );
    String::from_utf8(ran.stdout).expect("the harness prints utf-8")
}

#[test]
fn divide_before_protected_call_stays_fallback() {
    let scratch = ScratchDirectory::new("divide");
    let compiled = compile_sources(&[("DivideBeforeTry", DIVIDE_BEFORE_TRY)], &scratch.0);
    let class = &compiled
        .iter()
        .find(|(name, _)| name == "DivideBeforeTry")
        .expect("the divide probe compiles")
        .1;
    let patched = protect_only_the_consuming_call(class, "test", DIVIDE_DESCRIPTOR);
    let physical = inspect(&patched, "test", DIVIDE_DESCRIPTOR);
    assert_two_row_shape("divide-before-try", &physical.rows);
    let body = physical.rows[0].start_bci;
    let idiv = physical
        .bcis
        .iter()
        .copied()
        .find(|bci| opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, *bci) == 0x6c)
        .expect("the probe divides");
    assert!(
        idiv < body,
        "the throwing division must stand before the protected call: idiv {idiv}, call {body}"
    );
    assert!(
        matches!(
            opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, body),
            0xb6 | 0xb7 | 0xb8 | 0xb9
        ),
        "the protected range must open on the call that consumes the division"
    );
    assert_physical_fallback(
        "divide-before-try",
        &patched,
        "DivideBeforeTry",
        "test",
        &physical,
        &["try {", "finally {"],
    );
}

/// `idiv` stands outside the handler and `ineg` inside it. The call's direct definition is the
/// negation, which is in range; the division it consumes is not, so the public Engine stays a
/// fallback instead of inlining the throw into the `try`.
#[test]
fn negation_of_outside_divide_stays_fallback() {
    let scratch = ScratchDirectory::new("negate");
    let compiled = compile_sources(&[("NegatedDivide", NEGATED_DIVIDE)], &scratch.0);
    let class = &compiled
        .iter()
        .find(|(name, _)| name == "NegatedDivide")
        .expect("the negation probe compiles")
        .1;
    let before = inspect(class, "test", DIVIDE_DESCRIPTOR);
    let patched = protect_from_the_negation(class, "test", DIVIDE_DESCRIPTOR);
    let physical = inspect(&patched, "test", DIVIDE_DESCRIPTOR);
    assert_two_row_shape("negated-divide", &physical.rows);
    assert_eq!(
        rows_of(&before)[1],
        rows_of(&physical)[1],
        "the binding cleanup row stays"
    );
    assert_eq!(before.rows[0].end_bci, physical.rows[0].end_bci);
    assert_eq!(before.rows[0].handler_bci, physical.rows[0].handler_bci);
    assert_eq!(
        code_of(class, "test", DIVIDE_DESCRIPTOR).bytes,
        code_of(&patched, "test", DIVIDE_DESCRIPTOR).bytes,
        "both cleanup copies keep the instructions they were compiled with"
    );
    let body = physical.rows[0].start_bci;
    let idiv = physical
        .bcis
        .iter()
        .copied()
        .find(|bci| opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, *bci) == 0x6c)
        .expect("the probe divides");
    let ineg = next_instruction(&patched, "test", DIVIDE_DESCRIPTOR, idiv);
    let call = next_instruction(&patched, "test", DIVIDE_DESCRIPTOR, ineg);
    assert!(
        before.rows[0].start_bci <= idiv && idiv < before.rows[0].end_bci,
        "the unpatched row covers the division"
    );
    assert!(
        idiv < body && ineg == body && call < physical.rows[0].end_bci,
        "the row opens on the negation and still covers the call: idiv {idiv}, ineg {ineg}, call {call}, row {:?}",
        rows_of(&physical)
    );
    assert_eq!(
        opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, ineg),
        0x74,
        "the protected range opens on ineg"
    );
    assert_eq!(
        opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, call),
        0xb8,
        "the negation is consumed by invokestatic"
    );
    assert_physical_fallback(
        "negated-divide",
        &patched,
        "NegatedDivide",
        "test",
        &physical,
        &["try {", "finally {"],
    );
}

/// `idiv` stands outside the handler and the `istore` that consumes it opens the range. The
/// protected call's own operands are in range; the store's producer is not, so the public Engine
/// stays a fallback instead of writing the division on the right of an assignment inside `try`.
#[test]
fn stored_outside_divide_stays_fallback() {
    let scratch = ScratchDirectory::new("stored-divide");
    let compiled = compile_sources(&[("StoredDivide", STORED_DIVIDE)], &scratch.0);
    let class = &compiled
        .iter()
        .find(|(name, _)| name == "StoredDivide")
        .expect("the stored-divide probe compiles")
        .1;
    let before = inspect(class, "test", DIVIDE_DESCRIPTOR);
    let patched = protect_from_the_store(class, "test", DIVIDE_DESCRIPTOR);
    let physical = inspect(&patched, "test", DIVIDE_DESCRIPTOR);
    assert_two_row_shape("stored-divide", &physical.rows);
    assert_eq!(
        rows_of(&before)[1],
        rows_of(&physical)[1],
        "the binding cleanup row stays"
    );
    assert_eq!(before.rows[0].end_bci, physical.rows[0].end_bci);
    assert_eq!(before.rows[0].handler_bci, physical.rows[0].handler_bci);
    let body = physical.rows[0].start_bci;
    let idiv = physical
        .bcis
        .iter()
        .copied()
        .find(|bci| opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, *bci) == 0x6c)
        .expect("the probe divides");
    let istore = next_instruction(&patched, "test", DIVIDE_DESCRIPTOR, idiv);
    let aload = next_instruction(&patched, "test", DIVIDE_DESCRIPTOR, istore);
    let iload = next_instruction(&patched, "test", DIVIDE_DESCRIPTOR, aload);
    let call = next_instruction(&patched, "test", DIVIDE_DESCRIPTOR, iload);
    assert!(
        before.rows[0].start_bci <= idiv && idiv < before.rows[0].end_bci,
        "the unpatched row covers the division"
    );
    assert!(
        idiv < body && istore == body && call < physical.rows[0].end_bci,
        "the row opens on the store and still covers the call: idiv {idiv}, istore {istore}, call {call}, row {:?}",
        rows_of(&physical)
    );
    assert_eq!(
        opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, istore),
        0x36,
        "the protected range opens on istore"
    );
    assert_eq!(
        opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, aload),
        0x2a,
        "the call's receiver is loaded inside the range"
    );
    assert_eq!(
        opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, iload),
        0x15,
        "the stored division is read inside the range"
    );
    assert_eq!(
        code_of(&patched, "test", DIVIDE_DESCRIPTOR).bytes
            [usize::try_from(istore).expect("bci") + 1],
        code_of(&patched, "test", DIVIDE_DESCRIPTOR).bytes
            [usize::try_from(iload).expect("bci") + 1],
        "the in-range load reads the slot the in-range store wrote"
    );
    let stored_slot = code_of(&patched, "test", DIVIDE_DESCRIPTOR).bytes
        [usize::try_from(istore).expect("bci") + 1];
    assert!(
        physical.bcis.iter().copied().all(|bci| {
            bci == istore
                || bci == iload
                || !matches!(
                    opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, bci),
                    0x15 | 0x36
                )
                || code_of(&patched, "test", DIVIDE_DESCRIPTOR).bytes
                    [usize::try_from(bci).expect("bci") + 1]
                    != stored_slot
        }),
        "the division's slot is not the iterator slot"
    );
    assert!(
        matches!(
            opcode_at(&patched, "test", DIVIDE_DESCRIPTOR, call),
            0xb6 | 0xb7 | 0xb8 | 0xb9
        ),
        "the load is followed by the protected call"
    );
    assert_eq!(
        next_instruction(&patched, "test", DIVIDE_DESCRIPTOR, call),
        physical.rows[0].end_bci,
        "the call is the last instruction of the protected range"
    );
    let before_code = code_of(class, "test", DIVIDE_DESCRIPTOR).bytes.to_vec();
    let after_code = code_of(&patched, "test", DIVIDE_DESCRIPTOR).bytes.to_vec();
    let changed: Vec<usize> = before_code
        .iter()
        .zip(&after_code)
        .enumerate()
        .filter_map(|(index, (left, right))| (left != right).then_some(index))
        .collect();
    assert_eq!(
        changed,
        vec![
            usize::try_from(istore).expect("bci") + 1,
            usize::try_from(iload).expect("bci") + 1,
        ],
        "the division moves to a slot the finally does not reuse"
    );
    assert_physical_fallback(
        "stored-divide",
        &patched,
        "StoredDivide",
        "test",
        &physical,
        &["try {", "finally {"],
    );
}

/// `getfield` stands outside the handler. The same block then pops that value and makes a
/// no-argument `invokestatic`. The call has no stack operand of its own; the discarded field
/// read would be rendered as its qualifier, so the public Engine stays a fallback.
#[test]
fn popped_outside_field_stays_fallback() {
    let scratch = ScratchDirectory::new("popped-field");
    let descriptor = "(Ljava/util/List;LPoppedField;)V";
    let compiled = compile_sources(&[("PoppedField", POPPED_FIELD)], &scratch.0);
    let class = &compiled
        .iter()
        .find(|(name, _)| name == "PoppedField")
        .expect("the popped-field probe compiles")
        .1;
    let before = inspect(class, "test", descriptor);
    let patched = protect_from_the_pop(class, "test", descriptor);
    let physical = inspect(&patched, "test", descriptor);
    assert_two_row_shape("popped-field", &physical.rows);
    assert_eq!(
        rows_of(&before)[1],
        rows_of(&physical)[1],
        "the binding cleanup row stays"
    );
    assert_eq!(before.rows[0].end_bci, physical.rows[0].end_bci);
    assert_eq!(before.rows[0].handler_bci, physical.rows[0].handler_bci);
    let body = physical.rows[0].start_bci;
    let getfield = physical
        .bcis
        .iter()
        .copied()
        .find(|bci| opcode_at(&patched, "test", descriptor, *bci) == 0xb4)
        .expect("the probe reads a field");
    let receiver = physical
        .bcis
        .iter()
        .copied()
        .rfind(|bci| *bci < getfield)
        .expect("the field has a receiver");
    let pop = next_instruction(&patched, "test", descriptor, getfield);
    let call = next_instruction(&patched, "test", descriptor, pop);
    assert!(
        before.rows[0].start_bci <= getfield && getfield < before.rows[0].end_bci,
        "the unpatched row covers the field read"
    );
    assert_eq!(
        next_instruction(&patched, "test", descriptor, receiver),
        getfield,
        "the nullable receiver is loaded immediately before the field"
    );
    assert_ne!(
        opcode_at(&patched, "test", descriptor, receiver),
        0x2a,
        "the field receiver is not this, so a null reference throws at getfield"
    );
    assert!(
        matches!(
            opcode_at(&patched, "test", descriptor, receiver),
            0x19 | 0x2b..=0x2d
        ),
        "the field receiver is a local load"
    );
    assert!(
        getfield < body && pop == body && call < physical.rows[0].end_bci,
        "the row opens on the pop and still covers the call: getfield {getfield}, pop {pop}, call {call}, row {:?}",
        rows_of(&physical)
    );
    assert_eq!(
        opcode_at(&patched, "test", descriptor, pop),
        0x57,
        "the protected range opens on pop"
    );
    assert_eq!(
        opcode_at(&patched, "test", descriptor, call),
        0xb8,
        "the pop is followed by invokestatic"
    );
    assert_eq!(
        next_instruction(&patched, "test", descriptor, call),
        physical.rows[0].end_bci,
        "the no-argument call is the last instruction of the protected range"
    );
    assert!(
        physical.heads.range((getfield + 1)..=call).next().is_none(),
        "the field read, the pop and the call stay in one block: heads {:?}",
        physical.heads
    );
    let before_code = code_of(class, "test", descriptor).bytes.to_vec();
    let after_code = code_of(&patched, "test", descriptor).bytes.to_vec();
    let changed: Vec<(usize, u8, u8)> = before_code
        .iter()
        .zip(&after_code)
        .enumerate()
        .filter_map(|(index, (left, right))| (*left != *right).then_some((index, *left, *right)))
        .collect();
    let &[(index, before_opcode, after_opcode)] = changed.as_slice() else {
        panic!("the only instruction edit is the store that discarded the field: {changed:?}");
    };
    assert_eq!(index, usize::try_from(pop).expect("bci"));
    assert!(
        matches!(before_opcode, 0x4b..=0x4e) && after_opcode == 0x57,
        "that edit turns the one-byte astore into pop: {before_opcode:#x} -> {after_opcode:#x}"
    );
    assert_physical_fallback(
        "popped-field",
        &patched,
        "PoppedField",
        "test",
        &physical,
        &["try {", "finally {"],
    );
}

/// `aload`, `getfield`, `pop` and a no-argument `invokestatic` stay one block, and the handler
/// opens on the call. The field read and the `pop` are both outside, so a null receiver throws
/// before the protected range; writing the discarded field as the call's qualifier would run the
/// finally anyway.
#[test]
fn qualifier_pop_outside_the_range_stays_fallback() {
    let scratch = ScratchDirectory::new("qualifier-before-call");
    let descriptor = "(Ljava/util/List;LPoppedField;)V";
    let compiled = compile_sources(&[("PoppedField", POPPED_FIELD)], &scratch.0);
    let class = &compiled
        .iter()
        .find(|(name, _)| name == "PoppedField")
        .expect("the popped-field probe compiles")
        .1;
    let before = inspect(class, "test", descriptor);
    let patched = protect_only_the_static_call(class, "test", descriptor);
    let physical = inspect(&patched, "test", descriptor);
    assert_two_row_shape("qualifier-before-call", &physical.rows);
    assert_eq!(
        rows_of(&before)[1],
        rows_of(&physical)[1],
        "the binding cleanup row stays"
    );
    assert_eq!(before.rows[0].end_bci, physical.rows[0].end_bci);
    assert_eq!(before.rows[0].handler_bci, physical.rows[0].handler_bci);
    let body = physical.rows[0].start_bci;
    let getfield = physical
        .bcis
        .iter()
        .copied()
        .find(|bci| opcode_at(&patched, "test", descriptor, *bci) == 0xb4)
        .expect("the probe reads a field");
    let receiver = physical
        .bcis
        .iter()
        .copied()
        .rfind(|bci| *bci < getfield)
        .expect("the field has a receiver");
    let pop = next_instruction(&patched, "test", descriptor, getfield);
    let call = next_instruction(&patched, "test", descriptor, pop);
    assert!(
        before.rows[0].start_bci <= getfield && getfield < before.rows[0].end_bci,
        "the unpatched row covers the field read"
    );
    assert_eq!(
        next_instruction(&patched, "test", descriptor, receiver),
        getfield,
        "the nullable receiver is loaded immediately before the field"
    );
    assert_ne!(
        opcode_at(&patched, "test", descriptor, receiver),
        0x2a,
        "the field receiver is not this, so a null reference throws at getfield"
    );
    assert!(
        matches!(
            opcode_at(&patched, "test", descriptor, receiver),
            0x19 | 0x2b..=0x2d
        ),
        "the field receiver is a local load"
    );
    assert!(
        getfield < pop && pop < body && call == body && call < physical.rows[0].end_bci,
        "the row opens on the call and leaves the pop outside: getfield {getfield}, pop {pop}, call {call}, row {:?}",
        rows_of(&physical)
    );
    assert_eq!(
        opcode_at(&patched, "test", descriptor, pop),
        0x57,
        "the instruction before the protected range is pop"
    );
    assert_eq!(
        opcode_at(&patched, "test", descriptor, call),
        0xb8,
        "the protected range opens on invokestatic"
    );
    assert_eq!(
        next_instruction(&patched, "test", descriptor, call),
        physical.rows[0].end_bci,
        "the no-argument call is the last instruction of the protected range"
    );
    assert!(
        physical.heads.range((getfield + 1)..=call).next().is_none(),
        "the field read, the pop and the call stay in one block: heads {:?}",
        physical.heads
    );
    let before_code = code_of(class, "test", descriptor).bytes.to_vec();
    let after_code = code_of(&patched, "test", descriptor).bytes.to_vec();
    let changed: Vec<(usize, u8, u8)> = before_code
        .iter()
        .zip(&after_code)
        .enumerate()
        .filter_map(|(index, (left, right))| (*left != *right).then_some((index, *left, *right)))
        .collect();
    let &[(index, before_opcode, after_opcode)] = changed.as_slice() else {
        panic!("the only instruction edit is the store that discarded the field: {changed:?}");
    };
    assert_eq!(index, usize::try_from(pop).expect("bci"));
    assert!(
        matches!(before_opcode, 0x4b..=0x4e) && after_opcode == 0x57,
        "that edit turns the one-byte astore into pop: {before_opcode:#x} -> {after_opcode:#x}"
    );
    assert_physical_fallback(
        "qualifier-before-call",
        &patched,
        "PoppedField",
        "test",
        &physical,
        &["try {", "finally {"],
    );
}

/// A `goto` at BCI 0 whose target is the next instruction, fused into the protected body.
/// Every physical instruction of the successful projection, including that omitted transfer,
/// is present in the public source map.
#[test]
fn leading_goto_fused_into_the_body_keeps_a_source_origin() {
    let scratch = ScratchDirectory::new("goto");
    let compiled = compile_sources(&[("LoopFinallyProbe", SAME_LAYOUT_SOURCE)], &scratch.0);
    let class = &compiled
        .iter()
        .find(|(name, _)| name == "LoopFinallyProbe")
        .expect("the probe compiles")
        .1;
    let patched = insert_leading_goto(class, "test", "(Ljava/util/List;)V");
    let physical = inspect(&patched, "test", "(Ljava/util/List;)V");
    assert_eq!(physical.bcis.first().copied(), Some(0));
    assert_eq!(
        opcode_at(&patched, "test", "(Ljava/util/List;)V", 0),
        0xa7,
        "BCI 0 is the leading goto"
    );
    assert_two_row_shape("leading-goto", &physical.rows);
    assert!(
        physical.rows[0].start_bci > 0,
        "the goto stands outside the protected range: {:?}",
        rows_of(&physical)
    );
    let snapshot = open(&patched);
    let report = recovered("LoopFinallyProbe", &snapshot, "test");
    assert_one_iterable_finally("leading-goto", &report, "call1(", "call2(");
    for bci in &physical.bcis {
        assert!(
            !report.source_map.of_bci(*bci).is_empty(),
            "BCI {bci} has no source origin\n{}",
            report.text
        );
    }
}

/// The handler block is the binding `astore` plus one `goto` to the iterator prelude. The
/// binding row covers the store and not the `goto`. A second entry and a second instruction
/// beside that pair stay fallback, and the `goto` keeps a public source origin.
#[test]
fn handler_binding_in_its_own_block_still_recovers_one_finally() {
    let scratch = ScratchDirectory::new("binding");
    let compiled = compile_sources(&[("LoopFinallyProbe", SAME_LAYOUT_SOURCE)], &scratch.0);
    let class = &compiled
        .iter()
        .find(|(name, _)| name == "LoopFinallyProbe")
        .expect("the probe compiles")
        .1;
    let descriptor = "(Ljava/util/List;)V";
    let split = insert_handler_goto(class, "test", descriptor, &[]);
    let physical = inspect(&split, "test", descriptor);
    assert_two_row_shape("binding-block", &physical.rows);
    let store = physical.rows[0].handler_bci;
    let goto_bci = next_instruction(&split, "test", descriptor, store);
    let prelude = next_instruction(&split, "test", descriptor, goto_bci);
    assert_eq!(
        opcode_at(&split, "test", descriptor, goto_bci),
        0xa7,
        "the handler block's second instruction is the goto"
    );
    assert_eq!(
        physical.rows[1].end_bci,
        goto_bci,
        "the binding row stops before the goto: {:?}",
        rows_of(&physical)
    );
    assert!(
        physical.heads.contains(&prelude),
        "the iterator prelude must be its own block head: {prelude}, heads {:?}",
        physical.heads
    );
    let snapshot = open(&split);
    let report = recovered("LoopFinallyProbe", &snapshot, "test");
    assert_one_iterable_finally("binding-block", &report, "call1(", "call2(");
    for bci in &physical.bcis {
        assert!(
            !report.source_map.of_bci(*bci).is_empty(),
            "BCI {bci} has no source origin\n{}",
            report.text
        );
    }

    // A `nop` beside the store is a second instruction, not the one `goto`. The predecessor
    // check refuses it, so the method stays a fallback.
    let second_write = insert_handler_goto(class, "test", descriptor, &[0x00]);
    let write_physical = inspect(&second_write, "test", descriptor);
    assert_physical_fallback(
        "binding-second-write",
        &second_write,
        "LoopFinallyProbe",
        "test",
        &write_physical,
        &["finally {", "try {"],
    );
}

const DIVIDE_DESCRIPTOR: &str = "(Ljava/util/List;II)V";

const DIVIDE_BEFORE_TRY: &str = r#"
public class DivideBeforeTry {
    private int count;

    private void call1(int value) {
        this.count += value;
    }

    private void call2(Object item) {
        this.count += item.hashCode();
    }

    public void test(java.util.List<Object> list, int dividend, int divisor) {
        try {
            this.call1(dividend / divisor);
        } finally {
            for (Object item : list) {
                this.call2(item);
            }
        }
    }
}
"#;

const STORED_DIVIDE: &str = r#"
public class StoredDivide {
    private int count;

    private void call1(int value) {
        this.count += value;
    }

    private void call2(Object item) {
        this.count += item.hashCode();
    }

    public void test(java.util.List<Object> list, int dividend, int divisor) {
        try {
            int value = dividend / divisor;
            this.call1(value);
        } finally {
            for (Object item : list) {
                this.call2(item);
            }
        }
    }
}
"#;

const POPPED_FIELD: &str = r#"
public class PoppedField {
    public PoppedField next;

    private int count;

    private static void work() {}

    private void call2(Object item) {
        this.count += item.hashCode();
    }

    public void test(java.util.List<Object> list, PoppedField receiver) {
        try {
            Object ignored = receiver.next;
            work();
        } finally {
            for (Object item : list) {
                this.call2(item);
            }
        }
    }
}
"#;

const NEGATED_DIVIDE: &str = r#"
public class NegatedDivide {
    private int count;

    private static void consume(int value) {
        consumed = value;
    }

    private static int consumed;

    private void call2(Object item) {
        this.count += item.hashCode();
    }

    public void test(java.util.List<Object> list, int dividend, int divisor) {
        try {
            consume(-(dividend / divisor));
        } finally {
            for (Object item : list) {
                this.call2(item);
            }
        }
    }
}
"#;

fn opcode_at(bytes: &[u8], method: &str, descriptor: &str, bci: u32) -> u8 {
    let code = code_of(bytes, method, descriptor);
    code.bytes[usize::try_from(bci).expect("bci")]
}

fn next_instruction(bytes: &[u8], method: &str, descriptor: &str, bci: u32) -> u32 {
    let code = code_of(bytes, method, descriptor);
    let index = code
        .bcis
        .iter()
        .position(|start| *start == bci)
        .expect("instruction");
    code.bcis[index + 1]
}

/// The body row opens on the `invoke` that consumes the `idiv`, leaving the division outside
/// the handler.
fn protect_only_the_consuming_call(bytes: &[u8], method: &str, descriptor: &str) -> Vec<u8> {
    let code = code_of(bytes, method, descriptor);
    let idiv = code
        .bcis
        .iter()
        .copied()
        .find(|bci| code.bytes[usize::try_from(*bci).expect("bci")] == 0x6c)
        .expect("idiv");
    let invoke = code
        .bcis
        .iter()
        .copied()
        .find(|bci| *bci > idiv && is_invoke(code.bytes[usize::try_from(*bci).expect("bci")]))
        .expect("the call after idiv");
    let mut patched = bytes.to_vec();
    let mut found = false;
    for row in 0..code.exception_rows {
        let start = code.exception_table + 2 + row * 8;
        let row_start = u16::from_be_bytes([patched[start], patched[start + 1]]);
        let handler = u16::from_be_bytes([patched[start + 4], patched[start + 5]]);
        if u32::from(row_start) < u32::from(handler) {
            patched[start..start + 2]
                .copy_from_slice(&u16::try_from(invoke).expect("bci").to_be_bytes());
            found = true;
        }
    }
    assert!(found, "the body row is in the exception table");
    patched
}

/// The body row opens on the `istore` that consumes the `idiv`, leaving the division outside
/// the handler. The store and the load that observes it move to a slot the finally does not
/// reuse, so the assignment is not refused for sharing the iterator's local.
fn protect_from_the_store(bytes: &[u8], method: &str, descriptor: &str) -> Vec<u8> {
    let code = code_of(bytes, method, descriptor);
    let idiv = code
        .bcis
        .iter()
        .copied()
        .find(|bci| code.bytes[usize::try_from(*bci).expect("bci")] == 0x6c)
        .expect("idiv");
    let istore = code
        .bcis
        .iter()
        .copied()
        .find(|bci| *bci > idiv && code.bytes[usize::try_from(*bci).expect("bci")] == 0x36)
        .expect("istore");
    let stored = code.bytes[usize::try_from(istore).expect("bci") + 1];
    let iload = code
        .bcis
        .iter()
        .copied()
        .find(|bci| {
            *bci > istore
                && code.bytes[usize::try_from(*bci).expect("bci")] == 0x15
                && code.bytes[usize::try_from(*bci).expect("bci") + 1] == stored
        })
        .expect("the store is read");
    let max_locals_at = code.code_length_at - 2;
    let max_locals = u16::from_be_bytes([bytes[max_locals_at], bytes[max_locals_at + 1]]);
    let new_slot = u8::try_from(max_locals).expect("the fresh slot fits one byte");
    let mut patched = bytes.to_vec();
    patched[code.code_start + usize::try_from(istore).expect("bci") + 1] = new_slot;
    patched[code.code_start + usize::try_from(iload).expect("bci") + 1] = new_slot;
    patched[max_locals_at..max_locals_at + 2].copy_from_slice(&(max_locals + 1).to_be_bytes());
    let code = code_of(&patched, method, descriptor);
    move_body_row_start(&patched, &code, istore)
}

/// The store that discards `getfield` becomes `pop`, and the body row opens on that `pop`.
/// The field read stays in the same block, outside the handler, ahead of the no-arg call.
fn protect_from_the_pop(bytes: &[u8], method: &str, descriptor: &str) -> Vec<u8> {
    let code = code_of(bytes, method, descriptor);
    let getfield = code
        .bcis
        .iter()
        .copied()
        .find(|bci| code.bytes[usize::try_from(*bci).expect("bci")] == 0xb4)
        .expect("getfield");
    let store = code
        .bcis
        .iter()
        .copied()
        .find(|bci| *bci > getfield)
        .expect("the store follows getfield");
    let opcode = code.bytes[usize::try_from(store).expect("bci")];
    assert!(
        matches!(opcode, 0x4b..=0x4e),
        "the discarded field is a one-byte astore, found {opcode:#x}"
    );
    let mut patched = bytes.to_vec();
    patched[code.code_start + usize::try_from(store).expect("bci")] = 0x57;
    let code = code_of(&patched, method, descriptor);
    move_body_row_start(&patched, &code, store)
}

/// The store that discards `getfield` becomes `pop`, and the body row opens on the
/// `invokestatic` after that `pop`. The field read and the pop stay outside the handler.
fn protect_only_the_static_call(bytes: &[u8], method: &str, descriptor: &str) -> Vec<u8> {
    let popped = protect_from_the_pop(bytes, method, descriptor);
    let code = code_of(&popped, method, descriptor);
    let getfield = code
        .bcis
        .iter()
        .copied()
        .find(|bci| code.bytes[usize::try_from(*bci).expect("bci")] == 0xb4)
        .expect("getfield");
    let pop = code
        .bcis
        .iter()
        .copied()
        .find(|bci| *bci > getfield)
        .expect("the pop follows getfield");
    assert_eq!(
        code.bytes[usize::try_from(pop).expect("bci")],
        0x57,
        "the discarded field is a pop"
    );
    let call = code
        .bcis
        .iter()
        .copied()
        .find(|bci| *bci > pop)
        .expect("the static call follows the pop");
    assert_eq!(
        code.bytes[usize::try_from(call).expect("bci")],
        0xb8,
        "the call after the pop is invokestatic"
    );
    move_body_row_start(&popped, &code, call)
}

fn move_body_row_start(bytes: &[u8], code: &Code<'_>, at: u32) -> Vec<u8> {
    let mut patched = bytes.to_vec();
    let mut found = false;
    for row in 0..code.exception_rows {
        let start = code.exception_table + 2 + row * 8;
        let row_start = u16::from_be_bytes([patched[start], patched[start + 1]]);
        let handler = u16::from_be_bytes([patched[start + 4], patched[start + 5]]);
        if u32::from(row_start) < u32::from(handler) {
            patched[start..start + 2]
                .copy_from_slice(&u16::try_from(at).expect("bci").to_be_bytes());
            found = true;
        }
    }
    assert!(found, "the body row is in the exception table");
    patched
}

/// The body row opens on the `ineg` that consumes the `idiv`, leaving the division outside
/// the handler.
fn protect_from_the_negation(bytes: &[u8], method: &str, descriptor: &str) -> Vec<u8> {
    let code = code_of(bytes, method, descriptor);
    let idiv = code
        .bcis
        .iter()
        .copied()
        .find(|bci| code.bytes[usize::try_from(*bci).expect("bci")] == 0x6c)
        .expect("idiv");
    let ineg = code
        .bcis
        .iter()
        .copied()
        .find(|bci| *bci > idiv && code.bytes[usize::try_from(*bci).expect("bci")] == 0x74)
        .expect("ineg");
    let mut patched = bytes.to_vec();
    let mut found = false;
    for row in 0..code.exception_rows {
        let start = code.exception_table + 2 + row * 8;
        let row_start = u16::from_be_bytes([patched[start], patched[start + 1]]);
        let handler = u16::from_be_bytes([patched[start + 4], patched[start + 5]]);
        if u32::from(row_start) < u32::from(handler) {
            patched[start..start + 2]
                .copy_from_slice(&u16::try_from(ineg).expect("bci").to_be_bytes());
            found = true;
        }
    }
    assert!(found, "the body row is in the exception table");
    patched
}

fn is_invoke(opcode: u8) -> bool {
    matches!(opcode, 0xb6 | 0xb7 | 0xb8 | 0xb9)
}

/// `goto` at BCI 0, target the instruction that used to be first. Branch offsets are unchanged
/// because every old instruction and its target move by the same three bytes.
fn insert_leading_goto(bytes: &[u8], method: &str, descriptor: &str) -> Vec<u8> {
    let code = code_of(bytes, method, descriptor);
    let mut body = Vec::with_capacity(code.bytes.len() + 3);
    body.extend_from_slice(&[0xa7, 0x00, 0x03]);
    body.extend_from_slice(code.bytes);
    rebuild_code(bytes, &code, &body, 3, true)
}

/// Insert `prefix` and a `goto` to the old next instruction between the binding store and the
/// iterator prelude. The binding row's end stays on the first inserted byte, so it still covers
/// only the store. Branch offsets and stack-map positions at or after that byte move with the
/// insertion.
fn insert_handler_goto(bytes: &[u8], method: &str, descriptor: &str, prefix: &[u8]) -> Vec<u8> {
    let code = code_of(bytes, method, descriptor);
    let store = handler_store(&code);
    let at = code
        .bcis
        .iter()
        .copied()
        .find(|bci| *bci > store)
        .expect("the prelude follows the store");
    let growth = u32::try_from(prefix.len()).expect("prefix") + 3;
    let mut body = Vec::with_capacity(code.bytes.len() + usize::try_from(growth).expect("growth"));
    let at_index = usize::try_from(at).expect("bci");
    body.extend_from_slice(&code.bytes[..at_index]);
    body.extend_from_slice(prefix);
    body.extend_from_slice(&[0xa7, 0x00, 0x03]);
    body.extend_from_slice(&code.bytes[at_index..]);
    fix_branch_offsets(&mut body, &code, at, growth);
    let mut patched = rebuild_code(bytes, &code, &body, 0, false);
    let table = code.code_start + body.len();
    shift_exception_pcs(&mut patched, table, code.exception_rows, at, growth);
    let attributes = table + 2 + code.exception_rows * 8;
    shift_stack_map_after(&mut patched, attributes, at, growth);
    patched
}

fn fix_branch_offsets(body: &mut [u8], code: &Code<'_>, at: u32, growth: u32) {
    for &bci in &code.bcis {
        let opcode = code.bytes[usize::try_from(bci).expect("bci")];
        if !matches!(opcode, 0x99..=0xa7 | 0xc6 | 0xc7) {
            continue;
        }
        let index = usize::try_from(bci).expect("bci");
        let old_offset = i16::from_be_bytes([code.bytes[index + 1], code.bytes[index + 2]]);
        let old_target = i32::try_from(bci).expect("bci") + i32::from(old_offset);
        let new_bci = if bci >= at { bci + growth } else { bci };
        let new_target = if old_target >= i32::try_from(at).expect("at") {
            old_target + i32::try_from(growth).expect("growth")
        } else {
            old_target
        };
        let new_offset = i16::try_from(new_target - i32::try_from(new_bci).expect("bci"))
            .expect("the shifted branch still fits");
        let pos = usize::try_from(new_bci).expect("bci") + 1;
        body[pos..pos + 2].copy_from_slice(&new_offset.to_be_bytes());
    }
}

fn shift_exception_pcs(bytes: &mut [u8], table: usize, rows: usize, at: u32, growth: u32) {
    for row in 0..rows {
        for field in 0..3 {
            let pos = table + 2 + row * 8 + field * 2;
            let pc = u32::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
            if pc > at {
                bytes[pos..pos + 2]
                    .copy_from_slice(&u16::try_from(pc + growth).expect("pc").to_be_bytes());
            }
        }
    }
}

fn shift_stack_map_after(bytes: &mut [u8], attributes: usize, at: u32, growth: u32) {
    let count = usize::from(u16::from_be_bytes([
        bytes[attributes],
        bytes[attributes + 1],
    ]));
    let mut cursor = attributes + 2;
    for _ in 0..count {
        let length_at = cursor + 2;
        let length = usize::try_from(u32::from_be_bytes(
            bytes[length_at..length_at + 4].try_into().unwrap(),
        ))
        .expect("length");
        let info = length_at + 4;
        if bytes[info] == 0 {
            bump_stack_map_frame(&mut bytes[info..info + length], at, growth);
        }
        cursor = info + length;
    }
}

fn bump_stack_map_frame(info: &mut [u8], at: u32, growth: u32) {
    let frames = usize::from(u16::from_be_bytes([info[0], info[1]]));
    let mut cursor = 2usize;
    let mut previous = -1i32;
    for index in 0..frames {
        let kind = info[cursor];
        let delta = if kind <= 63 {
            u32::from(kind)
        } else if (64..=127).contains(&kind) {
            u32::from(kind - 64)
        } else {
            u32::from(u16::from_be_bytes([info[cursor + 1], info[cursor + 2]]))
        };
        let absolute = if index == 0 {
            i32::try_from(delta).expect("delta")
        } else {
            previous + i32::try_from(delta).expect("delta") + 1
        };
        if absolute >= i32::try_from(at).expect("at") {
            let updated = delta + growth;
            if kind <= 63 {
                assert!(
                    updated <= 63,
                    "same_frame offset {updated} needs a wider frame"
                );
                info[cursor] = u8::try_from(updated).expect("frame");
            } else if (64..=127).contains(&kind) {
                assert!(
                    updated <= 63,
                    "same_locals offset {updated} needs a wider frame"
                );
                info[cursor] = u8::try_from(64 + updated).expect("frame");
            } else {
                info[cursor + 1..cursor + 3]
                    .copy_from_slice(&u16::try_from(updated).expect("offset").to_be_bytes());
            }
            return;
        }
        previous = absolute;
        cursor = skip_frame(info, cursor);
    }
}

fn skip_frame(info: &[u8], cursor: usize) -> usize {
    let kind = info[cursor];
    if kind <= 63 {
        return cursor + 1;
    }
    if (64..=127).contains(&kind) {
        return skip_verification(info, cursor + 1);
    }
    match kind {
        247 => skip_verification(info, cursor + 3),
        248..=251 => cursor + 3,
        252..=254 => {
            let mut next = cursor + 3;
            for _ in 0..(kind - 251) {
                next = skip_verification(info, next);
            }
            next
        }
        255 => {
            let mut next = cursor + 3;
            let locals = usize::from(u16::from_be_bytes([info[next], info[next + 1]]));
            next += 2;
            for _ in 0..locals {
                next = skip_verification(info, next);
            }
            let stack = usize::from(u16::from_be_bytes([info[next], info[next + 1]]));
            next += 2;
            for _ in 0..stack {
                next = skip_verification(info, next);
            }
            next
        }
        other => panic!("stack map frame {other}"),
    }
}

fn skip_verification(info: &[u8], cursor: usize) -> usize {
    match info[cursor] {
        7 | 8 => cursor + 3,
        _ => cursor + 1,
    }
}

fn handler_store(code: &Code<'_>) -> u32 {
    code.rows
        .iter()
        .find(|row| row.0 == row.2)
        .map(|row| row.0)
        .expect("the binding row starts at its handler")
}

struct Code<'a> {
    bytes: &'a [u8],
    bcis: Vec<u32>,
    code_start: usize,
    code_length_at: usize,
    attribute_length_at: usize,
    exception_table: usize,
    exception_rows: usize,
    rows: Vec<(u32, u32, u32)>,
}

fn code_of<'a>(bytes: &'a [u8], method: &str, descriptor: &str) -> Code<'a> {
    let located = locate_code(bytes, method, descriptor);
    let code_length = u32::from_be_bytes(
        bytes[located.code_length_at..located.code_length_at + 4]
            .try_into()
            .unwrap(),
    );
    let code_start = located.code_length_at + 4;
    let code_end = code_start + usize::try_from(code_length).expect("code length");
    let body = &bytes[code_start..code_end];
    let bcis = inspect(bytes, method, descriptor).bcis;
    let exception_table = code_end;
    let exception_rows = usize::from(u16::from_be_bytes([
        bytes[exception_table],
        bytes[exception_table + 1],
    ]));
    let mut rows = Vec::new();
    for row in 0..exception_rows {
        let at = exception_table + 2 + row * 8;
        rows.push((
            u32::from(u16::from_be_bytes([bytes[at], bytes[at + 1]])),
            u32::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]])),
            u32::from(u16::from_be_bytes([bytes[at + 4], bytes[at + 5]])),
        ));
    }
    Code {
        bytes: body,
        bcis,
        code_start,
        code_length_at: located.code_length_at,
        attribute_length_at: located.attribute_length_at,
        exception_table,
        exception_rows,
        rows,
    }
}

struct LocatedCode {
    attribute_length_at: usize,
    code_length_at: usize,
}

fn locate_code(bytes: &[u8], method: &str, descriptor: &str) -> LocatedCode {
    let mut cursor = 8usize;
    let cp_count = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
    cursor += 2;
    let mut utf8 = Vec::new();
    let mut index = 1u16;
    while index < cp_count {
        let tag = bytes[cursor];
        cursor += 1;
        let (size, wide) = match tag {
            1 => {
                let len = usize::from(u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]));
                utf8.push((index, cursor + 2..cursor + 2 + len));
                (2 + len, false)
            }
            7 | 8 | 16 | 19 | 20 => (2, false),
            15 => (3, false),
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => (4, false),
            5 | 6 => (8, true),
            other => panic!("constant pool tag {other}"),
        };
        cursor += size;
        index += if wide { 2 } else { 1 };
    }
    let utf8_at = |target: &str| {
        utf8.iter()
            .find(|(_, range)| &bytes[range.clone()] == target.as_bytes())
            .map(|(index, _)| *index)
    };
    let method_name = utf8_at(method).expect("method name");
    let method_descriptor = utf8_at(descriptor).expect("method descriptor");
    let code_name = utf8_at("Code").expect("Code attribute");
    cursor += 6; // access, this, super
    let interfaces = usize::from(u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]));
    cursor += 2 + interfaces * 2;
    cursor = skip_members(bytes, cursor);
    let methods = usize::from(u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]));
    cursor += 2;
    for _ in 0..methods {
        cursor += 2; // access
        let name = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
        let desc = u16::from_be_bytes([bytes[cursor + 2], bytes[cursor + 3]]);
        cursor += 4;
        let attributes = usize::from(u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]));
        cursor += 2;
        let matched = name == method_name && desc == method_descriptor;
        for _ in 0..attributes {
            let attr_name = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]);
            let length_at = cursor + 2;
            let length = u32::from_be_bytes(bytes[length_at..length_at + 4].try_into().unwrap());
            if matched && attr_name == code_name {
                return LocatedCode {
                    attribute_length_at: length_at,
                    code_length_at: length_at + 4 + 4, // past length, max_stack, max_locals
                };
            }
            cursor = length_at + 4 + usize::try_from(length).expect("attribute length");
        }
    }
    panic!("method {method} {descriptor} has no Code attribute");
}

fn skip_members(bytes: &[u8], mut cursor: usize) -> usize {
    let count = usize::from(u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]));
    cursor += 2;
    for _ in 0..count {
        cursor += 6; // access, name, descriptor
        let attributes = usize::from(u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]));
        cursor += 2;
        for _ in 0..attributes {
            let length = u32::from_be_bytes(bytes[cursor + 2..cursor + 6].try_into().unwrap());
            cursor += 6 + usize::try_from(length).expect("attribute length");
        }
    }
    cursor
}

fn rebuild_code(
    bytes: &[u8],
    code: &Code<'_>,
    body: &[u8],
    exception_delta: u32,
    shift_frames: bool,
) -> Vec<u8> {
    let old_length = u32::from_be_bytes(
        bytes[code.code_length_at..code.code_length_at + 4]
            .try_into()
            .unwrap(),
    );
    let growth = u32::try_from(body.len()).expect("code") - old_length;
    let mut patched = bytes.to_vec();
    let attribute_length = u32::from_be_bytes(
        patched[code.attribute_length_at..code.attribute_length_at + 4]
            .try_into()
            .unwrap(),
    );
    patched[code.attribute_length_at..code.attribute_length_at + 4]
        .copy_from_slice(&(attribute_length + growth).to_be_bytes());
    patched[code.code_length_at..code.code_length_at + 4]
        .copy_from_slice(&u32::try_from(body.len()).expect("code").to_be_bytes());
    let code_end = code.code_start + usize::try_from(old_length).expect("length");
    patched.splice(code.code_start..code_end, body.iter().copied());
    let exception_table = code.code_start + body.len();
    let rows = code.exception_rows;
    for row in 0..rows {
        let at = exception_table + 2 + row * 8;
        for field in 0..3 {
            let pos = at + field * 2;
            let value = u32::from(u16::from_be_bytes([patched[pos], patched[pos + 1]]));
            let shifted = value + exception_delta;
            patched[pos..pos + 2]
                .copy_from_slice(&u16::try_from(shifted).expect("pc").to_be_bytes());
        }
    }
    if shift_frames {
        let attributes = exception_table + 2 + rows * 8;
        shift_stack_map(&mut patched, attributes, exception_delta);
    }
    patched
}

fn shift_stack_map(patched: &mut [u8], attributes: usize, delta: u32) {
    if delta == 0 {
        return;
    }
    let count = usize::from(u16::from_be_bytes([
        patched[attributes],
        patched[attributes + 1],
    ]));
    let mut cursor = attributes + 2;
    for _ in 0..count {
        let length_at = cursor + 2;
        let length = usize::try_from(u32::from_be_bytes(
            patched[length_at..length_at + 4].try_into().unwrap(),
        ))
        .expect("length");
        let info = length_at + 4;
        // `-g:none` leaves the stack map as the code attribute's only child. Its entry count's
        // high byte is zero; a line-number table would not be.
        if patched[info] == 0 {
            adjust_first_frame(&mut patched[info..info + length], delta);
        }
        cursor = info + length;
    }
}

fn adjust_first_frame(info: &mut [u8], delta: u32) {
    if info.len() < 2 {
        return;
    }
    let entries = u16::from_be_bytes([info[0], info[1]]);
    if entries == 0 {
        return;
    }
    let frame = info[2];
    if frame <= 63 {
        let updated = u32::from(frame) + delta;
        assert!(
            updated <= 63,
            "same_frame offset {updated} needs a wider encoding"
        );
        info[2] = u8::try_from(updated).expect("frame");
        return;
    }
    if (64..=127).contains(&frame) {
        let updated = u32::from(frame - 64) + delta;
        assert!(
            updated <= 63,
            "same_locals offset {updated} needs a wider encoding"
        );
        info[2] = u8::try_from(64 + updated).expect("frame");
        return;
    }
    if matches!(frame, 247 | 248 | 249 | 250 | 251 | 252 | 253 | 254 | 255) {
        let offset = u32::from(u16::from_be_bytes([info[3], info[4]]));
        info[3..5].copy_from_slice(&u16::try_from(offset + delta).expect("offset").to_be_bytes());
    }
}

#[test]
fn recovered_loop_finally_matches_original_execution() {
    let scratch = ScratchDirectory::new("exec");
    let original = scratch.0.join("original");
    let recovered_classes = scratch.0.join("recovered");
    let harness = scratch.0.join("harness");
    std::fs::create_dir(&original).unwrap();
    std::fs::create_dir(&recovered_classes).unwrap();
    std::fs::create_dir(&harness).unwrap();
    let source = scratch.0.join("LoopFinallyExec.java");
    std::fs::write(&source, EXEC_SOURCE).unwrap();
    let empty = scratch.0.join("empty");
    std::fs::create_dir(&empty).unwrap();
    javac(&original, &empty, &source);
    let bytes = std::fs::read(original.join("LoopFinallyExec.class")).unwrap();
    let text = class_text(&bytes, "LoopFinallyExec");
    assert!(
        text.contains("finally {"),
        "the positive class did not recover a finally:\n{text}"
    );
    assert_eq!(text.matches(".call2(").count(), 1, "{text}");
    let recovered_src = scratch.0.join("recovered-src");
    std::fs::create_dir(&recovered_src).unwrap();
    let recovered_source = recovered_src.join("LoopFinallyExec.java");
    std::fs::write(&recovered_source, &text).unwrap();
    javac(&recovered_classes, &empty, &recovered_source);
    let harness_source = scratch.0.join("LoopFinallyHarness.java");
    std::fs::write(&harness_source, HARNESS_SOURCE).unwrap();
    javac(&harness, &original, &harness_source);
    let original_cp = std::env::join_paths([&harness, &original]).unwrap();
    let recovered_cp = std::env::join_paths([&harness, &recovered_classes]).unwrap();
    for mode in [
        "normal",
        "normal-body",
        "iterator",
        "iterator-body",
        "hasNext",
        "hasNext-body",
        "next",
        "next-body",
        "item",
        "item-body",
    ] {
        let left = run_harness(&original_cp, mode);
        let right = run_harness(&recovered_cp, mode);
        assert_eq!(left, right, "{mode}\nrecovered source:\n{text}");
    }
}
