//! The multi-return loop finally's guard certificate reads structure — the three catch-all
//! rows reaching one handler, the anchor branch, the saved completions over one identical
//! receiver-only `()V` call, and one single-block do-while — and not any instruction
//! coordinate, opcode sequence, slot number, member name or constant-pool fingerprint. The
//! shape is compiled here at test time with javac (the `compile_sources` convention of
//! `s34_custom_container_acceptance`), mutated along the axes the repository's mutation rule
//! names, and recovered through the public `Engine::class_source` entry.
//!
//! Every admitted variant is checked two ways: the recovered statement states the `finally`
//! with one cleanup call and the returns inside the `try`, and the recovered class source
//! recompiles and behaves identically to the original classes under the same driver — the
//! repository's controlled recompile-and-execute comparison. The near-miss tables of the
//! design matrix (a three-row table whose body holds no loop, a named first row, and a body
//! row stretched over the success cleanup) are refused and publish no fabricated `finally`.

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
            "jarde-t5-structure-{prefix}-{}-{nonce}",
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

/// The assembled class source of one class file, as the public Engine entry presents it.
fn recovered_class_text(class_name: &str, bytes: &[u8]) -> String {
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
    match engine.class_source_with_evidence(
        slice::from_ref(&snapshot),
        &request,
        &RecoveryEvidenceRequest::all(),
        &mut budget,
    ) {
        Ok(OperationOutcome::Performed(report)) => report.text,
        other => panic!("{class_name}: unexpected class-source result: {other:?}"),
    }
}

/// The named method's own recovery report, as one class-source run presents it.
fn recovered_body(class_name: &str, bytes: &[u8], method_name: &str) -> String {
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
        .find(|method| method.item.name.raw().0 == method_name.as_bytes())
        .unwrap_or_else(|| panic!("{class_name}: the {method_name} method is presented"));
    let ClassSourceOutcome::Recovered { report, .. } = &method.outcome else {
        panic!(
            "{class_name}: the {method_name} body keeps its report: {:?}",
            method.outcome
        )
    };
    report.text.clone()
}

/// The shape whose cast helper is private: JDK 23's `javac --release 8` reaches a private
/// instance method with `invokespecial` — the one opcode difference the fixed class's Java 11
/// build does not carry, and one the coordinate-pinned certificate rejected.
const PRIVATE_HELPER_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    private Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.ArrayList();
                do {
                    list.add(b.load(d));
                } while (d.toNext());
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// The whole shape with every member name changed, the cleanup call included: the
/// certificate reads the call's identity, not its name, so the renamed `shutdown` copy is
/// the same one shared call.
const ALL_RENAMED_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Kernel {}
    public interface Grain {}
    public interface Channel {
        boolean head();
        void shutdown();
        boolean stepNext();
    }
    public interface Pump {
        Channel draw(Grain g);
        Object read(Channel c);
    }
    public Grain convert(Kernel k) {
        return (Grain) k;
    }
    public java.util.List survey(Kernel k, Pump p) {
        Grain g = this.convert(k);
        if (g == null) {
            return null;
        }
        Channel c = p.draw(g);
        try {
            if (!c.head()) {
                return null;
            } else {
                java.util.List rows = new java.util.ArrayList();
                do {
                    rows.add(p.read(c));
                } while (c.stepNext());
                return rows;
            }
        } finally {
            c.shutdown();
        }
    }
}
"#;

/// One extra leading `long` parameter: every local slot after it moves, with the roles of
/// the stores unchanged.
const SLOT_SHIFTED_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(long pad, Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.ArrayList();
                do {
                    list.add(b.load(d));
                } while (d.toNext());
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// One extra discarded call before the protected range: every later instruction start
/// shifts, with the slots and the roles unchanged.
const BCI_SHIFTED_SOURCE: &str = r#"
public class RecoveryProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        b.load(d);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.ArrayList();
                do {
                    list.add(b.load(d));
                } while (d.toNext());
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// The near-miss table whose two protected paths close a body that holds no loop: three
/// catch-all rows in table order, but no back edge anywhere — no natural loop header the
/// certificate's own loop proof could name.
const NO_LOOP_SOURCE: &str = r#"
public class NoLoopProbe {
    public interface Seed {}
    public interface Item {}
    public interface Stream {
        boolean first();
        void close();
        boolean toNext();
    }
    public interface Flow {
        Stream f(Item c);
        Object load(Stream d);
    }
    public Item describe(Seed a) {
        return (Item) a;
    }
    public java.util.List probe(Seed a, Flow b) {
        Item c = this.describe(a);
        if (c == null) {
            return null;
        }
        Stream d = b.f(c);
        try {
            if (!d.first()) {
                return null;
            } else {
                java.util.List list = new java.util.ArrayList();
                list.add(b.load(d));
                return list;
            }
        } finally {
            d.close();
        }
    }
}
"#;

/// The driver both runs of one variant share: the early return and the looping return each
/// run once, the cleanup call is counted, and the driver prints the whole observable
/// behavior. The interface types are spelled for the run's own compilation — the original
/// classes nest them, the recovered text presents them top-level under their binary names —
/// and `arguments` is the probe call's own argument list, which the slot-shifted variant
/// pads. The probe's argument implements the shape's two interfaces at once, so its cast
/// helper runs as written.
#[allow(clippy::too_many_arguments)]
fn driver_source(
    names: &ShapeNames,
    seed_type: &str,
    item_type: &str,
    flow_type: &str,
    stream_type: &str,
    arguments: &str,
) -> String {
    let nm_first = names.first;
    let nm_next = names.next;
    let nm_draw = names.draw;
    let nm_read = names.read;
    let nm_cleanup = names.cleanup;
    let probe_method = names.method;
    format!(
        r#"
public class Driver {{
    static class ProbeSeed implements {seed_type}, {item_type} {{}}
    static int closes = 0;
    static {flow_type} flow(final boolean firstValue) {{
        final int[] loads = {{0}};
        return new {flow_type}() {{
            public {stream_type} {nm_draw}({item_type} c) {{
                return new {stream_type}() {{
                    int next = 0;
                    public boolean {nm_first}() {{ return firstValue; }}
                    public void {nm_cleanup}() {{
                        closes++;
                        System.out.println("closed " + closes);
                    }}
                    public boolean {nm_next}() {{ return ++next < 3; }}
                }};
            }}
            public Object {nm_read}({stream_type} d) {{
                loads[0]++;
                return "v" + loads[0];
            }}
        }};
    }}
    public static void main(String[] args) {{
        RecoveryProbe probe = new RecoveryProbe();
        {seed_type} seed = new ProbeSeed();
        boolean firstValue = false;
        System.out.println(probe.{probe_method}({arguments}));
        firstValue = true;
        System.out.println(probe.{probe_method}({arguments}));
        System.out.println("closes=" + closes);
    }}
}}
"#
    )
}

/// The whole observable behavior one variant's original classes and one recovered-and-
/// recompiled class set share: the early return closes once and returns `null`, the loop
/// closes once and returns the three loaded rows, and no path closes twice.
const DRIVER_EXPECTED: &str = "closed 1\nnull\nclosed 2\n[v1, v2, v3]\ncloses=2\n";

fn recovers_and_behaves(
    source: &str,
    names: &ShapeNames,
    arguments: &str,
    expected: &str,
    scratch_prefix: &str,
) {
    let ShapeNames {
        seed,
        item,
        flow,
        stream,
        ..
    } = names;
    let nested_driver = driver_source(
        names,
        &format!("RecoveryProbe.{seed}"),
        &format!("RecoveryProbe.{item}"),
        &format!("RecoveryProbe.{flow}"),
        &format!("RecoveryProbe.{stream}"),
        arguments,
    );
    let binary_driver = driver_source(
        names,
        &format!("RecoveryProbe${seed}"),
        &format!("RecoveryProbe${item}"),
        &format!("RecoveryProbe${flow}"),
        &format!("RecoveryProbe${stream}"),
        arguments,
    );
    let scratch = ScratchDirectory::new(scratch_prefix);
    let compiled = compile_sources(
        &[("RecoveryProbe", source), ("Driver", &nested_driver)],
        &scratch.0,
    );
    let bytes = compiled_class(&compiled, "RecoveryProbe");
    let class_text = recovered_class_text("RecoveryProbe", bytes);
    let body = recovered_body("RecoveryProbe", bytes, names.method);

    // The recovered statement: one finally, one cleanup call, no quoted bytecode.
    assert!(!body.contains("@bytecode"), "{scratch_prefix}: {body}");
    assert_eq!(
        body.matches("finally {").count(),
        1,
        "{scratch_prefix}: {body}"
    );
    assert_eq!(
        body.matches(&format!(".{}();", names.cleanup)).count(),
        1,
        "{scratch_prefix}: {body}"
    );
    assert!(body.contains("return null;"), "{scratch_prefix}: {body}");

    // The original behavior is deterministic, and the recovered source — the probe class and
    // its four nested interfaces, each recovered through the same entry — reproduces it.
    let original_output = run_driver(&scratch.0);
    assert_eq!(original_output, expected, "{scratch_prefix}: original");
    let recovered_scratch = ScratchDirectory::new(&format!("recompiled-{scratch_prefix}"));
    let mut recovered_sources: Vec<(String, String)> =
        vec![("RecoveryProbe".to_owned(), class_text)];
    for nested in [seed, item, flow, stream] {
        let nested_name = format!("RecoveryProbe${nested}");
        let nested_bytes = std::fs::read(scratch.0.join(format!("{nested_name}.class")))
            .expect("the compiled nested interface is read");
        let nested_text = recovered_class_text(&nested_name, &nested_bytes);
        recovered_sources.push((nested_name, nested_text));
    }
    recovered_sources.push(("Driver".to_owned(), binary_driver));
    let references: Vec<(&str, &str)> = recovered_sources
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    compile_sources(&references, &recovered_scratch.0);
    let recompiled_output = run_driver(&recovered_scratch.0);
    assert_eq!(
        recompiled_output, original_output,
        "{scratch_prefix}: the recompiled recovered source behaves identically"
    );
}

/// The names one variant spells: the four interface types and the five members the driver's
/// anonymous classes implement.
struct ShapeNames {
    method: &'static str,
    seed: &'static str,
    item: &'static str,
    flow: &'static str,
    stream: &'static str,
    first: &'static str,
    next: &'static str,
    draw: &'static str,
    read: &'static str,
    cleanup: &'static str,
}

const PLAIN_NAMES: ShapeNames = ShapeNames {
    method: "probe",
    seed: "Seed",
    item: "Item",
    flow: "Flow",
    stream: "Stream",
    first: "first",
    next: "toNext",
    draw: "f",
    read: "load",
    cleanup: "close",
};

const RENAMED_NAMES: ShapeNames = ShapeNames {
    method: "survey",
    seed: "Kernel",
    item: "Grain",
    flow: "Pump",
    stream: "Channel",
    first: "head",
    next: "stepNext",
    draw: "draw",
    read: "read",
    cleanup: "shutdown",
};

#[test]
fn private_helper_invokespecial_recompilation_recovers_and_behaves() {
    recovers_and_behaves(
        PRIVATE_HELPER_SOURCE,
        &PLAIN_NAMES,
        "seed, flow(firstValue)",
        DRIVER_EXPECTED,
        "invokespecial",
    );
}

#[test]
fn renamed_cleanup_call_recovers_and_behaves() {
    recovers_and_behaves(
        ALL_RENAMED_SOURCE,
        &RENAMED_NAMES,
        "seed, flow(firstValue)",
        DRIVER_EXPECTED,
        "renamed",
    );
}

#[test]
fn shifted_geometry_recovers_and_behaves() {
    for (name, source, arguments, expected) in [
        (
            "slot-shift",
            SLOT_SHIFTED_SOURCE,
            "1L, seed, flow(firstValue)",
            DRIVER_EXPECTED,
        ),
        // The shifted shape's own discarded call consumes the first loaded value before the
        // try, so the loop's three rows carry the next three.
        (
            "bci-shift",
            BCI_SHIFTED_SOURCE,
            "seed, flow(firstValue)",
            "closed 1
null
closed 2
[v2, v3, v4]
closes=2
",
        ),
    ] {
        recovers_and_behaves(source, &PLAIN_NAMES, arguments, expected, name);
    }
}

/// The three exception-table rows of the committed fixture's `test` method, each with its
/// byte offset inside the class bytes, plus the constant pool's first class index — the two
/// facts a near-miss table is patched with. The walk is the class file layout itself:
/// constant-pool entries are skipped by their own tag's width, then fields and methods by
/// their attribute lists.
fn test_exception_table(class: &[u8], method_name: &str) -> (Vec<(usize, [u16; 4])>, u16) {
    fn u2(class: &[u8], at: usize) -> usize {
        u16::from_be_bytes([class[at], class[at + 1]]) as usize
    }
    let mut names: Vec<Option<String>> = Vec::new();
    let mut first_class = None;
    let mut at = 4 + 2 + 2; // magic, minor_version, major_version
    let pool = u2(class, at);
    at += 2;
    let mut index = 1usize;
    while index < pool {
        let tag = class[at];
        at += 1;
        match tag {
            1 => {
                let length = u2(class, at);
                at += 2;
                names.push(Some(
                    String::from_utf8_lossy(&class[at..at + length]).into_owned(),
                ));
                at += length;
            }
            3 | 4 => at += 4,
            5 | 6 => {
                at += 8;
                index += 1;
                names.push(None);
            }
            7 => {
                if first_class.is_none() {
                    first_class = Some(index as u16);
                }
                names.push(None);
                at += 2;
            }
            8 | 16 | 19 | 20 => {
                names.push(None);
                at += 2;
            }
            9 | 10 | 11 | 12 | 17 | 18 => {
                names.push(None);
                at += 4;
            }
            15 => {
                names.push(None);
                at += 3;
            }
            other => panic!("unexpected constant pool tag {other}"),
        }
        index += 1;
    }
    let name_at = |position: usize| -> String {
        names[position - 1]
            .clone()
            .expect("the referenced entry is a UTF-8 constant")
    };
    at += 6; // access_flags, this_class, super_class
    let interfaces = u2(class, at);
    at += 2 + 2 * interfaces;
    let fields = u2(class, at);
    at += 2;
    for _ in 0..fields {
        at += 6;
        let attributes = u2(class, at);
        at += 2;
        for _ in 0..attributes {
            at += 2;
            let length = u32::from_be_bytes(class[at..at + 4].try_into().unwrap()) as usize;
            at += 4 + length;
        }
    }
    let methods = u2(class, at);
    at += 2;
    for _ in 0..methods {
        let name_index = u2(class, at + 2);
        at += 6;
        let attributes = u2(class, at);
        at += 2;
        for _ in 0..attributes {
            let attribute_name = name_at(u2(class, at));
            at += 2;
            let length = u32::from_be_bytes(class[at..at + 4].try_into().unwrap()) as usize;
            at += 4;
            if attribute_name == "Code" && name_at(name_index) == method_name {
                // max_stack, max_locals, code_length, code, exception_table_length.
                let code_length =
                    u32::from_be_bytes(class[at + 4..at + 8].try_into().unwrap()) as usize;
                let table = at + 8 + code_length;
                let rows = u2(class, table);
                let result = (0..rows)
                    .map(|row| {
                        let base = table + 2 + row * 8;
                        (
                            base,
                            [
                                u2(class, base) as u16,
                                u2(class, base + 2) as u16,
                                u2(class, base + 4) as u16,
                                u2(class, base + 6) as u16,
                            ],
                        )
                    })
                    .collect::<Vec<_>>();
                return (result, first_class.expect("the pool holds one class entry"));
            }
            at += length;
        }
    }
    panic!("the {method_name} method holds no Code attribute");
}

const FIXTURE_TEST5: &[u8] = include_bytes!(
    "./fixtures/recovered-inputs/evidence/java-syntax-2026-09-28/cf16-test5-multi-return/TestTryCatchFinally5$TestCls.class"
);

const FIXTURE_CLASS: &str = "jadx/tests/integration/trycatch/TestTryCatchFinally5$TestCls";

/// One near-miss table of the design matrix: the first row names a class instead of staying
/// catch-all. The certificate's own table shape refuses it and no `finally` is fabricated.
#[test]
fn named_first_row_refuses() {
    let (rows, class_index) = test_exception_table(FIXTURE_TEST5, "test");
    assert_eq!(
        rows.len(),
        3,
        "the fixture's table is the three-row shape the near-miss misses by one cell"
    );
    let (first_offset, _) = rows[0];
    let mut patched = FIXTURE_TEST5.to_vec();
    // The row's own catch type is its fourth u16 field.
    let catch_type = first_offset + 6;
    patched[catch_type..catch_type + 2].copy_from_slice(&class_index.to_be_bytes());
    let body = recovered_body(FIXTURE_CLASS, &patched, "test");
    assert!(!body.contains("finally {"), "{body}");
    assert!(!body.contains(".close();"), "{body}");
}

/// One near-miss table of the design matrix: the body row stretches past the loop's own end
/// to cover the success path's cleanup copy. The cleanup's receiver call would then sit
/// inside a protected range — the certificate refuses the shape outright.
#[test]
fn stretched_body_row_refuses() {
    let (rows, _) = test_exception_table(FIXTURE_TEST5, "test");
    assert_eq!(rows.len(), 3, "the fixture states the three-row shape");
    let (fields_offset, fields) = rows[1];
    assert_eq!(
        (fields[0], fields[1]),
        (44, 83),
        "the fixture's body row is the range the near-miss stretches"
    );
    let mut patched = FIXTURE_TEST5.to_vec();
    let end = fields_offset + 2;
    patched[end..end + 2].copy_from_slice(&92u16.to_be_bytes());
    let body = recovered_body(FIXTURE_CLASS, &patched, "test");
    assert!(!body.contains("finally {"), "{body}");
    assert!(
        !body.contains("java.util.ArrayList local"),
        "{body}"
    );
}

/// One near-miss table of the design matrix: the three catch-all rows are exactly in table
/// order, but the body they protect holds no loop — no back edge, so no natural loop header
/// the certificate's own loop proof could name. The shape is refused and the fallback
/// publishes the bytecode presentation.
#[test]
fn loopless_three_row_table_refuses() {
    let scratch = ScratchDirectory::new("no-loop");
    let compiled = compile_sources(&[("NoLoopProbe", NO_LOOP_SOURCE)], &scratch.0);
    let bytes = compiled_class(&compiled, "NoLoopProbe");
    let body = recovered_body("NoLoopProbe", bytes, "probe");
    assert!(body.contains("@bytecode"), "{body}");
    assert!(!body.contains("finally {"), "{body}");
    assert!(
        !body.contains("java.util.ArrayList local"),
        "{body}"
    );
}
