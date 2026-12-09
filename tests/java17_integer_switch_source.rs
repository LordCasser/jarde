//! Integer switch expressions through the public Engine
//! (`recover-java17-integer-switch-expressions` 2.2). Reuses `tests/common` (`ScratchDir`,
//! `class_source_request`, `java_tool`, `open_snapshot`, `store_jar`) and reads instruction
//! positions through `jarde_reader::classfile::{class_facts, method_code_facts}` on the same bytes
//! (the `d5_semantic_comparison` pattern), never a pinned BCI.
//!
//! Positive (`Consts`: dense / sparse / grouped constant-only arms, own default): under
//! `SourceTarget::JAVA_17` each method's text is a `return switch` with arrow arms, the grouped
//! keys stay `case 1, 2 ->`, every decoded instruction BCI of the body appears among the public
//! recovery source map's origins, and the physical body keeps javac's shape (one `ireturn`, the
//! arm `goto`s). The Java 17 and the Java 8 renderings of `Consts` + `Switches` compile with the
//! unchanged Driver under their own `--release` and run under `-Xverify:all` byte-identically to
//! the original classes. A renamed/re-keyed/re-valued variant built by javac 17 repeats the shape
//! at other BCIs. `Consts.coDefault` (a non-default key javac merges with `default`: one physical
//! target, one `ireturn`) is recovered as an ordinary statement switch under Java 17 too, the
//! shared target is asserted from the decoded switch operands, and Java 8 keeps every method as
//! a statement switch (`coDefault` as `case 2: default:` fallthrough labels, one `return`). Negative (`Switches`: arithmetic arms, call/throw arms, per-arm `return`, legal
//! fallthrough, shared return with an edge from outside the switch): these methods must omit arrow
//! switches. `sharedReturn` must also retain every instruction in its method-bound source map and
//! quote the incoming values, the outside edge, and the shared return under both source targets.
//! Sources: `tests/fixtures/java17-integer-switch-source/`.

mod common;

use common::{ScratchDir, class_source_request, java_tool, open_snapshot, store_jar};
use jarde::*;
use jarde_reader::classfile::{
    ControlFlowTargetKind, ImmediateValue, MethodCodeFacts, class_facts, method_code_facts,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

const CONSTS: &str = include_str!("fixtures/java17-integer-switch-source/Consts.java");
const SWITCHES: &str = include_str!("fixtures/java17-integer-switch-source/Switches.java");
const DRIVER: &str = include_str!("fixtures/java17-integer-switch-source/Driver.java");

/// The variant's driver: only the renamed `Keys` family, every case and default.
const VARIANT_DRIVER: &str = r#"package probe9;

public final class Driver {
    static void expect(int got, int want, String what) { if (got != want) throw new AssertionError(what + ": " + got); }
    public static void main(String[] a) {
        int[] xs = {4, 5, 6, 7, 20, 2000, 200000, 3, 0};
        for (int x : xs) System.out.println("x=" + x + " d=" + Keys.dense(x) + " s=" + Keys.sparse(x) + " g=" + Keys.grouped(x));
        expect(Keys.dense(4), 11, "d4"); expect(Keys.dense(5), -21, "d5"); expect(Keys.dense(6), 301, "d6"); expect(Keys.dense(7), -1, "dd");
        expect(Keys.sparse(20), 101, "s20"); expect(Keys.sparse(2000), 200000, "s2000"); expect(Keys.sparse(200000), 8, "s200000"); expect(Keys.sparse(7), 0, "sd");
        expect(Keys.grouped(4), 5, "g4"); expect(Keys.grouped(5), 5, "g5"); expect(Keys.grouped(3), 6, "g3"); expect(Keys.grouped(7), -5, "gd");
        for (int x = 3; x <= 7; x++) System.out.println("x=" + x + " cd=" + Keys.coDefault(x));
        expect(Keys.coDefault(3), 21, "cd3"); expect(Keys.coDefault(4), 11, "cd4"); expect(Keys.coDefault(5), 21, "cd5"); expect(Keys.coDefault(6), 21, "cd6");
        System.out.println("OK");
    }
}
"#;

fn present(snapshot: &ArtifactSnapshot, class: &str, target: SourceTarget) -> ClassSourceReport {
    let mut request = class_source_request(snapshot, class, EnvironmentPolicy::PlainJar);
    request.source_target = target;
    request.environment.profile.java_release = target.java_release();
    match Engine::new()
        .class_source_with_evidence(
            slice::from_ref(snapshot),
            &request,
            &RecoveryEvidenceRequest::all(),
            &mut task_budget(&[]).expect("bounded"),
        )
        .expect("request valid")
    {
        OperationOutcome::Performed(report) => report,
        other => panic!("scope: {class} must be Performed, got {other:?}"),
    }
}

/// The member block of the assembled class text declared as ` name(` (marker lines included).
fn block(class_text: &str, name: &str) -> String {
    let lines: Vec<&str> = class_text.lines().collect();
    let mut start = lines
        .iter()
        .position(|line| line.ends_with('{') && line.contains(&format!(" {name}(")))
        .unwrap_or_else(|| panic!("scope: no declaration of `{name}`\n{class_text}"));
    while start > 0 && lines[start - 1].trim_start().starts_with("//") {
        start -= 1;
    }
    let end = lines
        .iter()
        .skip(start + 1)
        .position(|line| *line == "    }")
        .map(|offset| start + 1 + offset)
        .unwrap_or_else(|| panic!("scope: `{name}` does not close at member depth\n{class_text}"));
    lines[start..=end].join("\n")
}

/// The assembled text with `//` comments removed, so markers never count as code.
fn code(report: &ClassSourceReport) -> String {
    common::non_comment_text(&report.text)
}

fn method<'a>(
    report: &'a ClassSourceReport,
    name: &str,
    descriptor: &str,
) -> &'a ClassSourceMethod {
    report
        .methods
        .iter()
        .find(|m| {
            m.item.name.raw().0.as_slice() == name.as_bytes()
                && m.item.descriptor.raw().0.as_slice() == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("scope: no method {name}{descriptor}\n{}", report.text))
}

fn decoded_method(bytes: &[u8], name: &str, descriptor: &str) -> MethodCodeFacts {
    let mut budget = task_budget(&[]).expect("bounded");
    let facts = class_facts(bytes, &mut budget).expect("class facts");
    let header = facts
        .methods
        .iter()
        .find(|m| {
            m.name.raw().0.as_slice() == name.as_bytes()
                && m.descriptor.raw().0.as_slice() == descriptor.as_bytes()
        })
        .unwrap_or_else(|| panic!("physical method {name}{descriptor}"));
    let code = method_code_facts(bytes, header, &mut budget).expect("code facts");
    assert!(
        code.stopped_at.is_none(),
        "complete decode of {name}{descriptor}"
    );
    code
}

/// Every decoded instruction start of the method `name` plus its physical shape (one `ireturn`,
/// one switch instruction, the arm `goto`s), read from the same bytes the Engine reads.
fn instruction_bcis(bytes: &[u8], name: &str, descriptor: &str) -> (Vec<u32>, InstructionShape) {
    let code = decoded_method(bytes, name, descriptor);
    let shape = InstructionShape {
        returns: code
            .instructions
            .iter()
            .filter(|i| i.opcode == 0xac)
            .count(),
        gotos: code
            .instructions
            .iter()
            .filter(|i| i.opcode == 0xa7)
            .count(),
        switches: code
            .instructions
            .iter()
            .filter(|i| i.opcode == 0xaa || i.opcode == 0xab)
            .count(),
    };
    (
        code.instructions
            .iter()
            .map(|instruction| instruction.bci)
            .collect(),
        shape,
    )
}

struct InstructionShape {
    returns: usize,
    gotos: usize,
    switches: usize,
}

/// Positive contract on one constant-only method, plus the source map covering its instructions.
fn assert_switch_expression(report: &ClassSourceReport, bytes: &[u8], name: &str, arms: &[&str]) {
    let text = block(&report.text, name);
    let code = common::non_comment_text(&text);
    assert!(
        code.contains("return switch ("),
        "projection: `{name}` is not a return switch:\n{text}"
    );
    assert!(
        code.contains("default ->"),
        "projection: `{name}` lacks its default arm:\n{text}"
    );
    for arm in arms {
        assert!(
            code.contains(arm),
            "projection: `{name}` lacks `{arm}`:\n{text}"
        );
    }
    let (_, shape) = instruction_bcis(bytes, name, "(I)I");
    assert_eq!(
        (shape.returns, shape.switches),
        (1, 1),
        "physical shape: `{name}` has one ireturn and one switch instruction"
    );
    assert!(
        shape.gotos >= 1,
        "physical shape: `{name}` arms goto the join"
    );
    assert_source_map_covers(report, bytes, name);
}

/// Every decoded instruction BCI of the recovered method `name` appears among the public
/// recovery source map's origins.
fn assert_source_map_covers(report: &ClassSourceReport, bytes: &[u8], name: &str) {
    let bcis = instruction_bcis(bytes, name, "(I)I").0;
    let member = method(report, name, "(I)I");
    let ClassSourceOutcome::Recovered { report: run, .. } = &member.outcome else {
        panic!("scope: {name} must be recovered")
    };
    // Origins bound to another physical method never count; when the map binds none at all,
    // every origin is taken (the member's own run is the only producer of this map).
    let origins: Vec<(u32, bool)> = run
        .source_map
        .segments()
        .iter()
        .flat_map(|segment| {
            let origin = segment.origin();
            std::iter::once(origin.primary())
                .chain(origin.derived().iter())
                .map(|o| (o.bci(), o.method() == Some(&member.item.identity)))
        })
        .collect();
    let bound = origins.iter().any(|(_, mine)| *mine);
    let anchored: Vec<u32> = origins
        .iter()
        .filter(|(_, mine)| bound && *mine || !bound)
        .map(|(bci, _)| *bci)
        .collect();
    for bci in bcis {
        assert!(
            anchored.contains(&bci),
            "source map: instruction BCI {bci} of {name} has no segment origin; anchored {anchored:?}"
        );
    }
}

/// A non-default key that javac merges with `default`: the switch operand of the key named by
/// `key` has the same relative target as the default operand (the structural fact, derived from
/// the decoded operands rather than a pinned BCI), one `ireturn`, and the recovered text is an
/// ordinary statement switch carrying the key and `default` (values are checked by the recompiled
/// run).
fn assert_shared_default_statement(report: &ClassSourceReport, bytes: &[u8], name: &str, key: i32) {
    let mut budget = task_budget(&[]).expect("bounded");
    let facts = class_facts(bytes, &mut budget).expect("class facts");
    let header = facts
        .methods
        .iter()
        .find(|m| {
            m.name.raw().0.as_slice() == name.as_bytes()
                && m.descriptor.raw().0.as_slice() == b"(I)I"
        })
        .unwrap_or_else(|| panic!("physical method {name}(I)I"));
    let code = method_code_facts(bytes, header, &mut budget).expect("code facts");
    let switches: Vec<&jarde_reader::classfile::SwitchOperands> = code
        .operands()
        .iter()
        .filter_map(|operands| operands.switch.as_ref())
        .collect();
    assert_eq!(switches.len(), 1, "physical shape: `{name}` has one switch");
    let (key_offset, default_offset) = match switches[0] {
        jarde_reader::classfile::SwitchOperands::Table {
            default_offset,
            low,
            offsets,
            ..
        } => (
            *offsets
                .get(usize::try_from(key - *low).expect("key in range"))
                .expect("key in table"),
            *default_offset,
        ),
        jarde_reader::classfile::SwitchOperands::Lookup {
            default_offset,
            pairs,
        } => (
            pairs
                .iter()
                .find(|(match_, _)| *match_ == key)
                .map(|(_, offset)| *offset)
                .expect("key in table"),
            *default_offset,
        ),
    };
    assert_eq!(
        key_offset, default_offset,
        "physical: `{name}` key {key} and default share one target"
    );
    assert_eq!(
        code.instructions
            .iter()
            .filter(|i| i.opcode == 0xac)
            .count(),
        1,
        "physical shape: `{name}` has one ireturn"
    );

    let text = block(&report.text, name);
    assert!(
        text.contains("switch ("),
        "projection: `{name}` is not a switch:\n{text}"
    );
    assert!(
        !text.contains("->"),
        "projection: `{name}` must not use arrow arms:\n{text}"
    );
    assert!(
        text.contains("default"),
        "projection: `{name}` lacks default:\n{text}"
    );
    assert!(
        text.contains(&format!("case {key}")),
        "projection: `{name}` lacks case {key}:\n{text}"
    );
    assert_source_map_covers(report, bytes, name);
}

/// No arrow switch in these methods' blocks under either target.
fn assert_no_switch_expression(report: &ClassSourceReport, names: &[&str], target: SourceTarget) {
    let code = code(report);
    for name in names {
        let block = block(&code, name);
        assert!(
            !(block.contains("switch") && block.contains("->")),
            "{target:?}: `{name}` must not be written as an arrow switch:\n{block}"
        );
    }
}

fn javac(dir: &Path, sources: &[PathBuf], stage: &str) {
    javac_release(dir, None, sources, 17, stage)
}

fn javac_release(
    dir: &Path,
    classpath: Option<&Path>,
    sources: &[PathBuf],
    release: u16,
    stage: &str,
) {
    let mut command = Command::new(java_tool("javac"));
    command.arg("--release").arg(release.to_string()).arg("-g");
    if let Some(classpath) = classpath {
        command.arg("-cp").arg(classpath);
    }
    let out = command
        .arg("-d")
        .arg(dir)
        .args(sources)
        .output()
        .expect("javac runs");
    assert!(
        out.status.success(),
        "{stage}: javac failed\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `-Xverify:all probe9.Driver` over `dir` plus any extra class-path entries (the frozen
/// `Switches.class` lives outside the emitted sources and is only offered at run time).
fn run(dir: &Path, extra: &[&Path], stage: &str) -> String {
    let mut parts = vec![dir.to_path_buf()];
    parts.extend(extra.iter().map(|p| p.to_path_buf()));
    let classpath = std::env::join_paths(parts).expect("the class path joins");
    let out = Command::new(java_tool("java"))
        .args(["-Xverify:all", "-cp"])
        .arg(classpath)
        .arg("probe9.Driver")
        .output()
        .expect("java runs");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "{stage}: run failed\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

/// Compile `consts`/`switches` sources in `dir`, return (Consts bytes, Switches bytes, snapshot).
fn build(dir: &Path, consts: &str, switches: &str) -> (Vec<u8>, Vec<u8>, ArtifactSnapshot) {
    let (consts_file, switches_file, driver) = (
        dir.join("Consts.java"),
        dir.join("Switches.java"),
        dir.join("Driver.java"),
    );
    fs::create_dir_all(dir).unwrap();
    fs::write(&consts_file, consts).unwrap();
    fs::write(&switches_file, switches).unwrap();
    fs::write(&driver, DRIVER).unwrap();
    javac(
        dir,
        &[consts_file, switches_file, driver],
        "compile (original)",
    );
    let consts = fs::read(dir.join("probe9/Consts.class")).unwrap();
    let switches = fs::read(dir.join("probe9/Switches.class")).unwrap();
    let jar = store_jar(&[
        (b"probe9/Consts.class".as_slice(), &consts),
        (b"probe9/Switches.class".as_slice(), &switches),
    ]);
    (consts, switches, open_snapshot(jar))
}

/// Emit both classes under `target` beside the original Driver, compile, run, compare.
/// Projection assertions first (the baseline red), then behaviour: `Consts` recompiled from
/// Jarde's text beside the **original** `Switches.class` (its fallback is not claimed to
/// recompile) and the unchanged Driver, under the target's own `--release`.
fn assert_family(
    snapshot: &ArtifactSnapshot,
    consts: &[u8],
    switches: &[u8],
    target: SourceTarget,
    expected: &str,
) {
    if target == SourceTarget::JAVA_17 {
        let consts_report = present(snapshot, "probe9/Consts", SourceTarget::JAVA_17);
        assert_switch_expression(
            &consts_report,
            consts,
            "dense",
            &["case 1 ->", "case 2 ->", "case 3 ->"],
        );
        assert_switch_expression(
            &consts_report,
            consts,
            "sparse",
            &["case 10 ->", "case 1000 ->", "case 100000 ->"],
        );
        assert_switch_expression(
            &consts_report,
            consts,
            "grouped",
            &["case 1, 2 ->", "case 3 ->"],
        );
        assert_shared_default_statement(&consts_report, consts, "coDefault", 2);
        assert_no_switch_expression(&consts_report, &["coDefault"], SourceTarget::JAVA_17);
        assert_no_switch_expression(
            &present(snapshot, "probe9/Switches", SourceTarget::JAVA_17),
            &[
                "dense",
                "sparse",
                "grouped",
                "effect",
                "statementEachReturn",
                "statementFallthrough",
            ],
            SourceTarget::JAVA_17,
        );
    } else {
        assert_no_switch_expression(
            &present(snapshot, "probe9/Consts", SourceTarget::JAVA_8),
            &["dense", "sparse", "grouped", "coDefault"],
            SourceTarget::JAVA_8,
        );
    }

    let emitted = ScratchDir::new(&format!("java17-switch-emitted-{}", target.java_release()));
    fs::create_dir_all(emitted.path().join("probe9")).unwrap();
    let report = present(snapshot, "probe9/Consts", target);
    let path = emitted.path().join("probe9/Consts.java");
    fs::write(&path, &report.text).unwrap();
    // The original Switches.class is offered on the class path only, never beside the sources.
    let frozen = emitted.path().join("frozen");
    fs::create_dir_all(frozen.join("probe9")).unwrap();
    fs::write(frozen.join("probe9/Switches.class"), switches).unwrap();
    let driver = emitted.path().join("Driver.java");
    fs::write(&driver, DRIVER).unwrap();
    javac_release(
        emitted.path(),
        Some(&frozen),
        &[path, driver],
        target.java_release(),
        &format!("compile ({})", target.java_release()),
    );
    assert_eq!(
        run(emitted.path(), &[&frozen], "same output"),
        expected,
        "same output under target {}",
        target.java_release()
    );
}

#[test]
fn consts_render_as_return_switch_with_full_source_map_and_identical_behaviour() {
    let original = ScratchDir::new("java17-switch-original");
    let (consts, switches, snapshot) = build(original.path(), CONSTS, SWITCHES);
    let expected = run(original.path(), &[], "original");
    assert_family(
        &snapshot,
        &consts,
        &switches,
        SourceTarget::JAVA_17,
        &expected,
    );
    assert_family(
        &snapshot,
        &consts,
        &switches,
        SourceTarget::JAVA_8,
        &expected,
    );
}

#[test]
fn shared_return_fallback_preserves_instruction_origins_under_both_targets() {
    let original = ScratchDir::new("java17-switch-shared-return");
    let (_, switches, snapshot) = build(original.path(), CONSTS, SWITCHES);
    let name = "sharedReturn";
    let descriptor = "(ZI)I";
    let code = decoded_method(&switches, name, descriptor);
    let decoded: BTreeSet<_> = code.instructions.iter().map(|i| i.bci).collect();
    let [ret] = code
        .instructions
        .iter()
        .filter(|i| i.opcode == 0xac)
        .collect::<Vec<_>>()[..]
    else {
        panic!("{name} must have one shared ireturn");
    };
    let targets = code.control_flow_targets().expect("decoded branch targets");
    let arms: Vec<_> = targets
        .iter()
        .filter_map(|edge| {
            let value = match edge.kind {
                ControlFlowTargetKind::SwitchCase { key: 1, .. } => 10,
                ControlFlowTargetKind::SwitchCase { key: 2, .. } => 20,
                ControlFlowTargetKind::SwitchDefault => 0,
                _ => return None,
            };
            Some((edge, value))
        })
        .collect();
    assert_eq!(arms.len(), 3, "{name} must have three switch arms");
    let dispatch = arms[0].0.instruction_bci;
    let mut must_quote = BTreeSet::from([ret.bci]);
    for (edge, value) in arms {
        assert_eq!(edge.instruction_bci, dispatch);
        let index = code
            .instructions
            .iter()
            .position(|i| i.bci == edge.target_bci)
            .expect("decoded switch target");
        assert_eq!(
            code.operands()[index].immediate,
            Some(ImmediateValue::Int(value))
        );
        assert!(
            must_quote.insert(edge.target_bci),
            "each arm has its own push"
        );
        let next = code
            .instructions
            .get(index + 1)
            .expect("instruction after arm value");
        if matches!(next.opcode, 0xa7 | 0xc8) {
            let transfer = targets
                .iter()
                .find(|candidate| candidate.instruction_bci == next.bci)
                .expect("decoded arm transfer edge");
            assert_eq!(
                transfer.target_bci, ret.bci,
                "arm transfer reaches shared return"
            );
            must_quote.insert(next.bci);
        } else {
            assert_eq!(
                next.bci, ret.bci,
                "arm value legally falls through to return"
            );
        }
    }
    let incoming_return: BTreeSet<_> = targets
        .iter()
        .filter(|edge| edge.target_bci == ret.bci)
        .map(|edge| edge.instruction_bci)
        .collect();
    assert!(
        !incoming_return.is_empty(),
        "shared return has decoded incoming BCIs"
    );
    must_quote.extend(incoming_return);
    let outside = targets
        .iter()
        .find(|edge| edge.instruction_bci < dispatch && edge.target_bci == ret.bci)
        .expect("an edge from outside the switch enters the shared return");
    let index = code
        .instructions
        .iter()
        .position(|i| i.bci == outside.instruction_bci)
        .expect("decoded outside branch");
    assert!(matches!(code.instructions[index].opcode, 0xa7 | 0xc8));
    assert_eq!(
        code.operands()[index - 1].immediate,
        Some(ImmediateValue::Int(7))
    );
    must_quote.extend([code.instructions[index - 1].bci, outside.instruction_bci]);

    let mut missing = Vec::new();
    for target in [SourceTarget::JAVA_17, SourceTarget::JAVA_8] {
        let report = present(&snapshot, "probe9/Switches", target);
        assert_no_switch_expression(&report, &[name], target);
        let member = method(&report, name, descriptor);
        assert!(
            !common::non_comment_text(&member.text).contains("->"),
            "{}",
            member.text
        );
        let ClassSourceOutcome::Recovered { report: run, .. } = &member.outcome else {
            panic!("{target:?}: {name}{descriptor} must have a recovery report");
        };
        let mut mapped = BTreeSet::new();
        let mut quoted = BTreeSet::new();
        let mut directly_quoted = BTreeSet::new();
        for segment in run.source_map.segments() {
            let origin = segment.origin();
            let primary = origin.primary();
            let primary_is_method = primary.method() == Some(&member.item.identity);
            let anchors: BTreeSet<_> = std::iter::once(primary)
                .chain(origin.derived())
                .filter(|anchor| anchor.method() == Some(&member.item.identity))
                .map(|anchor| anchor.bci())
                .collect();
            for bci in segment
                .text(&run.text)
                .lines()
                .filter_map(|line| line.trim().strip_prefix("// @bytecode "))
                .flat_map(str::split_whitespace)
                .map(|bci| bci.parse::<u32>().expect("bytecode marker BCI"))
            {
                if anchors.contains(&bci) {
                    quoted.insert(bci);
                }
                if primary_is_method && primary.bci() == bci {
                    directly_quoted.insert(bci);
                }
            }
            mapped.extend(anchors);
        }
        let unmapped: Vec<_> = decoded.difference(&mapped).copied().collect();
        let unquoted: Vec<_> = must_quote.difference(&quoted).copied().collect();
        if !unmapped.is_empty() || !unquoted.is_empty() || !directly_quoted.contains(&ret.bci) {
            missing.push(format!(
                "{target:?}: unmapped decoded BCIs {unmapped:?}, BCIs missing from mapped fallback quotes {unquoted:?}, ireturn {} lacks a direct method anchor",
                ret.bci
            ));
        }
    }
    assert!(
        missing.is_empty(),
        "{name}{descriptor}\n{}",
        missing.join("\n")
    );
}

#[test]
fn renamed_rekeyed_revalued_variant_keeps_the_shape_at_different_bcis() {
    let variant_consts = CONSTS
        .replace("class Consts", "class Keys")
        .replace("private Consts()", "private Keys()")
        .replace("case 1 -> 10;", "case 4 -> 11;")
        .replace("case 2 -> -20;", "case 5 -> -21;")
        .replace("case 3 -> 300;", "case 6 -> 301;")
        .replace("case 10 -> 100;", "case 20 -> 101;")
        .replace("case 1000 -> 100_000;", "case 2000 -> 200_000;")
        .replace("case 100000 -> 7;", "case 200000 -> 8;")
        .replace("case 1, 2 -> 5;", "case 4, 5 -> 5;")
        .replace("case 1: yield 10;", "case 4: yield 11;")
        .replace("case 2: default: yield 20;", "case 5: default: yield 21;");
    assert_ne!(variant_consts, CONSTS, "the variant must differ");
    let original = ScratchDir::new("java17-switch-variant-original");
    let dir = original.path();
    let (file, driver) = (dir.join("Keys.java"), dir.join("Driver.java"));
    fs::write(&file, &variant_consts).unwrap();
    fs::write(&driver, VARIANT_DRIVER).unwrap();
    javac(
        dir,
        std::slice::from_ref(&file),
        "compile (variant original)",
    );
    javac_release(
        dir,
        Some(dir),
        std::slice::from_ref(&driver),
        17,
        "compile (variant driver)",
    );
    javac_release(
        dir,
        Some(dir),
        std::slice::from_ref(&driver),
        17,
        "compile (variant driver)",
    );
    let expected = run(dir, &[], "variant original");
    let keys = fs::read(dir.join("probe9/Keys.class")).unwrap();
    let snapshot = open_snapshot(store_jar(&[(b"probe9/Keys.class".as_slice(), &keys)]));
    let report = present(&snapshot, "probe9/Keys", SourceTarget::JAVA_17);
    assert_switch_expression(
        &report,
        &keys,
        "dense",
        &["case 4 ->", "case 5 ->", "case 6 ->"],
    );
    assert_switch_expression(
        &report,
        &keys,
        "sparse",
        &["case 20 ->", "case 2000 ->", "case 200000 ->"],
    );
    assert_switch_expression(&report, &keys, "grouped", &["case 4, 5 ->", "case 3 ->"]);
    assert_shared_default_statement(&report, &keys, "coDefault", 5);
    // The renamed family behaves the same when recompiled from Jarde's text.
    let emitted = ScratchDir::new("java17-switch-variant-emitted");
    let out = emitted.path().join("probe9/Keys.java");
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    fs::write(&out, &report.text).unwrap();
    fs::write(emitted.path().join("Driver.java"), VARIANT_DRIVER).unwrap();
    javac(
        emitted.path(),
        &[out, emitted.path().join("Driver.java")],
        "compile (variant jarde)",
    );
    assert_eq!(run(emitted.path(), &[], "variant same output"), expected);
}
